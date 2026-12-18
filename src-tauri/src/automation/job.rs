//! Rien de ce que l'agent lance ne doit survivre à Ferrite, même s'il plante.
//!
//! Deux protections :
//! - **Un job Windows par programme lancé** (arrêt à la fermeture du job, donc à la fin de
//!   Ferrite). Un job neuf par programme : Windows refuse d'ajouter à un job déjà occupé un
//!   programme qui appartient lui-même à un autre job (Ferrite lancé depuis un terminal, etc.).
//! - **Un gardien** : `ferrite.exe --ferrite-gardien`, processus séparé qui reçoit sur son entrée
//!   la liste des programmes lancés, suit leurs descendants et les arrête quand Ferrite disparaît
//!   (fin de son entrée). Il rattrape ce qui sort des jobs : Edge qui se relance au démarrage,
//!   programmes lancés par le PowerShell 7 du Microsoft Store (règle des applications du Store).

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_QUOTA, PROCESS_TERMINATE, TerminateProcess,
};

/// Argument qui fait d'un exécutable de Ferrite un gardien.
pub const GUARD_ARG: &str = "--ferrite-gardien";

/// Handles des jobs : jamais fermés, c'est la fin de Ferrite qui les ferme.
static JOBS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

fn new_job() -> Option<HANDLE> {
    unsafe {
        let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if h.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            h,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            CloseHandle(h);
            return None;
        }
        Some(h)
    }
}

/// Rattache un processus à un job qui lui est propre (ses futurs enfants en font partie, sauf
/// s'ils en sortent) et le confie au gardien. Retourne vrai si le job a pu être utilisé.
pub fn attach(pid: u32) -> bool {
    guard(pid);
    let Some(job) = new_job() else { return false };
    unsafe {
        let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
        let ok = !p.is_null() && AssignProcessToJobObject(job, p) != 0;
        if !p.is_null() {
            CloseHandle(p);
        }
        if ok {
            JOBS.lock().unwrap_or_else(|e| e.into_inner()).push(job as usize);
        } else {
            CloseHandle(job);
        }
        ok
    }
}

// ---------------------------------------------------------------------------------------------
// Côté Ferrite : lancement du gardien et transmission des programmes à surveiller.

static GUARD_ENABLED: AtomicBool = AtomicBool::new(false);
static GUARD: Mutex<Option<(std::process::Child, std::process::ChildStdin)>> = Mutex::new(None);

/// À appeler par les programmes Ferrite (application, agent VS Code) : le gardien sera lancé au
/// premier programme confié. Les essais ne l'activent pas.
pub fn enable_guardian() {
    GUARD_ENABLED.store(true, Ordering::SeqCst);
}

fn spawn_guardian() -> Option<(std::process::Child, std::process::ChildStdin)> {
    let exe = std::env::current_exe().ok()?;
    // Essais (compilation de débogage seulement) : l'exécutable d'essai n'est pas un gardien.
    #[cfg(debug_assertions)]
    let exe = std::env::var_os("FERRITE_GUARDIAN_EXE").map(std::path::PathBuf::from).unwrap_or(exe);
    let spawn = |flags: u32| {
        std::process::Command::new(&exe)
            .arg(GUARD_ARG)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    // Hors du job éventuel de Ferrite, pour ne pas disparaître avec lui.
    let mut child = spawn(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| spawn(CREATE_NO_WINDOW)).ok()?;
    let stdin = child.stdin.take()?;
    Some((child, stdin))
}

fn guard(pid: u32) {
    if !GUARD_ENABLED.load(Ordering::SeqCst) || pid == 0 {
        return;
    }
    let Some(created) = creation_time(pid) else { return };
    let mut g = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    // Relancé au besoin (gardien arrêté par l'utilisateur, par exemple).
    let alive = g.as_mut().is_some_and(|(c, _)| matches!(c.try_wait(), Ok(None)));
    if !alive {
        *g = spawn_guardian();
    }
    if let Some((_, stdin)) = g.as_mut() {
        let _ = writeln!(stdin, "{pid} {created}").and_then(|_| stdin.flush());
    }
}

// ---------------------------------------------------------------------------------------------
// Côté gardien.

/// Si l'exécutable a été lancé comme gardien, fait ce travail puis termine le processus.
/// À appeler en tout premier dans `main`.
pub fn guardian_main_if_requested() {
    if std::env::args().nth(1).as_deref() == Some(GUARD_ARG) {
        run_guardian(std::io::BufReader::new(std::io::stdin()));
        std::process::exit(0);
    }
}

fn run_guardian(input: impl BufRead + Send + 'static) {
    let roots: Arc<Mutex<Vec<(u32, u64)>>> = Arc::default();
    let done = Arc::new(AtomicBool::new(false));
    {
        let (roots, done) = (roots.clone(), done.clone());
        std::thread::spawn(move || {
            for line in input.lines() {
                let Ok(line) = line else { break };
                let mut it = line.split_whitespace().map(str::parse::<u64>);
                if let (Some(Ok(pid)), Some(Ok(created))) = (it.next(), it.next()) {
                    roots.lock().unwrap_or_else(|e| e.into_inner()).push((pid as u32, created));
                }
            }
            // Entrée fermée : Ferrite s'est arrêté, normalement ou non.
            done.store(true, Ordering::SeqCst);
        });
    }
    let mut known = Known::default();
    loop {
        let finished = done.load(Ordering::SeqCst);
        for r in roots.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            known.members.insert(r.0, r.1);
        }
        known.refresh();
        if finished {
            known.kill_all();
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Programmes suivis : identifiant → date de création (protège d'un identifiant réutilisé).
#[derive(Default)]
struct Known {
    members: HashMap<u32, u64>,
}

impl Known {
    /// Ajoute les descendants des programmes suivis, même si leur parent s'est arrêté.
    fn refresh(&mut self) {
        let all = snapshot();
        loop {
            let mut added = false;
            for &(pid, parent) in &all {
                if pid == 0 || self.members.contains_key(&pid) {
                    continue;
                }
                let Some(&parent_created) = self.members.get(&parent) else { continue };
                // Le parent connu doit être celui-là : encore en vie avec la même date, ou arrêté.
                if creation_time(parent).is_some_and(|c| c != parent_created) {
                    continue;
                }
                let Some(created) = creation_time(pid) else { continue };
                if created >= parent_created {
                    self.members.insert(pid, created);
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
        // Les programmes arrêtés restent connus : leurs enfants s'y rattachent encore.
    }

    fn kill_all(&self) {
        for (&pid, &created) in &self.members {
            if creation_time(pid) == Some(created) {
                unsafe {
                    let p = OpenProcess(PROCESS_TERMINATE, 0, pid);
                    if !p.is_null() {
                        TerminateProcess(p, 1);
                        CloseHandle(p);
                    }
                }
            }
        }
    }
}

/// Date de création d'un processus en cours (unités de 100 ns), ou rien s'il n'existe plus.
fn creation_time(pid: u32) -> Option<u64> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return None;
        }
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
        let ok = GetProcessTimes(p, &mut c, &mut e, &mut k, &mut u) != 0;
        // Un processus terminé dont un handle traîne encore : considéré comme arrêté.
        let mut code = 0;
        let running = windows_sys::Win32::System::Threading::GetExitCodeProcess(p, &mut code) != 0
            && code == windows_sys::Win32::Foundation::STILL_ACTIVE as u32;
        CloseHandle(p);
        (ok && running).then_some((c.dwHighDateTime as u64) << 32 | c.dwLowDateTime as u64)
    }
}

/// (processus, parent) de tous les processus.
fn snapshot() -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                out.push((e.th32ProcessID, e.th32ParentProcessID));
                if Process32NextW(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    out
}

/// Processus `root` et tous ses descendants.
pub(crate) fn tree(root: u32) -> HashSet<u32> {
    let parents = snapshot();
    let mut set = HashSet::from([root]);
    loop {
        let before = set.len();
        for (pid, parent) in &parents {
            if set.contains(parent) && *pid != 0 {
                set.insert(*pid);
            }
        }
        if set.len() == before {
            return set;
        }
    }
}

/// Arrête `root` et ses descendants, même si `root` s'est déjà arrêté (un lanceur qui s'est
/// relancé, comme Edge, laisse des enfants que `taskkill /T` ne retrouve plus).
pub fn kill_family(root: u32) {
    for pid in tree(root) {
        unsafe {
            let p = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !p.is_null() {
                TerminateProcess(p, 1);
                CloseHandle(p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> std::process::Child {
        std::process::Command::new(crate::terminal::process::powershell())
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap()
    }

    #[test]
    fn each_process_gets_its_own_job() {
        // Plusieurs programmes de suite : tous rattachés, même si ce processus d'essai est
        // lui-même dans un job.
        let mut kids: Vec<_> = (0..3).map(|_| shell("Start-Sleep 20")).collect();
        let attached: Vec<bool> = kids.iter().map(|c| attach(c.id())).collect();
        for c in &mut kids {
            let _ = c.kill();
            let _ = c.wait();
        }
        assert_eq!(attached, vec![true; 3]);
    }

    /// Le gardien arrête les descendants quand son entrée se ferme, y compris un petit-enfant
    /// dont le parent s'est déjà arrêté.
    #[test]
    fn guardian_kills_descendants_when_ferrite_disappears() {
        let marker = format!("ferrite-gardien-essai-{}", std::process::id());
        // Le parent lance un enfant détaché puis s'arrête aussitôt.
        let mut parent = shell(&format!(
            "Start-Process powershell -WindowStyle Hidden -ArgumentList '-NoProfile','-Command','Start-Sleep 60 # {marker}'"
        ));
        let created = creation_time(parent.id()).unwrap();
        let (r, mut w) = std::io::pipe().unwrap();
        writeln!(w, "{} {created}", parent.id()).unwrap();
        let input = std::io::BufReader::new(r);
        let handle = std::thread::spawn(move || run_guardian(input));
        // Laisse au gardien le temps de voir l'enfant tant que le parent vit, puis après.
        let _ = parent.wait();
        std::thread::sleep(Duration::from_millis(2500));
        let child: Vec<u32> = snapshot()
            .into_iter()
            .map(|(p, _)| p)
            .filter(|p| creation_time(*p).is_some() && tree(parent.id()).contains(p) && *p != parent.id())
            .collect();
        assert!(!child.is_empty(), "l'enfant détaché doit exister");
        drop(w);
        handle.join().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(child.iter().all(|p| creation_time(*p).is_none()), "enfants encore vivants : {child:?}");
    }
}

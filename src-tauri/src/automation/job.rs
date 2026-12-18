//! Job Windows : tout processus qui y est rattaché, avec ses descendants, s'arrête quand
//! Ferrite s'arrête, même brutalement. Limite : un processus qui sort du job (Edge qui se relance,
//! programmes lancés par le PowerShell 7 du Microsoft Store) n'est arrêté qu'à une fermeture normale,
//! par `Automation::shutdown_blocking`.

use std::sync::LazyLock;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use std::collections::HashSet;

use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE, TerminateProcess};

struct Job(HANDLE);
// Le handle d'un job peut être utilisé depuis n'importe quel thread.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

static JOB: LazyLock<Option<Job>> = LazyLock::new(|| unsafe {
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
    // Volontairement jamais fermé : c'est la fin du processus Ferrite qui le ferme.
    Some(Job(h))
});

/// Rattache un processus au job. Ses futurs enfants en font partie automatiquement.
pub fn attach(pid: u32) -> bool {
    let Some(job) = JOB.as_ref() else { return false };
    unsafe {
        let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
        if p.is_null() {
            return false;
        }
        let ok = AssignProcessToJobObject(job.0, p) != 0;
        CloseHandle(p);
        ok
    }
}

/// Processus `root` et tous ses descendants.
pub(crate) fn tree(root: u32) -> HashSet<u32> {
    let mut parents: Vec<(u32, u32)> = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return HashSet::from([root]);
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                parents.push((e.th32ProcessID, e.th32ParentProcessID));
                if Process32NextW(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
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
    #[test]
    fn shell_is_attached_to_the_job() {
        let shell = crate::terminal::process::powershell();
        let mut child = std::process::Command::new(shell).args(["-NoProfile", "-Command", "Start-Sleep 20"]).spawn().unwrap();
        let attached = super::attach(child.id());
        let _ = child.kill();
        let _ = child.wait();
        assert!(attached, "{} : rattachement au job impossible", shell.display());
    }
}


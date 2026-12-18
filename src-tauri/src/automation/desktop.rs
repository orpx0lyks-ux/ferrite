//! Bureau virtuel de l'agent.
//!
//! Les fenêtres que l'agent ouvre (navigateur de test, applications lancées avec `process`)
//! sont envoyées sur un bureau virtuel « Ferrite — agent ». L'utilisateur garde le sien et
//! peut suivre le travail depuis la vue des tâches (Win+Tab).
//!
//! Windows n'offre pas d'interface publique pour créer un bureau ni pour y déplacer la fenêtre
//! d'un autre programme : `winvd` passe par les interfaces internes de l'Explorateur. En cas
//! d'échec (version de Windows non prise en charge), les fenêtres restent simplement où elles
//! s'ouvrent.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, STILL_ACTIVE};

use super::job::tree;
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetClassNameW, GetWindow, GetWindowThreadProcessId, IsWindowVisible,
};
use windows_sys::core::BOOL;

pub const NAME: &str = "Ferrite — agent";

/// Identifiant du bureau de l'agent, une fois créé.
static DESKTOP: Mutex<Option<winvd_guid::Guid>> = Mutex::new(None);

/// `windows::core::GUID` (version utilisée par winvd) sans dépendre de son type partout.
mod winvd_guid {
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct Guid(pub u128);
    impl From<windows::core::GUID> for Guid {
        fn from(g: windows::core::GUID) -> Self {
            Self(g.to_u128())
        }
    }
    impl From<Guid> for windows::core::GUID {
        fn from(g: Guid) -> Self {
            windows::core::GUID::from_u128(g.0)
        }
    }
}

type Task = Box<dyn FnOnce() + Send>;

/// Les objets COM des bureaux virtuels supportent mal les appels depuis plusieurs fils :
/// tous passent par ce fil unique, qui vit autant que le programme.
static WORKER: LazyLock<Option<Mutex<mpsc::Sender<Task>>>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<Task>();
    std::thread::Builder::new()
        .name("ferrite-bureau".into())
        .spawn(move || {
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            for task in rx {
                task();
            }
        })
        .ok()?;
    Some(Mutex::new(tx))
});

fn on_com<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = mpsc::sync_channel(1);
    let task: Task = Box::new(move || {
        let _ = tx.send(f());
    });
    WORKER.as_ref()?.lock().unwrap_or_else(|e| e.into_inner()).send(task).ok()?;
    rx.recv_timeout(Duration::from_secs(10)).ok()
}

fn lock() -> std::sync::MutexGuard<'static, Option<winvd_guid::Guid>> {
    DESKTOP.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bureau de l'agent : celui déjà créé, un bureau du même nom laissé par une exécution
/// précédente, ou un nouveau. Ne change pas le bureau affiché.
fn ensure() -> Option<winvd::Desktop> {
    let mut stored = lock();
    let desktops = winvd::get_desktops().ok()?;
    if let Some(id) = *stored {
        let want: windows::core::GUID = id.into();
        if let Some(d) = desktops.iter().find(|d| d.get_id().is_ok_and(|g| g == want)) {
            return Some(*d);
        }
    }
    let d = match desktops.iter().find(|d| d.get_name().is_ok_and(|n| n == NAME)) {
        Some(d) => *d,
        None => {
            let d = winvd::create_desktop().ok()?;
            let _ = d.set_name(NAME);
            d
        }
    };
    *stored = d.get_id().ok().map(Into::into);
    Some(d)
}

/// Supprime le bureau de l'agent. Ce qui s'y trouverait encore revient sur le bureau affiché.
pub fn release() {
    if lock().is_some() {
        on_com(release_now);
    }
}

fn release_now() {
    let Some(id) = lock().take() else { return };
    let want: windows::core::GUID = id.into();
    let Ok(desktops) = winvd::get_desktops() else { return };
    let Some(d) = desktops.iter().find(|d| d.get_id().is_ok_and(|g| g == want)) else { return };
    let current = winvd::get_current_desktop().ok();
    let fallback = match current {
        Some(c) if c != *d => Some(c),
        _ => desktops.iter().find(|x| *x != d).copied(),
    };
    if let Some(f) = fallback {
        let _ = winvd::remove_desktop(*d, f);
    }
}

/// Fenêtres principales visibles des processus donnés.
fn windows_of(pids: &HashSet<u32>) -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        unsafe {
            let (pids, out) = &mut *(l as *mut (&HashSet<u32>, Vec<HWND>));
            let mut pid = 0;
            GetWindowThreadProcessId(h, &mut pid);
            if pids.contains(&pid) && IsWindowVisible(h) != 0 && GetWindow(h, GW_OWNER).is_null() {
                // La console invisible d'un programme en mode texte n'est pas une vraie fenêtre.
                let mut class = [0u16; 64];
                let n = GetClassNameW(h, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
                if String::from_utf16_lossy(&class[..n]) != "PseudoConsoleWindow" {
                    out.push(h);
                }
            }
        }
        1
    }
    let mut data: (&HashSet<u32>, Vec<HWND>) = (pids, Vec::new());
    unsafe {
        EnumWindows(Some(each), &mut data as *mut _ as LPARAM);
    }
    data.1
}

fn alive(pid: u32) -> bool {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok && code == STILL_ACTIVE as u32
    }
}

/// Envoie sur le bureau de l'agent les fenêtres que `pid` et ses descendants ouvrent, tant que
/// `pid` tourne. Surveillance serrée au démarrage, puis plus espacée.
pub fn follow(pid: u32) {
    if pid == 0 {
        return;
    }
    let spawned = std::thread::Builder::new().name("ferrite-fenetres".into()).spawn(move || {
        let start = Instant::now();
        // Fenêtre → essais restants. Une fenêtre toute neuve n'est pas encore connue de
        // l'Explorateur (« WindowNotFound ») : réessayer pendant quelques secondes.
        let mut pending: HashMap<isize, u32> = HashMap::new();
        let mut done: HashSet<isize> = HashSet::new();
        // Un lanceur peut se relancer et s'arrêter (Edge) : suivre tant qu'un processus de
        // l'arbre tourne.
        loop {
            let family = tree(pid);
            if !family.iter().any(|p| alive(*p)) {
                break;
            }
            for h in windows_of(&family) {
                let key = h as isize;
                if done.contains(&key) {
                    continue;
                }
                let left = pending.entry(key).or_insert(80);
                let moved = on_com(move || {
                    let d = ensure()?;
                    winvd::move_window_to_desktop(d, &windows::Win32::Foundation::HWND(key as *mut _)).ok()
                })
                .flatten()
                .is_some();
                *left = left.saturating_sub(1);
                if moved || *left == 0 {
                    pending.remove(&key);
                    done.insert(key);
                }
            }
            let pause = if start.elapsed() < Duration::from_secs(60) { 100 } else { 1000 };
            std::thread::sleep(Duration::from_millis(pause));
        }
    });
    if let Err(e) = spawned {
        eprintln!("surveillance des fenêtres impossible : {e}");
    }
}

/// Fenêtres de `pid` et de ses descendants qui ne sont pas sur le bureau de l'agent (essais).
/// N'utilise pas `winvd::is_window_on_current_desktop`, qui corrompt la pile (BOOL lu dans un bool).
pub fn outside_agent_desktop(pid: u32) -> usize {
    let keys: Vec<isize> = windows_of(&tree(pid)).into_iter().map(|h| h as isize).collect();
    on_com(move || {
        let Some(d) = ensure() else { return keys.len() };
        keys.iter()
            .filter(|h| matches!(winvd::is_window_on_desktop(d, windows::Win32::Foundation::HWND(**h as *mut _)), Ok(false)))
            .count()
    })
    .unwrap_or(usize::MAX)
}

/// Options Chromium (Edge, WebView2) : une fenêtre sur un autre bureau est masquée ; sans elles,
/// le navigateur la croit cachée et ralentit la page (minuteries, rendu).
/// `CalculateNativeWinOcclusion` est à ajouter à la liste `--disable-features` (une seule par ligne
/// de commande : la dernière l'emporte).
pub const CHROMIUM_FLAGS: &[&str] =
    &["--disable-backgrounding-occluded-windows", "--disable-renderer-backgrounding", "--disable-background-timer-throttling"];
pub const CHROMIUM_DISABLED_FEATURE: &str = "CalculateNativeWinOcclusion";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_contains_children() {
        let mut child = std::process::Command::new("cmd").args(["/c", "ping -n 3 127.0.0.1 >nul"]).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let t = tree(std::process::id());
        assert!(t.contains(&child.id()));
        assert!(alive(child.id()));
        let _ = child.kill();
        let _ = child.wait();
        assert!(!alive(child.id()));
    }
}

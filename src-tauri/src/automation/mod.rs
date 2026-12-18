//! Lancer et tester une application, comme le ferait un développeur.
//!
//! - [`processes`] : programmes en arrière-plan (serveur de développement, application).
//! - [`cdp`], [`page`] : pilotage d'une page par le protocole DevTools.
//! - Navigateur de test : Microsoft Edge, avec un profil vierge et temporaire.
//!
//! Tout ce qui est lancé ici est rattaché à un job Windows ([`job`]) et s'arrête avec Ferrite.

pub mod cdp;
pub mod desktop;
pub(crate) mod job;
pub mod page;
pub mod processes;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub use processes::{ProcessInfo, Processes};

use crate::error::{AppError, Result};
use crate::terminal::process::hidden_command;
use page::Page;

/// Cible des actions de page : le navigateur de test, ou une application lancée avec `inspect`.
pub const BROWSER: &str = "browser";

struct Browser {
    pid: u32,
    port: u16,
    profile: PathBuf,
}

#[derive(Default)]
pub struct Automation {
    pub processes: Processes,
    browsers: tokio::sync::Mutex<HashMap<String, Browser>>,
    pages: tokio::sync::Mutex<HashMap<(String, String), Arc<Page>>>,
    /// Origines hors de la machine dont l'ouverture a été autorisée, par session.
    pub allowed_origins: std::sync::Mutex<HashMap<String, HashSet<String>>>,
}

fn edge() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    for var in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var) {
            let base = PathBuf::from(base);
            candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
            candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Adresse locale : la machine elle-même, sans accès à l'extérieur.
pub fn is_local(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else { return false };
    match u.scheme() {
        "about" | "data" => true,
        "http" | "https" | "ws" | "wss" => match u.host_str() {
            Some(h) => {
                let h = h.trim_start_matches('[').trim_end_matches(']').to_lowercase();
                h == "localhost" || h.ends_with(".localhost") || h == "127.0.0.1" || h == "::1" || h.starts_with("127.")
                    || h == "tauri.localhost"
            }
            None => false,
        },
        "tauri" => true,
        _ => false,
    }
}

pub fn origin(url: &str) -> String {
    reqwest::Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_default()
}

impl Automation {
    /// Lance le navigateur de test de la session s'il ne tourne pas encore.
    async fn browser_port(&self, session: &str, visible: bool, desktop: bool) -> Result<u16> {
        let mut browsers = self.browsers.lock().await;
        if let Some(b) = browsers.get(session) {
            if cdp::targets(b.port).await.is_ok() {
                return Ok(b.port);
            }
            job::kill_family(b.pid);
            let _ = std::fs::remove_dir_all(&b.profile);
            browsers.remove(session);
        }
        let exe = edge().ok_or_else(|| AppError::msg("Microsoft Edge est introuvable : il sert de navigateur de test"))?;
        let port = processes::free_port()?;
        let profile = std::env::temp_dir().join(format!("ferrite-test-{}", uuid::Uuid::new_v4().simple()));
        let mut args = vec![
            format!("--remote-debugging-port={port}"),
            format!("--user-data-dir={}", profile.display()),
            "--no-first-run".into(),
            "--no-default-browser-check".into(),
            "--disable-sync".into(),
            "--disable-extensions".into(),
            format!(
                "--disable-features=msEdgeFirstRunExperience,msImplicitSignin,EdgeCollections,msUndersideButton,{}",
                desktop::CHROMIUM_DISABLED_FEATURE
            ),
            "--window-size=1280,900".into(),
            "--new-window".into(),
        ];
        if !visible {
            args.push("--headless=new".into());
        }
        args.extend(desktop::CHROMIUM_FLAGS.iter().map(|f| f.to_string()));
        args.push("about:blank".into());
        let child = hidden_command(&exe)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| AppError::msg(format!("Lancement du navigateur impossible : {e}")))?;
        let pid = child.id().unwrap_or(0);
        job::attach(pid);
        if visible && desktop {
            desktop::follow(pid);
        }
        for _ in 0..60 {
            if cdp::targets(port).await.is_ok_and(|t| !t.is_empty()) {
                browsers.insert(session.into(), Browser { pid, port, profile });
                return Ok(port);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        job::kill_family(pid);
        Err(AppError::msg("Le navigateur de test n'a pas démarré"))
    }

    /// Port DevTools d'une cible : navigateur de test ou application lancée avec `inspect`.
    async fn port_of(&self, session: &str, target: &str, visible: bool, desktop: bool) -> Result<u16> {
        if target.is_empty() || target == BROWSER {
            return self.browser_port(session, visible, desktop).await;
        }
        let p = self.processes.get(session, target).ok_or_else(|| {
            AppError::msg(format!("Aucun processus « {target} ». Cibles : « browser » ou un nom donné à process start"))
        })?;
        if !p.running {
            return Err(AppError::msg(format!("Le processus « {target} » s'est arrêté (code {:?})", p.exit_code)));
        }
        p.inspect_port.ok_or_else(|| {
            AppError::msg(format!("« {target} » n'a pas été lancé avec inspect=true : le relancer ainsi pour piloter sa fenêtre"))
        })
    }

    /// Page de la cible, connectée au besoin. Pour une application, attend que sa fenêtre existe.
    /// `desktop` : fenêtre du navigateur de test envoyée sur le bureau virtuel de l'agent.
    pub async fn page(&self, session: &str, target: &str, visible: bool, desktop: bool) -> Result<Arc<Page>> {
        let target = if target.trim().is_empty() { BROWSER } else { target.trim() };
        let key = (session.to_string(), target.to_string());
        if let Some(p) = self.pages.lock().await.get(&key).filter(|p| p.cdp.is_alive()) {
            return Ok(p.clone());
        }
        let port = self.port_of(session, target, visible, desktop).await?;
        let mut found = None;
        // Une application peut mettre du temps à ouvrir sa fenêtre (compilation, démarrage).
        for _ in 0..if target == BROWSER { 1 } else { 120 } {
            if let Ok(list) = cdp::targets(port).await {
                // Une vraie page de préférence à about:blank.
                found = list.iter().find(|t| t.url != "about:blank").or(list.first()).cloned();
                if found.is_some() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let t = found.ok_or_else(|| AppError::msg(format!("Aucune fenêtre à inspecter pour « {target} »")))?;
        let page = Arc::new(Page::new(&t.ws).await?);
        self.pages.lock().await.insert(key, page.clone());
        Ok(page)
    }

    /// Oublie la connexion à une page (fenêtre fermée, application relancée).
    pub async fn forget(&self, session: &str, target: &str) {
        self.pages.lock().await.remove(&(session.to_string(), target.to_string()));
    }

    /// Arrête tout ce que la session a lancé.
    pub async fn close_session(&self, session: &str) {
        self.processes.stop_all(session).await;
        self.pages.lock().await.retain(|(s, _), _| s != session);
        if let Some(b) = self.browsers.lock().await.remove(session) {
            job::kill_family(b.pid);
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _ = std::fs::remove_dir_all(&b.profile);
        }
        self.allowed_origins.lock().unwrap_or_else(|e| e.into_inner()).remove(session);
    }

    /// À la fermeture de l'application : arrête tout ce que l'agent a lancé, descendants compris.
    /// Le job Windows ne suffit pas : Edge se relance au démarrage, et les programmes lancés par
    /// le PowerShell 7 du Microsoft Store sortent du job.
    pub fn shutdown_blocking(&self) {
        for pid in self.processes.running_pids() {
            job::kill_family(pid);
        }
        let browsers = std::mem::take(&mut *self.browsers.blocking_lock());
        for b in browsers.into_values() {
            job::kill_family(b.pid);
            let _ = std::fs::remove_dir_all(&b.profile);
        }
    }

    pub async fn close_browser(&self, session: &str) -> bool {
        self.pages.lock().await.remove(&(session.to_string(), BROWSER.to_string()));
        match self.browsers.lock().await.remove(session) {
            Some(b) => {
                job::kill_family(b.pid);
                tokio::time::sleep(Duration::from_millis(300)).await;
                let _ = std::fs::remove_dir_all(&b.profile);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_addresses() {
        for u in ["http://localhost:5173/", "http://127.0.0.1:8080/x", "http://[::1]:3000", "http://app.localhost/", "about:blank"] {
            assert!(is_local(u), "{u}");
        }
        for u in ["https://example.com", "http://192.168.1.2", "file:///C:/x.html", "http://localhost.evil.com", "javascript:alert(1)"] {
            assert!(!is_local(u), "{u}");
        }
    }

    /// Essai réel : le navigateur de test visible s'ouvre sur le bureau de l'agent.
    #[tokio::test]
    #[ignore]
    async fn test_browser_opens_on_the_agent_desktop() {
        let a = Automation::default();
        let page = a.page("s", BROWSER, true, true).await.unwrap();
        page.navigate("data:text/html,<h1>Essai</h1>").await.unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
        let pid = a.browsers.lock().await.get("s").unwrap().pid;
        let outside = desktop::outside_agent_desktop(pid);
        a.close_session("s").await;
        desktop::release();
        assert_eq!(outside, 0, "pid {pid}");
    }
}

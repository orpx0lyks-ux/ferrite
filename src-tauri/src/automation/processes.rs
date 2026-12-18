//! Programmes lancés en arrière-plan par l'agent : serveurs de développement, applications à
//! tester. Leur sortie est conservée pour être lue plus tard ; ils restent actifs entre deux
//! demandes et s'arrêtent avec la session, sur demande ou avec Ferrite (voir [`super::job`]).

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, Result};
use crate::terminal::process::{hidden_command, kill_tree, powershell};

/// Sortie gardée par processus.
const KEPT: usize = 120_000;

#[derive(Debug, Clone, Serialize)]
pub struct ProcessInfo {
    pub name: String,
    pub command: String,
    pub pid: u32,
    pub running: bool,
    pub exit_code: Option<i32>,
    /// Port du protocole DevTools, si l'application a été lancée pour être inspectée.
    pub inspect_port: Option<u16>,
    pub started_at: i64,
}

struct Proc {
    info: ProcessInfo,
    output: Arc<Mutex<String>>,
    /// Mis à jour par la tâche qui attend la fin du processus.
    state: Arc<Mutex<(bool, Option<i32>)>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
pub struct Processes {
    by_session: Mutex<HashMap<String, Vec<Proc>>>,
}

pub struct Started {
    pub info: ProcessInfo,
    pub ready: Readiness,
}

pub enum Readiness {
    NotAsked,
    Ready,
    TimedOut,
    Exited,
}

/// Port TCP libre sur la boucle locale.
pub fn free_port() -> Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

async fn pump(mut r: impl AsyncRead + Unpin, out: Arc<Mutex<String>>) {
    let mut buf = [0u8; 8192];
    while let Ok(n @ 1..) = r.read(&mut buf).await {
        let text = String::from_utf8_lossy(&buf[..n]);
        let mut o = lock(&out);
        o.push_str(&strip(&text));
        if o.len() > KEPT * 2 {
            let cut = o.len() - KEPT;
            let cut = (cut..o.len()).find(|i| o.is_char_boundary(*i)).unwrap_or(o.len());
            o.replace_range(..cut, "[…]\n");
        }
    }
}

fn strip(s: &str) -> String {
    static RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)").unwrap());
    RE.replace_all(s, "").replace("\r\n", "\n")
}

impl Processes {
    pub fn list(&self, session: &str) -> Vec<ProcessInfo> {
        let map = lock(&self.by_session);
        map.get(session).map(|v| v.iter().map(Self::snapshot).collect()).unwrap_or_default()
    }

    fn snapshot(p: &Proc) -> ProcessInfo {
        let (running, code) = *lock(&p.state);
        ProcessInfo { running, exit_code: code, ..p.info.clone() }
    }

    pub fn get(&self, session: &str, name: &str) -> Option<ProcessInfo> {
        lock(&self.by_session).get(session)?.iter().find(|p| p.info.name == name).map(Self::snapshot)
    }

    /// Dernières lignes de sortie.
    pub fn output(&self, session: &str, name: &str, lines: usize) -> Option<String> {
        let map = lock(&self.by_session);
        let p = map.get(session)?.iter().find(|p| p.info.name == name)?;
        let out = lock(&p.output);
        let all: Vec<&str> = out.lines().collect();
        Some(all[all.len().saturating_sub(lines)..].join("\n"))
    }

    /// Lance `command` (PowerShell) dans `cwd`. Avec `inspect`, l'application reçoit un port
    /// DevTools : WebView2 (Tauri) le lit dans son environnement, et `FERRITE_INSPECT_PORT` permet
    /// de le passer à Electron (`--remote-debugging-port=$env:FERRITE_INSPECT_PORT`).
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        &self,
        session: &str,
        name: &str,
        command: &str,
        cwd: &Path,
        (inspect, desktop): (bool, bool),
        wait_for: &str,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<Started> {
        if self.get(session, name).is_some_and(|p| p.running) {
            return Err(AppError::msg(format!("Un processus « {name} » tourne déjà : l'arrêter d'abord ou choisir un autre nom")));
        }
        self.remove(session, name);
        let port = if inspect { Some(free_port()?) } else { None };
        // PowerShell n'attend pas un programme à fenêtre lancé directement (`& app.exe`) : attendre
        // ses enfants, pour que le processus reste « en cours » tant que l'application est ouverte.
        let script = format!(
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8;$ProgressPreference='SilentlyContinue';\n{command}\n\
             $__code = $LASTEXITCODE; Get-CimInstance Win32_Process -Filter \"ParentProcessId=$PID AND Name<>'conhost.exe'\" | \
             ForEach-Object {{ Wait-Process -Id $_.ProcessId -ErrorAction SilentlyContinue }}; exit $__code"
        );
        let mut cmd = hidden_command(powershell());
        cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &script])
            .current_dir(cwd)
            .env("NO_COLOR", "1")
            .env("FORCE_COLOR", "0")
            .env("CARGO_TERM_COLOR", "never")
            .env("BROWSER", "none")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(p) = port {
            cmd.env("FERRITE_INSPECT_PORT", p.to_string()).env(
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                format!(
                    "--remote-debugging-port={p} --remote-allow-origins=* {} --disable-features={}",
                    super::desktop::CHROMIUM_FLAGS.join(" "),
                    super::desktop::CHROMIUM_DISABLED_FEATURE
                ),
            );
        }
        let mut child = cmd.spawn().map_err(|e| AppError::msg(format!("Lancement impossible : {e}")))?;
        let pid = child.id().unwrap_or(0);
        super::job::attach(pid);
        // Ses fenêtres vont sur le bureau virtuel de l'agent dès leur ouverture.
        if desktop {
            super::desktop::follow(pid);
        }

        let output = Arc::new(Mutex::new(String::new()));
        if let Some(o) = child.stdout.take() {
            tokio::spawn(pump(o, output.clone()));
        }
        if let Some(e) = child.stderr.take() {
            tokio::spawn(pump(e, output.clone()));
        }
        let state = Arc::new(Mutex::new((true, None)));
        let st = state.clone();
        tokio::spawn(async move {
            let code = child.wait().await.ok().and_then(|s| s.code());
            *lock(&st) = (false, code);
        });
        let info = ProcessInfo {
            name: name.into(),
            command: command.into(),
            pid,
            running: true,
            exit_code: None,
            inspect_port: port,
            started_at: crate::sessions::now_ms(),
        };
        lock(&self.by_session).entry(session.into()).or_default().push(Proc {
            info: info.clone(),
            output: output.clone(),
            state: state.clone(),
        });

        let ready = self.wait_ready(&output, &state, wait_for, timeout, cancel).await?;
        Ok(Started { info: self.get(session, name).unwrap_or(info), ready })
    }

    /// Attend un texte dans la sortie, ou une réponse HTTP si `wait_for` est une adresse.
    async fn wait_ready(
        &self,
        output: &Mutex<String>,
        state: &Mutex<(bool, Option<i32>)>,
        wait_for: &str,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<Readiness> {
        let wait_for = wait_for.trim();
        if wait_for.is_empty() {
            // Laisser le temps à une erreur immédiate d'apparaître.
            tokio::time::sleep(Duration::from_millis(800)).await;
            return Ok(if lock(state).0 { Readiness::NotAsked } else { Readiness::Exited });
        }
        let url = wait_for.starts_with("http://") || wait_for.starts_with("https://");
        let client = reqwest::Client::builder().timeout(Duration::from_secs(2)).no_proxy().build()?;
        let start = Instant::now();
        loop {
            if cancel.is_cancelled() {
                return Err(AppError::Cancelled);
            }
            if url {
                if client.get(wait_for).send().await.is_ok() {
                    return Ok(Readiness::Ready);
                }
            } else if lock(output).contains(wait_for) {
                return Ok(Readiness::Ready);
            }
            if !lock(state).0 {
                return Ok(Readiness::Exited);
            }
            if start.elapsed() > timeout {
                return Ok(Readiness::TimedOut);
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    fn remove(&self, session: &str, name: &str) -> Option<Proc> {
        let mut map = lock(&self.by_session);
        let v = map.get_mut(session)?;
        let i = v.iter().position(|p| p.info.name == name)?;
        Some(v.remove(i))
    }

    /// Arrête le processus et ses descendants. Rend sa dernière sortie.
    pub async fn stop(&self, session: &str, name: &str) -> Option<ProcessInfo> {
        let p = self.remove(session, name)?;
        if lock(&p.state).0 {
            kill_tree(p.info.pid).await;
            // Ce qu'un lanceur déjà arrêté a laissé derrière lui.
            super::job::kill_family(p.info.pid);
            for _ in 0..30 {
                if !lock(&p.state).0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        Some(Self::snapshot(&p))
    }

    /// Processus de toutes les sessions encore en cours (fermeture de l'application).
    pub fn running_pids(&self) -> Vec<u32> {
        lock(&self.by_session).values().flatten().filter(|p| lock(&p.state).0).map(|p| p.info.pid).collect()
    }

    pub async fn stop_all(&self, session: &str) {
        let names: Vec<String> = self.list(session).into_iter().map(|p| p.name).collect();
        for n in names {
            self.stop(session, &n).await;
        }
    }
}

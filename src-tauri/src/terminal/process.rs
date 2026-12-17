//! Exécution non interactive : utilisée par l'agent, Git et les formateurs.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, Result};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Sortie conservée par commande ; au-delà, le milieu est retiré.
const MAX_OUTPUT: usize = 200_000;

/// Cherche un exécutable dans le PATH uniquement, jamais dans le dossier courant :
/// un projet ne doit pas pouvoir substituer son propre `git.exe`.
pub fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(format!("{name}.exe")))
        .find(|p| p.symlink_metadata().is_ok())
}

/// Commande sans fenêtre de console.
pub fn hidden_command(program: impl AsRef<OsStr>) -> Command {
    let mut c = Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

/// PowerShell 7 si présent (il accepte `&&`), sinon Windows PowerShell.
pub fn powershell() -> &'static Path {
    static SHELL: LazyLock<PathBuf> =
        LazyLock::new(|| find_program("pwsh").or_else(|| find_program("powershell")).unwrap_or("powershell.exe".into()));
    &SHELL
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandOutput {
    pub command: String,
    pub exit_code: Option<i32>,
    pub output: String,
    pub timed_out: bool,
    pub duration_ms: u64,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0) && !self.timed_out
    }
}

async fn pump(mut r: impl AsyncRead + Unpin, buf: Arc<Mutex<Vec<u8>>>, on_chunk: Arc<dyn Fn(String) + Send + Sync>) {
    let mut chunk = [0u8; 8192];
    while let Ok(n) = r.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        {
            let mut b = buf.lock().unwrap_or_else(|e| e.into_inner());
            b.extend_from_slice(&chunk[..n]);
            if b.len() > MAX_OUTPUT * 2 {
                let cut = b.len() - MAX_OUTPUT / 2;
                b.drain(MAX_OUTPUT / 2..cut);
            }
        }
        on_chunk(String::from_utf8_lossy(&chunk[..n]).into_owned());
    }
}

/// Exécute une ligne PowerShell dans `cwd`. L'arbre de processus entier est arrêté
/// en cas d'annulation ou de dépassement du délai.
pub async fn run_shell(
    command: &str,
    cwd: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
    on_chunk: Arc<dyn Fn(String) + Send + Sync>,
) -> Result<CommandOutput> {
    let script = format!(
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8;$ProgressPreference='SilentlyContinue';$LASTEXITCODE=$null;\n\
         {command}\n\
         if($null -ne $LASTEXITCODE){{exit $LASTEXITCODE}}elseif(-not $?){{exit 1}}"
    );
    let start = std::time::Instant::now();
    let mut child = hidden_command(powershell())
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &script])
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .env("CARGO_TERM_COLOR", "never")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| AppError::msg(format!("Impossible de lancer PowerShell : {e}")))?;

    let buf = Arc::new(Mutex::new(Vec::new()));
    let mut readers = tokio::task::JoinSet::new();
    if let Some(o) = child.stdout.take() {
        readers.spawn(pump(o, buf.clone(), on_chunk.clone()));
    }
    if let Some(e) = child.stderr.take() {
        readers.spawn(pump(e, buf.clone(), on_chunk));
    }

    let pid = child.id();
    let (status, timed_out) = tokio::select! {
        s = child.wait() => (Some(s?), false),
        _ = tokio::time::sleep(timeout) => (None, true),
        _ = cancel.cancelled() => (None, false),
    };
    if status.is_none() {
        if let Some(pid) = pid {
            kill_tree(pid).await;
        }
        let _ = child.kill().await;
    }
    // Un processus resté en arrière-plan peut garder la sortie ouverte : on n'attend pas sa fin.
    let _ = tokio::time::timeout(Duration::from_secs(2), async { while readers.join_next().await.is_some() {} }).await;
    readers.abort_all();
    if cancel.is_cancelled() && status.is_none() {
        return Err(AppError::Cancelled);
    }

    let bytes = std::mem::take(&mut *buf.lock().unwrap_or_else(|e| e.into_inner()));
    Ok(CommandOutput {
        command: command.into(),
        exit_code: status.and_then(|s| s.code()),
        output: strip_ansi(&String::from_utf8_lossy(&bytes)),
        timed_out,
        duration_ms: start.elapsed().as_millis() as u64,
    })
}

pub async fn kill_tree(pid: u32) {
    let _ = hidden_command("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).output().await;
}

fn strip_ansi(s: &str) -> String {
    static RE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)").expect("expression valide")
    });
    RE.replace_all(s, "").replace("\r\n", "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn run(cmd: &str, t: u64, c: &CancellationToken) -> Result<CommandOutput> {
        run_shell(cmd, &std::env::temp_dir(), Duration::from_secs(t), c, Arc::new(|_| {})).await
    }

    #[tokio::test]
    async fn captures_output_and_codes() {
        let c = CancellationToken::new();
        let o = run("Write-Output 'été \"q\"'; cmd /c exit 3", 30, &c).await.unwrap();
        assert_eq!((o.exit_code, o.output.trim()), (Some(3), "été \"q\""));
        assert!(run("echo ok", 30, &c).await.unwrap().success());
        assert!(!run("commande-inexistante", 30, &c).await.unwrap().success());
    }

    #[tokio::test]
    async fn timeout_and_cancel_kill_children() {
        let c = CancellationToken::new();
        let t = std::time::Instant::now();
        assert!(run("ping -n 40 127.0.0.1", 2, &c).await.unwrap().timed_out);
        let c2 = c.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            c2.cancel();
        });
        assert!(matches!(run("ping -n 40 127.0.0.1", 60, &c).await, Err(AppError::Cancelled)));
        assert!(t.elapsed() < Duration::from_secs(20));
    }
}

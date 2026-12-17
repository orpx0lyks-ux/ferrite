//! Client JSON-RPC sur stdio : une ligne JSON par message, dans chaque sens.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, Result};
use crate::terminal::process::hidden_command;

const PROTOCOL: &str = "2025-06-18";
/// Le premier lancement par npx peut télécharger le paquet.
const START_TIMEOUT: Duration = Duration::from_secs(180);
const STDERR_KEPT: usize = 4000;

#[derive(Debug, Clone)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub schema: Value,
    /// Le serveur annonce un outil sans effet de bord (`readOnlyHint`).
    pub read_only: bool,
    /// Le serveur ne garantit pas l'absence d'effet destructif (vrai par défaut selon MCP).
    pub destructive: bool,
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<std::result::Result<Value, String>>>>>;

pub struct Client {
    command: String,
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    pending: Pending,
    next: AtomicU64,
    alive: Arc<AtomicBool>,
    stderr: Arc<Mutex<String>>,
    child: Mutex<Option<Child>>,
    pub server: String,
    pub tools: Vec<McpTool>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Cherche le programme dans le PATH, avec les extensions de Windows (`npx` est un `.cmd`).
/// Jamais dans le dossier courant.
fn resolve(program: &str) -> Option<PathBuf> {
    let p = PathBuf::from(program);
    if p.is_absolute() {
        return p.is_file().then_some(p);
    }
    if program.contains(['/', '\\']) {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).filter(|d| d.is_absolute()).find_map(|d| {
        ["exe", "cmd", "bat", "com"].iter().map(|e| d.join(format!("{program}.{e}"))).find(|f| f.is_file())
    })
}

impl Client {
    pub fn command(&self) -> &str {
        &self.command
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub async fn start(command: &str) -> Result<Self> {
        let parts = super::split_command(command);
        let Some((program, args)) = parts.split_first() else { return Err(AppError::msg("commande vide")) };
        let exe = resolve(program).ok_or_else(|| AppError::msg(format!("programme introuvable : {program}")))?;
        // Hors du projet : un projet ne doit pas pouvoir influencer le serveur (.npmrc, etc.).
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let mut child = hidden_command(&exe)
            .args(args)
            .current_dir(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| AppError::msg(format!("lancement impossible : {e}")))?;
        let stdin = Arc::new(tokio::sync::Mutex::new(child.stdin.take().expect("stdin")));
        let (stdout, mut err) = (child.stdout.take().expect("stdout"), child.stderr.take().expect("stderr"));
        let pending: Pending = Arc::default();
        let alive = Arc::new(AtomicBool::new(true));
        let stderr = Arc::new(Mutex::new(String::new()));

        let log = stderr.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = err.read(&mut buf).await {
                let mut s = lock(&log);
                s.push_str(&String::from_utf8_lossy(&buf[..n]));
                if s.len() > STDERR_KEPT * 2 {
                    let cut = s.len() - STDERR_KEPT;
                    let cut = (cut..s.len()).find(|i| s.is_char_boundary(*i)).unwrap_or(s.len());
                    s.drain(..cut);
                }
            }
        });

        let (p, a, w, log) = (pending.clone(), alive.clone(), stdin.clone(), stderr.clone());
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else { continue };
                let id = msg.get("id").cloned();
                if let Some(method) = msg.get("method").and_then(Value::as_str) {
                    // Requête du serveur : on répond pour qu'il ne reste pas bloqué.
                    if let Some(id) = id {
                        let reply = match method {
                            "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                            "roots/list" => json!({"jsonrpc": "2.0", "id": id, "result": {"roots": []}}),
                            _ => json!({"jsonrpc": "2.0", "id": id,
                                "error": {"code": -32601, "message": "non pris en charge par Ferrite"}}),
                        };
                        let _ = write(&w, &reply).await;
                    }
                    continue;
                }
                let Some(id) = id.and_then(|v| v.as_u64()) else { continue };
                if let Some(tx) = lock(&p).remove(&id) {
                    let r = match msg.get("error") {
                        Some(e) => Err(e["message"].as_str().unwrap_or("erreur du serveur").to_string()),
                        None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    let _ = tx.send(r);
                }
            }
            a.store(false, Ordering::SeqCst);
            let why = tail(&lock(&log));
            for (_, tx) in lock(&p).drain() {
                let _ = tx.send(Err(format!("le serveur s'est arrêté{why}")));
            }
        });

        let mut client = Self {
            command: command.into(),
            stdin,
            pending,
            next: AtomicU64::new(1),
            alive,
            stderr,
            child: Mutex::new(Some(child)),
            server: String::new(),
            tools: vec![],
        };
        let never = CancellationToken::new();
        let init = client
            .request(
                "initialize",
                json!({"protocolVersion": PROTOCOL, "capabilities": {},
                    "clientInfo": {"name": "Ferrite", "version": env!("CARGO_PKG_VERSION")}}),
                START_TIMEOUT,
                &never,
            )
            .await?;
        let info = &init["serverInfo"];
        client.server = format!("{} {}", info["name"].as_str().unwrap_or("?"), info["version"].as_str().unwrap_or(""))
            .trim()
            .to_string();
        write(&client.stdin, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await?;

        let mut cursor: Option<String> = None;
        loop {
            let params = cursor.as_ref().map_or(json!({}), |c| json!({"cursor": c}));
            let page = client.request("tools/list", params, START_TIMEOUT, &never).await?;
            for t in page["tools"].as_array().into_iter().flatten() {
                client.tools.push(McpTool {
                    name: t["name"].as_str().unwrap_or("").into(),
                    description: t["description"].as_str().unwrap_or("").trim().into(),
                    schema: t.get("inputSchema").cloned().unwrap_or(json!({"type": "object"})),
                    read_only: t["annotations"]["readOnlyHint"].as_bool().unwrap_or(false),
                    destructive: t["annotations"]["destructiveHint"].as_bool().unwrap_or(true),
                });
            }
            cursor = page["nextCursor"].as_str().filter(|c| !c.is_empty()).map(String::from);
            if cursor.is_none() {
                break;
            }
        }
        Ok(client)
    }

    /// Envoie une requête et attend sa réponse. Une annulation est signalée au serveur.
    pub async fn request(&self, method: &str, params: Value, timeout: Duration, cancel: &CancellationToken) -> Result<Value> {
        if !self.is_alive() {
            return Err(AppError::msg(format!("le serveur s'est arrêté{}", tail(&lock(&self.stderr)))));
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id, tx);
        write(&self.stdin, &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).await?;
        let outcome = tokio::select! {
            r = rx => Some(r.unwrap_or_else(|_| Err("le serveur s'est arrêté".into()))),
            _ = tokio::time::sleep(timeout) => None,
            _ = cancel.cancelled() => {
                self.abandon(id, "annulé par l'utilisateur").await;
                return Err(AppError::Cancelled);
            }
        };
        match outcome {
            Some(r) => r.map_err(AppError::Msg),
            None => {
                self.abandon(id, "délai dépassé").await;
                Err(AppError::msg(format!("pas de réponse après {} s", timeout.as_secs())))
            }
        }
    }

    async fn abandon(&self, id: u64, reason: &str) {
        lock(&self.pending).remove(&id);
        let note = json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": id, "reason": reason}});
        let _ = write(&self.stdin, &note).await;
    }

    /// Appelle un outil et rend son résultat en texte. `Err` si le serveur signale un échec.
    pub async fn call(&self, tool: &str, args: Value, timeout: Duration, cancel: &CancellationToken) -> Result<String> {
        let r = self.request("tools/call", json!({"name": tool, "arguments": args}), timeout, cancel).await?;
        let mut parts = Vec::new();
        for c in r["content"].as_array().into_iter().flatten() {
            match c["type"].as_str() {
                Some("text") => parts.push(c["text"].as_str().unwrap_or("").to_string()),
                Some("resource") => parts.push(
                    c["resource"]["text"].as_str().map_or_else(|| "[ressource binaire]".into(), String::from),
                ),
                Some(other) => parts.push(format!("[contenu {other} non affiché]")),
                None => {}
            }
        }
        if let (true, Some(s)) = (parts.is_empty(), r.get("structuredContent")) {
            parts.push(serde_json::to_string_pretty(s).unwrap_or_default());
        }
        let text = parts.join("\n");
        if r["isError"].as_bool().unwrap_or(false) {
            return Err(AppError::Msg(if text.is_empty() { "échec sans détail".into() } else { text }));
        }
        Ok(text)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // npx lance node dans un sous-processus : arrêter l'arbre entier.
        if let Some(pid) = lock(&self.child).as_ref().and_then(Child::id) {
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

async fn write(stdin: &tokio::sync::Mutex<ChildStdin>, msg: &Value) -> Result<()> {
    let mut line = msg.to_string();
    line.push('\n');
    let mut w = stdin.lock().await;
    w.write_all(line.as_bytes()).await?;
    w.flush().await?;
    Ok(())
}

fn tail(stderr: &str) -> String {
    let t = stderr.trim();
    if t.is_empty() {
        return String::new();
    }
    let start = t.len().saturating_sub(600);
    let start = (start..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(0);
    format!(" : {}", &t[start..])
}

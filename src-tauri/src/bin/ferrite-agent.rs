//! Agent de Ferrite sans fenêtre, piloté par l'extension VS Code.
//!
//! Protocole : une ligne JSON par message sur l'entrée et la sortie standard.
//! - Requête : `{"id": 1, "method": "send", "params": {...}}`
//! - Réponse : `{"id": 1, "result": ...}` ou `{"id": 1, "error": "message"}`
//! - Événement : `{"event": "agent", "session_id": "...", "data": {...}}`
//!
//! Chaque dossier ouvert a sa propre base de sessions, verrouillée tant que l'agent tourne.
//! Les réglages (modèle, outils externes) sont repris de Ferrite à chaque demande.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ferrite_lib::agent::{Agent, AgentEvent, Decision, EventSink, review};
use ferrite_lib::error::{AppError, Result};
use ferrite_lib::sessions::Database;
use ferrite_lib::settings::AppSettings;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};

/// Sortie partagée : réponses et événements ne doivent pas s'entremêler.
static OUT: Mutex<()> = Mutex::new(());

fn emit(v: &Value) {
    let _g = OUT.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

struct StdoutSink;

impl EventSink for StdoutSink {
    fn emit(&self, session_id: &str, event: AgentEvent) {
        emit(&json!({"event": "agent", "session_id": session_id, "data": event}));
    }
}

/// Dossier de données de Ferrite : le même que l'application (`%APPDATA%\dev.ferrite.ide`).
fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("FERRITE_DATA_DIR") {
        return d.into();
    }
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    appdata.join("dev.ferrite.ide")
}

/// Empreinte stable du chemin, insensible à la casse comme Windows.
fn workspace_key(p: &Path) -> String {
    let s = p.to_string_lossy().to_lowercase().replace('/', "\\");
    let s = s.trim_end_matches('\\');
    // FNV-1a 64 bits : suffisant pour nommer un fichier.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Réglages de l'application Ferrite, lus sans écrire dans sa base.
fn ferrite_settings(dir: &Path) -> Option<AppSettings> {
    let path = dir.join("ferrite.db");
    if !path.exists() {
        return None;
    }
    let conn = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    let raw: String = conn.query_row("SELECT value FROM settings WHERE key = 'app'", [], |r| r.get(0)).ok()?;
    serde_json::from_str(&raw).ok()
}

struct Server {
    db: Arc<Database>,
    agent: Arc<Agent>,
    workspace: PathBuf,
    data: PathBuf,
}

impl Server {
    fn sync_settings(&self) -> Result<()> {
        if let Some(mut s) = ferrite_settings(&self.data).filter(|s| s.validate().is_ok()) {
            // Dossiers autorisés depuis VS Code : gardés en plus de ceux de Ferrite.
            for d in self.db.settings()?.trusted_dirs {
                if !s.trusted_dirs.iter().any(|x| x.eq_ignore_ascii_case(&d)) {
                    s.trusted_dirs.push(d);
                }
            }
            self.db.save_settings(&s)?;
        }
        Ok(())
    }

    fn own(&self, id: &str) -> Result<()> {
        // Une session d'un autre dossier n'est pas accessible depuis cette fenêtre.
        let s = self.db.session(id)?;
        if Path::new(&s.workspace) != self.workspace {
            return Err(AppError::msg("Session d'un autre dossier"));
        }
        Ok(())
    }

    async fn handle(&self, method: &str, p: &Value) -> Result<Value> {
        let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Ok(match method {
            "hello" => json!({
                "version": env!("CARGO_PKG_VERSION"),
                "workspace": self.workspace,
                "settings": self.db.settings()?.ai,
                "mcp": self.db.settings()?.mcp_servers.iter().filter(|m| m.enabled).map(|m| &m.name).collect::<Vec<_>>(),
                "ferrite_settings": ferrite_settings(&self.data).is_some(),
            }),
            "sessions" => json!(self.db.list_sessions("")?),
            "session_new" => {
                let name = match s("name").trim() {
                    "" => "VS Code".to_string(),
                    n => n.to_string(),
                };
                json!(self.db.create_session(&name, &self.workspace)?)
            }
            "session_open" => {
                let id = s("id");
                self.own(&id)?;
                json!({
                    "session": self.db.session(&id)?,
                    "messages": self.db.messages(&id)?,
                    "operations": self.db.operations(&id)?,
                    "changes": self.db.changes(&id)?,
                    "agent": self.agent.snapshot(&id),
                    "processes": self.agent.automation.processes.list(&id),
                })
            }
            "session_rename" => {
                self.own(&s("id"))?;
                self.db.rename_session(&s("id"), &s("name"))?;
                Value::Null
            }
            "session_delete" => {
                let id = s("id");
                self.own(&id)?;
                self.agent.stop_and_wait(&id).await;
                self.db.delete_session(&id)?;
                Value::Null
            }
            "session_settings" => {
                let id = s("id");
                self.own(&id)?;
                self.db.save_session_settings(&id, p.get("settings").unwrap_or(&Value::Null))?;
                json!(self.db.effective_ai_settings(&self.db.session(&id)?)?)
            }
            "send" => {
                let id = s("session");
                self.own(&id)?;
                self.sync_settings()?;
                self.agent.send(&id, &s("text"))?;
                Value::Null
            }
            "processes" => json!(self.agent.automation.processes.list(&s("session"))),
            "process_stop" => {
                let (id, name) = (s("session"), s("name"));
                self.agent.automation.processes.stop(&id, &name).await;
                self.agent.automation.forget(&id, &name).await;
                json!(self.agent.automation.processes.list(&id))
            }
            "stop" => {
                self.agent.stop(&s("session"));
                Value::Null
            }
            "decide" => {
                let d: Decision = serde_json::from_value(p.get("decision").cloned().unwrap_or(Value::Null))
                    .map_err(|e| AppError::msg(format!("Décision invalide : {e}")))?;
                if !self.agent.resolve(&s("id"), d) {
                    return Err(AppError::msg("Cette demande n'est plus en attente"));
                }
                Value::Null
            }
            "diff" => {
                self.own(&s("session"))?;
                json!(review::pending_diff(&self.db, &s("session"), &s("path"))?)
            }
            "review" => {
                let id = s("session");
                self.own(&id)?;
                let ids: Vec<String> = serde_json::from_value(p.get("ids").cloned().unwrap_or(json!([])))?;
                if p.get("accept").and_then(Value::as_bool).unwrap_or(false) {
                    review::accept(&self.db, &id, &ids)?;
                } else {
                    if self.agent.is_running(&id) {
                        return Err(AppError::msg("Arrêter l'agent avant d'annuler ses modifications"));
                    }
                    let sandbox = ferrite_lib::security::Sandbox::new(&self.workspace)?;
                    review::revert(&self.db, &sandbox, &id, &ids)?;
                }
                json!(self.db.changes(&id)?)
            }
            other => return Err(AppError::msg(format!("Méthode inconnue : {other}"))),
        })
    }
}

/// Empêche deux agents de travailler sur la même base (deux fenêtres sur le même dossier).
fn lock_file(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(path)
}

#[tokio::main]
async fn main() {
    ferrite_lib::automation::job::guardian_main_if_requested();
    ferrite_lib::automation::job::enable_guardian();
    let mut args = std::env::args().skip(1);
    let mut workspace = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--workspace" => workspace = args.next(),
            "--version" => {
                println!("{}", env!("CARGO_PKG_VERSION"));
                return;
            }
            _ => {}
        }
    }
    let fail = |m: String| -> ! {
        emit(&json!({"event": "fatal", "message": m}));
        std::process::exit(1)
    };
    let Some(workspace) = workspace else { fail("Argument --workspace manquant".into()) };
    let workspace = match std::fs::canonicalize(&workspace) {
        Ok(p) => PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\")),
        Err(e) => fail(format!("Dossier inaccessible : {workspace} ({e})")),
    };
    let data = data_dir();
    let dir = data.join("vscode");
    let key = workspace_key(&workspace);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        fail(format!("Impossible de créer {} : {e}", dir.display()));
    }
    let _lock = match lock_file(&dir.join(format!("{key}.lock"))) {
        Ok(f) => f,
        Err(_) => fail("Un autre agent Ferrite travaille déjà sur ce dossier (autre fenêtre VS Code ?)".into()),
    };
    let db = match Database::open(&dir.join(format!("{key}.db"))) {
        Ok(d) => Arc::new(d),
        Err(e) => fail(format!("Base de sessions inutilisable : {e}")),
    };
    let agent = Agent::new(db.clone(), Arc::new(StdoutSink));
    let server = Arc::new(Server { db, agent, workspace, data });
    let _ = server.sync_settings();
    emit(&json!({"event": "ready"}));

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else { continue };
        let server = server.clone();
        tokio::spawn(async move {
            let id = msg.get("id").cloned().unwrap_or(Value::Null);
            let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
            let params = msg.get("params").cloned().unwrap_or(json!({}));
            match server.handle(method, &params).await {
                Ok(result) => emit(&json!({"id": id, "result": result})),
                Err(e) => emit(&json!({"id": id, "error": e.to_string()})),
            }
        });
    }
    // Entrée fermée : VS Code s'est arrêté. Les sessions en cours sont arrêtées proprement.
    let running: Vec<String> =
        server.db.list_sessions("").unwrap_or_default().into_iter().map(|s| s.id).collect();
    for id in running {
        server.agent.stop_and_wait(&id).await;
    }
    ferrite_lib::automation::desktop::release();
}

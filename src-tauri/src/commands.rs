//! Commandes exposées à l'interface. Couche mince : toute la logique est dans les modules.
//!
//! Les commandes synchrones sont déclarées `(async)` pour ne jamais bloquer le fil de
//! l'interface avec des accès disque.

use serde::Serialize;
use serde_json::Value;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, State};

use crate::agent::{Decision, Snapshot, review};
use crate::ai::client::ChatClient;
use crate::app::AppState;
use crate::browser::{self, Bounds};
use crate::editor::format;
use crate::error::{AppError, Result};
use crate::filesystem::explorer::{self, Entry};
use crate::filesystem::reader::{self, Encoding, TextFile};
use crate::filesystem::search::{self, SearchOptions, SearchResult};
use crate::filesystem::watcher::FsChange;
use crate::filesystem::{watcher::ProjectWatcher, writer};
use crate::git::{Repo, repository as repo};
use crate::project::analyzer::{self, Location};
use crate::security::Sandbox;
use crate::sessions::{Change, Message, Operation, Session};
use crate::settings::AppSettings;
use crate::terminal::pty::{PtyEvent, TerminalInfo};

type St<'a> = State<'a, AppState>;

impl AppState {
    fn sandbox(&self, session: &str) -> Result<Sandbox> {
        Sandbox::new(self.db.session(session)?.workspace.as_ref())
    }
}

// --- Paramètres ---

#[tauri::command(async)]
pub fn settings_get(st: St) -> Result<AppSettings> {
    st.db.settings()
}

#[tauri::command(async)]
pub fn settings_save(st: St, settings: AppSettings) -> Result<()> {
    st.db.save_settings(&settings)
}

#[tauri::command]
pub async fn update_check(
    app: tauri::AppHandle,
    pending: tauri::State<'_, crate::updates::PendingUpdate>,
) -> Result<Option<crate::updates::UpdateInfo>> {
    crate::updates::check(&app, &pending).await
}

#[tauri::command]
pub async fn update_install(
    pending: tauri::State<'_, crate::updates::PendingUpdate>,
    on_progress: tauri::ipc::Channel<crate::updates::Progress>,
) -> Result<()> {
    crate::updates::install(&pending, on_progress).await
}

#[derive(Serialize)]
pub struct McpProbe {
    server: String,
    tools: Vec<String>,
}

/// Démarre un serveur MCP le temps d'en lister les outils.
#[tauri::command]
pub async fn mcp_test(command: String) -> Result<McpProbe> {
    let c = crate::mcp::Client::start(&command).await?;
    Ok(McpProbe { server: c.server.clone(), tools: c.tools.iter().map(|t| t.name.clone()).collect() })
}

#[tauri::command]
pub async fn ai_models(base_url: String) -> Result<Vec<String>> {
    ChatClient::new(&base_url)?.models().await
}

// --- Sessions ---

#[derive(Serialize)]
pub struct SessionData {
    session: Session,
    messages: Vec<Message>,
    operations: Vec<Operation>,
    changes: Vec<Change>,
    agent: Snapshot,
    processes: Vec<crate::automation::ProcessInfo>,
    /// Le dossier de travail est-il toujours accessible ?
    available: bool,
}

#[tauri::command(async)]
pub fn session_list(st: St, query: String) -> Result<Vec<Session>> {
    st.db.list_sessions(&query)
}

#[tauri::command(async)]
pub fn session_create(st: St, name: String, workspace: String) -> Result<Session> {
    st.db.create_session(&name, workspace.trim().as_ref())
}

/// Ouvre une session : charge son historique et surveille son dossier.
#[tauri::command(async)]
pub fn session_open(st: St, id: String, on_change: Channel<FsChange>) -> Result<SessionData> {
    let session = st.db.session(&id)?;
    let sandbox = Sandbox::new(session.workspace.as_ref()).ok();
    let watcher = sandbox.clone().and_then(|sb| ProjectWatcher::start(sb, move |c| drop(on_change.send(c))).ok());
    *st.watcher.lock().unwrap_or_else(|e| e.into_inner()) = watcher;
    Ok(SessionData {
        messages: st.db.messages(&id)?,
        operations: st.db.operations(&id)?,
        changes: st.db.changes(&id)?,
        agent: st.agent.snapshot(&id),
        processes: st.agent.automation.processes.list(&id),
        available: sandbox.is_some(),
        session,
    })
}

#[tauri::command(async)]
pub fn session_rename(st: St, id: String, name: String) -> Result<()> {
    st.db.rename_session(&id, &name)
}

#[tauri::command]
pub async fn session_delete(st: St<'_>, id: String) -> Result<()> {
    st.agent.stop_and_wait(&id).await;
    st.terminals.close_session(&id);
    st.db.delete_session(&id)
}

#[tauri::command(async)]
pub fn session_save_ui(st: St, id: String, state: Value) -> Result<()> {
    st.db.save_ui_state(&id, &state)
}

#[tauri::command(async)]
pub fn session_save_settings(st: St, id: String, settings: Value) -> Result<()> {
    st.db.save_session_settings(&id, &settings)
}

// --- Fichiers ---

#[tauri::command(async)]
pub fn fs_list(st: St, session: String, path: String) -> Result<Vec<Entry>> {
    explorer::list_directory(&st.sandbox(&session)?, &path)
}

#[tauri::command(async)]
pub fn fs_read(st: St, session: String, path: String) -> Result<TextFile> {
    reader::read_text(&st.sandbox(&session)?.resolve(&path)?)
}

#[tauri::command(async)]
pub fn fs_save(
    st: St,
    session: String,
    path: String,
    content: String,
    encoding: Encoding,
    expected: Option<String>,
) -> Result<String> {
    let abs = st.sandbox(&session)?.resolve_writable(&path)?;
    writer::save_text(&abs, &content, encoding, expected.as_deref())
}

#[tauri::command(async)]
pub fn fs_create(st: St, session: String, path: String, is_dir: bool) -> Result<()> {
    writer::create(&st.sandbox(&session)?.resolve_writable(&path)?, is_dir)
}

#[tauri::command(async)]
pub fn fs_rename(st: St, session: String, from: String, to: String) -> Result<()> {
    let sb = st.sandbox(&session)?;
    writer::rename(&sb.resolve_writable(&from)?, &sb.resolve_writable(&to)?)
}

#[tauri::command(async)]
pub fn fs_delete(st: St, session: String, path: String) -> Result<()> {
    writer::trash(&st.sandbox(&session)?.resolve_writable(&path)?)
}

#[tauri::command(async)]
pub fn fs_search(st: St, session: String, query: String, options: SearchOptions) -> Result<SearchResult> {
    search::search_in_files(&st.sandbox(&session)?, &query, &options, 2000)
}

#[tauri::command(async)]
pub fn fs_find(st: St, session: String, pattern: String) -> Result<Vec<String>> {
    search::search_files(&st.sandbox(&session)?, &pattern, 100)
}

// --- Éditeur ---

#[tauri::command]
pub async fn code_format(st: St<'_>, session: String, path: String, content: String) -> Result<String> {
    let sb = st.sandbox(&session)?;
    format::format_code(&sb.resolve(&path)?, sb.root(), &content).await
}

#[tauri::command(async)]
pub fn code_definitions(st: St, session: String, path: String, symbol: String) -> Result<Vec<Location>> {
    analyzer::find_definitions(&st.sandbox(&session)?, &symbol, Some(path.as_ref()))
}

#[tauri::command(async)]
pub fn code_references(st: St, session: String, symbol: String) -> Result<Vec<Location>> {
    analyzer::find_references(&st.sandbox(&session)?, &symbol, 500)
}

// --- Agent ---

#[tauri::command]
pub async fn agent_send(st: St<'_>, session: String, text: String) -> Result<()> {
    st.agent.send(&session, &text)
}

#[tauri::command]
pub async fn agent_compact(st: St<'_>, session: String) -> Result<()> {
    st.agent.compact(&session)
}

#[tauri::command]
pub async fn agent_web_search(st: St<'_>, session: String, query: String) -> Result<()> {
    st.agent.web_search(&session, &query)
}

#[tauri::command(async)]
pub fn agent_stop(st: St, session: String) {
    st.agent.stop(&session)
}

#[tauri::command(async)]
pub fn agent_decide(st: St, id: String, decision: Decision) -> Result<()> {
    if st.agent.resolve(&id, decision) { Ok(()) } else { Err(AppError::msg("Cette demande n'est plus en attente")) }
}

#[derive(Serialize)]
pub struct ModelServerInfo {
    #[serde(flatten)]
    state: crate::model_server::ServerState,
    log: String,
}

fn model_info(st: &AppState) -> ModelServerInfo {
    ModelServerInfo { state: st.model.state(), log: st.model.log_path().to_string_lossy().to_string() }
}

#[tauri::command]
pub fn model_server_status(st: St) -> ModelServerInfo {
    model_info(&st)
}

/// Démarre le serveur du modèle maintenant et attend qu'il réponde.
#[tauri::command]
pub async fn model_server_start(st: St<'_>) -> Result<ModelServerInfo> {
    let settings = st.db.settings()?;
    let model = st.model.clone();
    model.ensure(&settings, true).await;
    Ok(model_info(&st))
}

/// Modèles du catalogue : présents ou non, téléchargement en cours.
#[tauri::command(async)]
pub fn model_catalog(st: St) -> Result<Vec<crate::models::ModelInfo>> {
    Ok(st.downloads.catalog(&st.db.settings()?))
}

#[tauri::command(async)]
pub fn model_download(st: St, id: String) -> Result<String> {
    let dir = crate::models::download_dir(&st.db.settings()?);
    st.downloads.start(&id, dir.clone()).map_err(AppError::Msg)?;
    Ok(dir.to_string_lossy().to_string())
}

#[tauri::command]
pub fn model_download_cancel(st: St, id: String) {
    st.downloads.cancel(&id);
}

#[tauri::command]
pub fn model_server_stop(st: St) -> ModelServerInfo {
    st.model.stop();
    model_info(&st)
}

#[tauri::command(async)]
pub fn agent_processes(st: St, session: String) -> Vec<crate::automation::ProcessInfo> {
    st.agent.automation.processes.list(&session)
}

/// Arrête un programme lancé par l'agent et rend la liste à jour.
#[tauri::command]
pub async fn agent_process_stop(st: St<'_>, session: String, name: String) -> Result<Vec<crate::automation::ProcessInfo>> {
    st.agent.automation.processes.stop(&session, &name).await;
    st.agent.automation.forget(&session, &name).await;
    Ok(st.agent.automation.processes.list(&session))
}

#[tauri::command(async)]
pub fn change_diff(st: St, session: String, path: String) -> Result<review::ReviewDiff> {
    review::pending_diff(&st.db, &session, &path)
}

/// Accepte ou annule des modifications, puis retourne la liste à jour.
#[tauri::command(async)]
pub fn change_review(st: St, session: String, ids: Vec<String>, accept: bool) -> Result<Vec<Change>> {
    if accept {
        review::accept(&st.db, &session, &ids)?;
    } else {
        if st.agent.is_running(&session) {
            return Err(AppError::msg("Arrêter l'agent avant d'annuler ses modifications"));
        }
        review::revert(&st.db, &st.sandbox(&session)?, &session, &ids)?;
    }
    st.db.changes(&session)
}

// --- Terminal ---

#[tauri::command(async)]
pub fn terminal_create(
    st: St,
    session: String,
    shell: String,
    cols: u16,
    rows: u16,
    on_output: Channel<InvokeResponseBody>,
) -> Result<TerminalInfo> {
    let sb = st.sandbox(&session)?;
    st.terminals.create(&session, &shell, sb.root(), (cols, rows), move |e| {
        // Sortie en octets bruts ; la fin est signalée par un message JSON.
        let _ = on_output.send(match e {
            PtyEvent::Output(b) => InvokeResponseBody::Raw(b),
            PtyEvent::Exit(code) => InvokeResponseBody::Json(format!("{{\"exit\":{code}}}")),
        });
    })
}

#[tauri::command(async)]
pub fn terminal_write(st: St, id: String, data: String) -> Result<()> {
    st.terminals.write(&id, &data)
}

#[tauri::command(async)]
pub fn terminal_resize(st: St, id: String, cols: u16, rows: u16) -> Result<()> {
    st.terminals.resize(&id, cols, rows)
}

#[tauri::command(async)]
pub fn terminal_close(st: St, id: String) {
    st.terminals.close(&id)
}

// --- Navigateur (asynchrone : créer une webview depuis le fil principal bloquerait) ---

#[tauri::command]
pub async fn browser_open(app: AppHandle, tab: String, url: String, bounds: Bounds) -> Result<()> {
    browser::open(&app, &tab, &url, bounds)
}

#[tauri::command]
pub async fn browser_action(app: AppHandle, tab: String, action: String) -> Result<()> {
    browser::action(&app, &tab, &action)
}

#[tauri::command]
pub async fn browser_layout(app: AppHandle, tab: Option<String>, bounds: Option<Bounds>) -> Result<()> {
    browser::layout(&app, tab.as_deref().zip(bounds))
}

// --- Git ---

#[tauri::command]
pub async fn git_status(st: St<'_>, session: String) -> Result<repo::Status> {
    Repo::new(&st.sandbox(&session)?)?.status().await
}

#[tauri::command]
pub async fn git_init(st: St<'_>, session: String) -> Result<()> {
    Repo::new(&st.sandbox(&session)?)?.init().await
}

#[tauri::command]
pub async fn git_file_diff(st: St<'_>, session: String, path: String, old_path: Option<String>) -> Result<repo::FileDiff> {
    Repo::new(&st.sandbox(&session)?)?.file_diff(&path, old_path.as_deref()).await
}

#[tauri::command]
pub async fn git_log(st: St<'_>, session: String) -> Result<Vec<repo::Commit>> {
    Repo::new(&st.sandbox(&session)?)?.log(100).await
}

#[tauri::command]
pub async fn git_show(st: St<'_>, session: String, hash: String) -> Result<String> {
    Repo::new(&st.sandbox(&session)?)?.show(&hash).await
}

#[tauri::command]
pub async fn git_stage(st: St<'_>, session: String, paths: Vec<String>, stage: bool) -> Result<()> {
    let sb = st.sandbox(&session)?;
    let repo = Repo::new(&sb)?;
    if stage { repo.stage(&paths).await } else { repo.unstage(&paths).await }
}

#[tauri::command]
pub async fn git_commit(st: St<'_>, session: String, message: String) -> Result<String> {
    Repo::new(&st.sandbox(&session)?)?.commit(&message).await
}

#[tauri::command]
pub async fn git_identity(st: St<'_>, session: String, name: String, email: String) -> Result<()> {
    Repo::new(&st.sandbox(&session)?)?.set_identity(&name, &email).await
}

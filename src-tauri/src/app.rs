//! Assemblage de l'application Tauri : état partagé, événements, commandes.

use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::ipc::Invoke;
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::agent::{Agent, AgentEvent, EventSink};
use crate::commands as c;
use crate::filesystem::watcher::ProjectWatcher;
use crate::sessions::Database;
use crate::terminal::pty::TerminalManager;

pub struct AppState {
    pub db: Arc<Database>,
    pub agent: Arc<Agent>,
    pub terminals: TerminalManager,
    pub watcher: Mutex<Option<ProjectWatcher>>,
    pub model: Arc<crate::model_server::ModelServer>,
    pub downloads: Arc<crate::models::Downloads>,
}

#[derive(Clone, Serialize)]
struct Envelope<'a> {
    session_id: &'a str,
    event: AgentEvent,
}

struct TauriSink(AppHandle);

impl EventSink for TauriSink {
    fn emit(&self, session_id: &str, event: AgentEvent) {
        let _ = self.0.emit_to("main", "agent", Envelope { session_id, event });
    }
}

pub fn run() {
    let handler: Box<dyn Fn(Invoke<Wry>) -> bool + Send + Sync> = Box::new(tauri::generate_handler![
        c::settings_get, c::settings_save, c::ai_models, c::mcp_test, c::update_check, c::update_install,
        c::session_list, c::session_create, c::session_open, c::session_rename, c::session_delete,
        c::session_save_ui, c::session_save_settings,
        c::fs_list, c::fs_read, c::fs_save, c::fs_create, c::fs_rename, c::fs_delete, c::fs_search, c::fs_find,
        c::code_format, c::code_definitions, c::code_references,
        c::agent_send, c::agent_compact, c::agent_web_search, c::agent_stop, c::agent_decide, c::agent_processes, c::agent_process_stop, c::model_server_status, c::model_server_start, c::model_server_stop, c::model_catalog, c::model_download, c::model_download_cancel, c::change_diff, c::change_review,
        c::terminal_create, c::terminal_write, c::terminal_resize, c::terminal_close,
        c::browser_open, c::browser_action, c::browser_layout,
        c::git_status, c::git_init, c::git_file_diff, c::git_log, c::git_show, c::git_stage, c::git_commit,
        c::git_identity,
    ]);
    let mut builder = tauri::Builder::default();
    // Une seule instance : deux processus écriraient dans les mêmes sessions. Avec un dossier de
    // données à part (FERRITE_DATA_DIR), aucun conflit : une copie d'essai peut tourner à côté.
    if std::env::var_os("FERRITE_DATA_DIR").is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = app.get_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }));
    }
    let result = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(crate::updates::PendingUpdate::default())
        .setup(|app| {
            let dir = match std::env::var_os("FERRITE_DATA_DIR") {
                Some(d) => d.into(),
                None => app.path().app_data_dir()?,
            };
            let db = Arc::new(Database::open(&dir.join("ferrite.db"))?);
            let agent = Agent::new(db.clone(), Arc::new(TauriSink(app.handle().clone())));
            let model = Arc::new(crate::model_server::ModelServer::new(&dir));
            let _ = agent.model_server.set(model.clone());
            if let Ok(settings) = db.settings() {
                let model = model.clone();
                tauri::async_runtime::spawn(async move { model.ensure(&settings, false).await });
            }
            app.manage(AppState { db, agent, terminals: TerminalManager::default(), watcher: Mutex::new(None), model, downloads: Default::default() });
            Ok(())
        })
        .invoke_handler(move |invoke| {
            // Les pages du navigateur intégré partagent la fenêtre : seule la webview de
            // l'interface peut appeler les commandes Rust.
            if invoke.message.webview_ref().label() != "main" {
                invoke.resolver.reject("Accès refusé");
                return true;
            }
            handler(invoke)
        })
        .build(tauri::generate_context!())
        .map(|app| {
            app.run(|app, event| {
                // Navigateurs de test et bureau virtuel de l'agent disparaissent avec Ferrite.
                if let tauri::RunEvent::Exit = event {
                    if let Some(st) = app.try_state::<AppState>() {
                        st.agent.automation.shutdown_blocking();
                    }
                    crate::automation::desktop::release();
                }
            })
        });
    if let Err(e) = result {
        eprintln!("Ferrite n'a pas pu démarrer : {e}");
        std::process::exit(1);
    }
}

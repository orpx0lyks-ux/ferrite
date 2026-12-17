//! Mises à jour : lecture de `latest.json` publié avec chaque version sur GitHub, vérification
//! de la signature, puis installation par l'installateur NSIS, qui relance Ferrite.

use std::sync::Mutex;

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Url};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::error::{AppError, Result};

/// Mise à jour trouvée par la dernière vérification, prête à être installée.
#[derive(Default)]
pub struct PendingUpdate(Mutex<Option<Update>>);

#[derive(Serialize)]
pub struct UpdateInfo {
    pub current: String,
    pub version: String,
    pub notes: String,
    pub date: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Progress {
    Started { total: Option<u64> },
    Chunk { received: u64 },
    Installing,
}

fn err(e: impl std::fmt::Display) -> AppError {
    AppError::msg(format!("Mise à jour : {e}"))
}

/// `FERRITE_UPDATE_URL` remplace l'adresse de publication, pour essayer une version locale.
/// La signature reste vérifiée avec la clé intégrée à l'application.
fn updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater> {
    let mut b = app.updater_builder();
    if let Ok(url) = std::env::var("FERRITE_UPDATE_URL") {
        b = b.endpoints(vec![Url::parse(&url).map_err(err)?]).map_err(err)?;
    }
    b.build().map_err(err)
}

pub async fn check(app: &AppHandle, pending: &PendingUpdate) -> Result<Option<UpdateInfo>> {
    let update = updater(app)?.check().await.map_err(err)?;
    let info = update.as_ref().map(|u| UpdateInfo {
        current: u.current_version.clone(),
        version: u.version.clone(),
        notes: u.body.clone().unwrap_or_default(),
        date: u.date.map(|d| d.to_string()),
    });
    *pending.0.lock().unwrap_or_else(|e| e.into_inner()) = update;
    Ok(info)
}

/// Télécharge, vérifie et installe. Sous Windows, l'installateur ferme puis relance l'application.
pub async fn install(pending: &PendingUpdate, progress: Channel<Progress>) -> Result<()> {
    let update = pending
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| AppError::msg("Aucune mise à jour à installer : vérifier d'abord"))?;
    let mut received = 0u64;
    let mut started = false;
    let p = progress.clone();
    update
        .download_and_install(
            |chunk, total| {
                if !started {
                    started = true;
                    let _ = p.send(Progress::Started { total });
                }
                received += chunk as u64;
                let _ = p.send(Progress::Chunk { received });
            },
            || {
                let _ = progress.send(Progress::Installing);
            },
        )
        .await
        .map_err(err)
}

//! Demandes d'autorisation adressées à l'utilisateur.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::security::CommandRisk;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalKind {
    Edit,
    Rename,
    Delete,
    Command,
    Commit,
    /// Outil d'un serveur MCP externe.
    External,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApprovalRequest {
    pub id: String,
    pub operation_id: String,
    pub kind: ApprovalKind,
    pub title: String,
    /// Commande, message de commit ou chemin concerné.
    pub detail: String,
    pub risk: CommandRisk,
    pub reason: Option<String>,
    /// Pour une modification : fichier et contenus avant / après.
    pub path: Option<String>,
    pub before: Option<String>,
    pub after: Option<String>,
    /// Commande hors du projet : dossiers qu'« Autoriser ce dossier » ajouterait aux dossiers de confiance.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    Approve,
    /// Autorise aussi cette commande exacte pour le reste de la session.
    ApproveAlways,
    Reject {
        #[serde(default)]
        reason: String,
    },
}

#[derive(Default)]
struct Inner {
    pending: HashMap<String, (String, ApprovalRequest, oneshot::Sender<Decision>)>,
    always: HashSet<(String, String)>,
}

#[derive(Default)]
pub struct Approvals(Mutex<Inner>);

impl Approvals {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn request(&self, session: &str, r: &ApprovalRequest) -> oneshot::Receiver<Decision> {
        let (tx, rx) = oneshot::channel();
        self.lock().pending.insert(r.id.clone(), (session.into(), r.clone(), tx));
        rx
    }

    /// Transmet la décision. Retourne faux si la demande n'existe plus.
    pub fn resolve(&self, id: &str, decision: Decision) -> bool {
        let mut inner = self.lock();
        let Some((session, request, tx)) = inner.pending.remove(id) else { return false };
        // Jamais de dispense pour une commande classée dangereuse.
        if matches!(decision, Decision::ApproveAlways) && request.risk != CommandRisk::Dangerous {
            match request.kind {
                ApprovalKind::Command => drop(inner.always.insert((session, request.detail))),
                // Pour un outil externe, la dispense vaut pour l'outil, quels que soient ses arguments.
                ApprovalKind::External => {
                    let key = request.detail.lines().next().unwrap_or("").to_string();
                    inner.always.insert((session, key));
                }
                _ => {}
            }
        }
        tx.send(decision).is_ok()
    }

    pub fn is_always(&self, session: &str, command: &str) -> bool {
        self.lock().always.contains(&(session.into(), command.into()))
    }

    pub fn pending(&self, session: &str) -> Vec<ApprovalRequest> {
        self.lock().pending.values().filter(|p| p.0 == session).map(|p| p.1.clone()).collect()
    }

    pub fn clear(&self, session: &str) {
        self.lock().pending.retain(|_, p| p.0 != session);
    }
}

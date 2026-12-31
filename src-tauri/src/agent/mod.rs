//! Agent autonome : boucle ([`executor`]), outils ([`operations`]), autorisations
//! ([`permissions`]) et révision des modifications ([`review`]).
//!
//! L'agent ne connaît pas Tauri : il publie ses événements via [`EventSink`], ce qui
//! permet de tester la boucle complète sans fenêtre.

pub mod executor;
pub mod operations;
pub mod permissions;
pub mod review;

use serde::Serialize;

pub use executor::{Agent, Snapshot};
pub use permissions::{ApprovalRequest, Decision};

use crate::sessions::{Change, Message, Operation};

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    /// Message enregistré dans l'historique.
    Message { message: Message },
    /// Fragments de la réponse en cours.
    Delta { content: String, reasoning: String },
    /// Ce que fait l'agent en ce moment.
    Activity { label: String },
    Operation { operation: Operation },
    OperationOutput { id: String, chunk: String },
    Approval { request: ApprovalRequest },
    ApprovalResolved { id: String },
    Change { change: Change },
    Usage { prompt_tokens: u64, completion_tokens: u64, context_size: u32 },
    /// Messages envoyés pendant que l'agent travaille, pas encore intégrés au fil du
    /// modèle (identifiants). Une liste vide signifie que tout est intégré.
    Pending { ids: Vec<i64> },
    /// Programmes lancés par l'agent, encore suivis.
    Processes { list: Vec<crate::automation::ProcessInfo> },
    Finished { status: String },
}

pub trait EventSink: Send + Sync {
    fn emit(&self, session_id: &str, event: AgentEvent);
}

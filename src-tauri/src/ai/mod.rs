//! Accès au modèle : client compatible OpenAI ([`client`]), flux SSE ([`streaming`]),
//! appels d'outils tolérants ([`tool_calling`]), fenêtre de contexte ([`context`]).

pub mod client;
pub mod context;
pub mod prompts;
pub mod streaming;
pub mod tool_calling;

//! Sessions : accès SQLite ([`database`]), cycle de vie ([`manager`]) et historique ([`history`]).

pub mod database;
pub mod history;
pub mod manager;

pub use database::Database;
pub use history::{Change, ChangeKind, ChangeStatus, Message, OpStatus, Operation, Role, ToolCall};
pub use manager::Session;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

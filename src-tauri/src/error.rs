//! Type d'erreur commun, sérialisé vers l'interface sous la forme `{ kind, message }`.

use serde::{Serialize, Serializer, ser::SerializeStruct};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{0}")]
    Msg(String),
    #[error("Accès refusé : {0}")]
    Denied(String),
    /// Le fichier a changé sur le disque depuis sa lecture.
    #[error("{0}")]
    Conflict(String),
    #[error("Opération annulée")]
    Cancelled,
    #[error("Erreur disque : {0}")]
    Io(#[from] std::io::Error),
    #[error("Erreur de base de données : {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("JSON invalide : {0}")]
    Json(#[from] serde_json::Error),
    #[error("Erreur réseau : {0}")]
    Http(#[from] reqwest::Error),
    #[error("Erreur d'interface : {0}")]
    Tauri(#[from] tauri::Error),
}

pub type Result<T, E = AppError> = std::result::Result<T, E>;

impl AppError {
    pub fn msg(m: impl Into<String>) -> Self {
        Self::Msg(m.into())
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::Denied(_) => "denied",
            Self::Conflict(_) => "conflict",
            Self::Cancelled => "cancelled",
            _ => "error",
        }
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let mut st = s.serialize_struct("AppError", 2)?;
        st.serialize_field("kind", self.kind())?;
        st.serialize_field("message", &self.to_string())?;
        st.end()
    }
}

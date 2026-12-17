//! Création, reprise, renommage et suppression des sessions.

use rusqlite::{Row, params};
use serde::Serialize;
use serde_json::Value;

use super::{Database, new_id, now_ms};
use crate::error::{AppError, Result};
use crate::security::Sandbox;
use crate::settings::AiSettings;

#[derive(Debug, Clone, Serialize)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub workspace: String,
    pub created_at: i64,
    pub last_activity: i64,
    /// `idle`, `running`, `interrupted`, `done` ou `error`.
    pub status: String,
    /// Surcharges des paramètres IA (objet partiel).
    pub settings: Value,
    /// État d'interface opaque : fichiers ouverts, onglet actif, brouillons…
    pub ui_state: Value,
}

fn from_row(r: &Row) -> rusqlite::Result<Session> {
    let json = |s: String| serde_json::from_str(&s).unwrap_or_else(|_| Value::Object(Default::default()));
    Ok(Session {
        id: r.get("id")?,
        name: r.get("name")?,
        workspace: r.get("workspace")?,
        created_at: r.get("created_at")?,
        last_activity: r.get("last_activity")?,
        status: r.get("status")?,
        settings: json(r.get("settings")?),
        ui_state: json(r.get("ui_state")?),
    })
}

impl Database {
    pub fn create_session(&self, name: &str, workspace: &std::path::Path) -> Result<Session> {
        let sandbox = Sandbox::new(workspace)?;
        let root = sandbox.root();
        let name = match name.trim() {
            "" => root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Session".into()),
            n => n.to_string(),
        };
        let (id, now) = (new_id(), now_ms());
        self.conn().execute(
            "INSERT INTO sessions(id, name, workspace, created_at, last_activity) VALUES (?1, ?2, ?3, ?4, ?4)",
            params![id, name, root.to_string_lossy(), now],
        )?;
        self.session(&id)
    }

    pub fn session(&self, id: &str) -> Result<Session> {
        self.conn().query_row("SELECT * FROM sessions WHERE id = ?1", [id], from_row).map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => AppError::msg("Session introuvable"),
            e => e.into(),
        })
    }

    /// Sessions, la plus récente d'abord. La recherche porte sur le nom, le dossier
    /// et le contenu des conversations.
    pub fn list_sessions(&self, query: &str) -> Result<Vec<Session>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT * FROM sessions s
             WHERE ?1 = '' OR instr(lower(name), ?1) OR instr(lower(workspace), ?1)
                OR EXISTS (SELECT 1 FROM messages m WHERE m.session_id = s.id
                           AND m.role IN ('user', 'assistant') AND instr(lower(m.content), ?1))
             ORDER BY last_activity DESC",
        )?;
        let rows = st.query_map([query.trim().to_lowercase()], from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn rename_session(&self, id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(AppError::msg("Le nom de la session ne peut pas être vide"));
        }
        self.update(id, "UPDATE sessions SET name = ?2 WHERE id = ?1", name)
    }

    pub fn delete_session(&self, id: &str) -> Result<()> {
        self.conn().execute("DELETE FROM sessions WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn set_session_status(&self, id: &str, status: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE sessions SET status = ?2, last_activity = ?3 WHERE id = ?1",
            params![id, status, now_ms()],
        )?;
        Ok(())
    }

    pub fn save_session_settings(&self, id: &str, settings: &Value) -> Result<()> {
        if !settings.is_object() {
            return Err(AppError::msg("Paramètres de session invalides"));
        }
        self.settings()?.ai.with_overrides(settings).map_err(AppError::Msg)?;
        self.update(id, "UPDATE sessions SET settings = ?2 WHERE id = ?1", &settings.to_string())
    }

    pub fn save_ui_state(&self, id: &str, state: &Value) -> Result<()> {
        self.update(id, "UPDATE sessions SET ui_state = ?2 WHERE id = ?1", &state.to_string())
    }

    /// Paramètres IA effectifs : globaux puis surcharges de la session.
    pub fn effective_ai_settings(&self, session: &Session) -> Result<AiSettings> {
        self.settings()?.ai.with_overrides(&session.settings).map_err(AppError::Msg)
    }

    fn update(&self, id: &str, sql: &str, value: &str) -> Result<()> {
        match self.conn().execute(sql, params![id, value])? {
            0 => Err(AppError::msg("Session introuvable")),
            _ => Ok(()),
        }
    }
}

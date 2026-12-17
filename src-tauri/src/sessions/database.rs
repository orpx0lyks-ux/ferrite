//! Ouverture et migrations de la base SQLite.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{AppError, Result};
use crate::settings::AppSettings;

pub struct Database {
    conn: Mutex<Connection>,
}

/// Une entrée par version de schéma ; ne jamais modifier une entrée déjà publiée.
const MIGRATIONS: &[&str] = &["
    CREATE TABLE sessions (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        workspace TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        last_activity INTEGER NOT NULL,
        status TEXT NOT NULL DEFAULT 'idle',
        settings TEXT NOT NULL DEFAULT '{}',
        ui_state TEXT NOT NULL DEFAULT '{}'
    );
    CREATE TABLE messages (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        role TEXT NOT NULL,
        content TEXT NOT NULL,
        reasoning TEXT NOT NULL DEFAULT '',
        tool_calls TEXT NOT NULL DEFAULT '[]',
        tool_call_id TEXT,
        created_at INTEGER NOT NULL
    );
    CREATE INDEX messages_session ON messages(session_id, id);
    CREATE TABLE operations (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        message_id INTEGER NOT NULL,
        call_id TEXT NOT NULL,
        tool TEXT NOT NULL,
        args TEXT NOT NULL,
        status TEXT NOT NULL,
        summary TEXT NOT NULL DEFAULT '',
        result TEXT NOT NULL DEFAULT '',
        started_at INTEGER NOT NULL,
        finished_at INTEGER
    );
    CREATE INDEX operations_session ON operations(session_id, started_at);
    CREATE TABLE changes (
        id TEXT PRIMARY KEY,
        seq INTEGER NOT NULL,
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        operation_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        path TEXT NOT NULL,
        new_path TEXT,
        before BLOB,
        after BLOB,
        status TEXT NOT NULL,
        created_at INTEGER NOT NULL
    );
    CREATE INDEX changes_session ON changes(session_id, seq);
    CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
"];

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let version: usize = conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? as usize;
        if version > MIGRATIONS.len() {
            return Err(AppError::msg("La base a été créée par une version plus récente de Ferrite"));
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        let db = Self { conn: Mutex::new(conn) };
        db.recover_interrupted()?;
        Ok(db)
    }

    pub(super) fn conn(&self) -> MutexGuard<'_, Connection> {
        // Une panique pendant une requête ne corrompt pas SQLite : on reprend le verrou.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Après un arrêt brutal, rien ne tourne plus : remet les états en cohérence.
    fn recover_interrupted(&self) -> Result<()> {
        self.conn().execute_batch(
            "UPDATE sessions SET status = 'interrupted' WHERE status = 'running';
             UPDATE operations SET status = 'cancelled', summary = summary || ' (interrompu)'
             WHERE status IN ('running', 'waiting');",
        )?;
        Ok(())
    }

    pub fn settings(&self) -> Result<AppSettings> {
        let raw: Option<String> =
            self.conn().query_row("SELECT value FROM settings WHERE key = 'app'", [], |r| r.get(0)).optional()?;
        Ok(match raw {
            Some(s) => serde_json::from_str(&s)?,
            None => AppSettings::default(),
        })
    }

    pub fn save_settings(&self, s: &AppSettings) -> Result<()> {
        s.validate().map_err(AppError::Msg)?;
        self.conn().execute(
            "INSERT INTO settings(key, value) VALUES ('app', ?1) ON CONFLICT(key) DO UPDATE SET value = ?1",
            params![serde_json::to_string(s)?],
        )?;
        Ok(())
    }
}

//! Messages, journal des opérations de l'agent et modifications réversibles.

use rusqlite::types::Type;
use rusqlite::{Row, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{Database, new_id, now_ms};
use crate::error::Result;

/// Déclare une énumération stockée en texte avec la même forme qu'en JSON.
macro_rules! text_enum {
    ($(#[$m:meta])* $name:ident { $($v:ident),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($v),+ }
        impl $name {
            fn text(self) -> String {
                serde_json::to_value(self).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
            }
        }
    };
}

text_enum!(
    /// `Notice` : information affichée à l'utilisateur, jamais envoyée au modèle.
    /// `Summary` : résumé de compactage. Marque une frontière : l'historique qui le
    /// précède n'est plus envoyé au modèle, seul ce résumé l'est à sa place.
    Role { User, Assistant, Tool, Notice, Summary }
);
text_enum!(OpStatus { Waiting, Running, Done, Error, Rejected, Cancelled });
text_enum!(ChangeKind { Create, Modify, Delete, Rename });
text_enum!(
    /// `Applied` : écrit sur disque, en attente de révision.
    ChangeStatus { Applied, Accepted, Reverted }
);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct Message {
    pub id: i64,
    pub role: Role,
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Operation {
    pub id: String,
    pub message_id: i64,
    pub call_id: String,
    pub tool: String,
    pub args: Value,
    pub status: OpStatus,
    pub summary: String,
    pub result: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

/// Modification de fichier. Les contenus restent côté Rust ; l'interface les
/// demande à la volée pour afficher un diff.
#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub id: String,
    pub operation_id: String,
    pub kind: ChangeKind,
    pub path: String,
    pub new_path: Option<String>,
    #[serde(skip)]
    pub before: Option<Vec<u8>>,
    #[serde(skip)]
    pub after: Option<Vec<u8>>,
    pub status: ChangeStatus,
    pub created_at: i64,
}

fn parse<T: DeserializeOwned>(r: &Row, col: &str) -> rusqlite::Result<T> {
    let s: String = r.get(col)?;
    serde_json::from_value(Value::String(s))
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, e.into()))
}

fn message(r: &Row) -> rusqlite::Result<Message> {
    Ok(Message {
        id: r.get("id")?,
        role: parse(r, "role")?,
        content: r.get("content")?,
        reasoning: r.get("reasoning")?,
        tool_calls: serde_json::from_str(&r.get::<_, String>("tool_calls")?).unwrap_or_default(),
        tool_call_id: r.get("tool_call_id")?,
        created_at: r.get("created_at")?,
    })
}

fn operation(r: &Row) -> rusqlite::Result<Operation> {
    Ok(Operation {
        id: r.get("id")?,
        message_id: r.get("message_id")?,
        call_id: r.get("call_id")?,
        tool: r.get("tool")?,
        args: serde_json::from_str(&r.get::<_, String>("args")?).unwrap_or(Value::Null),
        status: parse(r, "status")?,
        summary: r.get("summary")?,
        result: r.get("result")?,
        started_at: r.get("started_at")?,
        finished_at: r.get("finished_at")?,
    })
}

fn change(r: &Row) -> rusqlite::Result<Change> {
    Ok(Change {
        id: r.get("id")?,
        operation_id: r.get("operation_id")?,
        kind: parse(r, "kind")?,
        path: r.get("path")?,
        new_path: r.get("new_path")?,
        before: r.get("before")?,
        after: r.get("after")?,
        status: parse(r, "status")?,
        created_at: r.get("created_at")?,
    })
}

impl Database {
    pub fn add_message(
        &self,
        session: &str,
        role: Role,
        content: &str,
        reasoning: &str,
        tool_calls: &[ToolCall],
        tool_call_id: Option<&str>,
    ) -> Result<Message> {
        let now = now_ms();
        let conn = self.conn();
        conn.execute(
            "INSERT INTO messages(session_id, role, content, reasoning, tool_calls, tool_call_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![session, role.text(), content, reasoning, serde_json::to_string(tool_calls)?, tool_call_id, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute("UPDATE sessions SET last_activity = ?2 WHERE id = ?1", params![session, now])?;
        Ok(Message {
            id,
            role,
            content: content.into(),
            reasoning: reasoning.into(),
            tool_calls: tool_calls.to_vec(),
            tool_call_id: tool_call_id.map(Into::into),
            created_at: now,
        })
    }

    pub fn messages(&self, session: &str) -> Result<Vec<Message>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT * FROM messages WHERE session_id = ?1 ORDER BY id")?;
        Ok(st.query_map([session], message)?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn start_operation(&self, session: &str, message_id: i64, call: &ToolCall, summary: &str) -> Result<Operation> {
        let op = Operation {
            id: new_id(),
            message_id,
            call_id: call.id.clone(),
            tool: call.name.clone(),
            args: call.arguments.clone(),
            status: OpStatus::Running,
            summary: summary.into(),
            result: String::new(),
            started_at: now_ms(),
            finished_at: None,
        };
        self.conn().execute(
            "INSERT INTO operations(id, session_id, message_id, call_id, tool, args, status, summary, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                op.id,
                session,
                message_id,
                op.call_id,
                op.tool,
                op.args.to_string(),
                op.status.text(),
                op.summary,
                op.started_at
            ],
        )?;
        Ok(op)
    }

    pub fn update_operation(&self, op: &Operation) -> Result<()> {
        self.conn().execute(
            "UPDATE operations SET status = ?2, summary = ?3, result = ?4, finished_at = ?5 WHERE id = ?1",
            params![op.id, op.status.text(), op.summary, op.result, op.finished_at],
        )?;
        Ok(())
    }

    pub fn operations(&self, session: &str) -> Result<Vec<Operation>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT * FROM operations WHERE session_id = ?1 ORDER BY started_at, rowid")?;
        Ok(st.query_map([session], operation)?.collect::<rusqlite::Result<_>>()?)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_change(
        &self,
        session: &str,
        operation_id: &str,
        kind: ChangeKind,
        path: &str,
        new_path: Option<&str>,
        before: Option<Vec<u8>>,
        after: Option<Vec<u8>>,
    ) -> Result<Change> {
        let c = Change {
            id: new_id(),
            operation_id: operation_id.into(),
            kind,
            path: path.into(),
            new_path: new_path.map(Into::into),
            before,
            after,
            status: ChangeStatus::Applied,
            created_at: now_ms(),
        };
        self.conn().execute(
            "INSERT INTO changes(id, seq, session_id, operation_id, kind, path, new_path, before, after, status, created_at)
             VALUES (?1, (SELECT coalesce(max(seq), 0) + 1 FROM changes), ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                c.id,
                session,
                c.operation_id,
                kind.text(),
                c.path,
                c.new_path,
                c.before,
                c.after,
                c.status.text(),
                c.created_at
            ],
        )?;
        Ok(c)
    }

    /// Modifications de la session, dans l'ordre d'application.
    pub fn changes(&self, session: &str) -> Result<Vec<Change>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT * FROM changes WHERE session_id = ?1 ORDER BY seq")?;
        Ok(st.query_map([session], change)?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_change_status(&self, id: &str, status: ChangeStatus) -> Result<()> {
        self.conn().execute("UPDATE changes SET status = ?2 WHERE id = ?1", params![id, status.text()])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sessions_persist_and_stay_isolated() {
        let d = tempfile::tempdir().unwrap();
        let (wa, wb) = (d.path().join("a"), d.path().join("b"));
        std::fs::create_dir_all(&wa).unwrap();
        std::fs::create_dir_all(&wb).unwrap();
        let file = d.path().join("data/ferrite.db");
        let (a, b);
        {
            let db = Database::open(&file).unwrap();
            a = db.create_session("Projet A", &wa).unwrap();
            b = db.create_session("", &wb).unwrap();
            assert_eq!(b.name, "b");
            db.add_message(&a.id, Role::User, "Corrige le bug", "", &[], None).unwrap();
            let call = ToolCall { id: "c1".into(), name: "read_file".into(), arguments: json!({"path": "x"}) };
            let m = db.add_message(&a.id, Role::Assistant, "", "", std::slice::from_ref(&call), None).unwrap();
            db.start_operation(&a.id, m.id, &call, "Lecture").unwrap();
            db.add_change(&a.id, "op", ChangeKind::Create, "x", None, None, Some(b"hi".to_vec())).unwrap();
            db.save_ui_state(&a.id, &json!({"open": ["x"]})).unwrap();
            db.save_session_settings(&a.id, &json!({"temperature": 0.5})).unwrap();
            db.set_session_status(&a.id, "running").unwrap();
        }
        let db = Database::open(&file).unwrap();
        let ra = db.session(&a.id).unwrap();
        assert_eq!(ra.status, "interrupted");
        assert_eq!(ra.ui_state["open"][0], "x");
        assert_eq!(db.effective_ai_settings(&ra).unwrap().temperature, 0.5);
        assert_eq!(db.messages(&a.id).unwrap()[1].tool_calls[0].name, "read_file");
        assert_eq!(db.operations(&a.id).unwrap()[0].status, OpStatus::Cancelled);
        assert_eq!(db.changes(&a.id).unwrap()[0].after.as_deref(), Some(&b"hi"[..]));
        assert!(db.messages(&b.id).unwrap().is_empty());
        assert_eq!(db.list_sessions("corrige").unwrap().len(), 1);
        assert_eq!(db.list_sessions("").unwrap().len(), 2);
        db.rename_session(&b.id, "Nouveau").unwrap();
        assert!(db.rename_session(&b.id, "  ").is_err());
        db.delete_session(&a.id).unwrap();
        assert!(db.session(&a.id).is_err() && db.messages(&a.id).unwrap().is_empty());
        assert_eq!(db.list_sessions("").unwrap()[0].name, "Nouveau");
    }
}

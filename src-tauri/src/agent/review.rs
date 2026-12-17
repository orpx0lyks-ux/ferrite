//! Révision des modifications de l'agent : diff, acceptation, annulation.

use serde::Serialize;

use crate::error::{AppError, Result};
use crate::filesystem::{reader, writer};
use crate::security::Sandbox;
use crate::sessions::{Change, ChangeKind, ChangeStatus, Database};

#[derive(Debug, Serialize)]
pub struct ReviewDiff {
    pub before: String,
    pub after: String,
}

fn text(bytes: Option<&[u8]>) -> String {
    match bytes {
        Some(b) => reader::decode(b).map(|d| d.0).unwrap_or_else(|| "(fichier binaire)".into()),
        None => String::new(),
    }
}

/// État d'origine et état laissé par l'agent, pour les modifications en attente d'un fichier.
pub fn pending_diff(db: &Database, session: &str, path: &str) -> Result<ReviewDiff> {
    let changes = db.changes(session)?;
    let mut of_path = changes.iter().filter(|c| c.path == path && c.status == ChangeStatus::Applied);
    let first = of_path.next().ok_or_else(|| AppError::msg("Aucune modification en attente pour ce fichier"))?;
    let last = of_path.next_back().unwrap_or(first);
    Ok(ReviewDiff { before: text(first.before.as_deref()), after: text(last.after.as_deref()) })
}

/// Contenu du fichier avant la première modification de la session.
pub fn original(db: &Database, session: &str, path: &str) -> Result<Option<Option<Vec<u8>>>> {
    let changes = db.changes(session)?;
    Ok(changes
        .into_iter()
        .find(|c| c.path == path && c.kind != ChangeKind::Rename && c.status != ChangeStatus::Reverted)
        .map(|c| c.before))
}

pub fn accept(db: &Database, session: &str, ids: &[String]) -> Result<()> {
    for c in db.changes(session)?.iter().filter(|c| ids.contains(&c.id) && c.status == ChangeStatus::Applied) {
        db.set_change_status(&c.id, ChangeStatus::Accepted)?;
    }
    Ok(())
}

/// Annule les modifications, de la plus récente à la plus ancienne. S'arrête sans rien
/// écraser si un fichier a été modifié depuis par quelqu'un d'autre.
pub fn revert(db: &Database, sb: &Sandbox, session: &str, ids: &[String]) -> Result<()> {
    let changes = db.changes(session)?;
    for c in changes.iter().rev().filter(|c| ids.contains(&c.id) && c.status != ChangeStatus::Reverted) {
        revert_one(sb, c)?;
        db.set_change_status(&c.id, ChangeStatus::Reverted)?;
    }
    Ok(())
}

fn revert_one(sb: &Sandbox, c: &Change) -> Result<()> {
    let path = sb.resolve_writable(&c.path)?;
    if let (ChangeKind::Rename, Some(new)) = (c.kind, &c.new_path) {
        return writer::rename(&sb.resolve_writable(new)?, &path);
    }
    let current = match std::fs::read(&path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    if current != c.after {
        return Err(AppError::Conflict(format!(
            "« {} » a été modifié depuis l'intervention de l'agent : annulation refusée pour ne pas perdre ces changements",
            c.path
        )));
    }
    match &c.before {
        Some(b) => writer::write_bytes(&path, b),
        None if current.is_some() => writer::trash(&path),
        // Dossier vide supprimé par l'agent.
        None => writer::create(&path, true),
    }
}

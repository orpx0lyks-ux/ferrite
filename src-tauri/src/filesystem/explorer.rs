//! Arborescence du projet, chargée niveau par niveau.

use std::path::Path;

use serde::Serialize;

use crate::error::{AppError, Result};
use crate::security::Sandbox;

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

pub fn list_directory(sb: &Sandbox, dir: &str) -> Result<Vec<Entry>> {
    let abs = sb.resolve(dir)?;
    if !abs.is_dir() {
        return Err(AppError::msg(format!("« {dir} » n'est pas un dossier existant")));
    }
    let mut out = Vec::new();
    for e in std::fs::read_dir(&abs)?.flatten() {
        // Suit les jonctions pour savoir si c'est un dossier ; leur ouverture reste
        // contrôlée par le bac à sable.
        let Ok(meta) = std::fs::metadata(e.path()) else { continue };
        out.push(Entry {
            name: e.file_name().to_string_lossy().into_owned(),
            path: sb.rel(&e.path()),
            is_dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
        });
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(out)
}

/// Parcours du projet qui respecte .gitignore et ignore les dossiers de build.
pub fn walk(root: &Path) -> ignore::Walk {
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|e| {
            let is_dir = e.file_type().is_some_and(|t| t.is_dir());
            !(is_dir && is_noise(&e.file_name().to_string_lossy()))
        })
        .build()
}

pub fn is_noise(name: &str) -> bool {
    matches!(name, ".git" | "node_modules" | "target" | "__pycache__" | ".venv" | ".vs" | ".idea" | ".mypy_cache")
}

/// Liste compacte des fichiers, destinée au modèle.
pub fn tree(sb: &Sandbox, max_entries: usize) -> String {
    let mut files: Vec<String> = walk(sb.root())
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .take(max_entries * 4)
        .map(|e| sb.rel(e.path()))
        .collect();
    files.sort();
    let total = files.len();
    files.truncate(max_entries);
    let mut out = files.join("\n");
    if total > max_entries {
        out.push_str(&format!("\n… et au moins {} autres fichiers", total - max_entries));
    }
    out
}

//! Mise en forme du code par les outils installés (rustfmt, clang-format, ruff…).

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;

use crate::error::{AppError, Result};
use crate::terminal::process::{find_program, hidden_command};

/// Formateurs candidats par extension, dans l'ordre de préférence.
fn candidates(ext: &str, name: &str) -> Vec<(&'static str, Vec<String>)> {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match ext {
        "rs" => vec![("rustfmt", v(&["--emit", "stdout", "--quiet", "--edition", "2024"]))],
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hxx" | "cs" => {
            vec![("clang-format", vec![format!("--assume-filename={name}")])]
        }
        "py" => vec![("ruff", v(&["format", "-"])), ("black", v(&["-q", "-"]))],
        "toml" => vec![("taplo", v(&["format", "-"]))],
        "go" => vec![("gofmt", vec![])],
        _ => vec![],
    }
}

/// Formate `content` sans toucher au disque.
pub async fn format_code(path: &Path, cwd: &Path, content: &str) -> Result<String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let options = candidates(&ext, &name);
    if options.is_empty() {
        return Err(AppError::msg(format!("Aucun formateur pris en charge pour les fichiers .{ext}")));
    }
    let Some((program, args)) = options.iter().find_map(|(p, a)| find_program(p).map(|p| (p, a))) else {
        let names: Vec<_> = options.iter().map(|o| o.0).collect();
        return Err(AppError::msg(format!("Formateur introuvable : installer {}", names.join(" ou "))));
    };
    let mut child = hidden_command(&program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or_else(|| AppError::msg("Entrée du formateur indisponible"))?;
    let input = content.to_owned();
    // Écriture et lecture simultanées, pour éviter un blocage sur les gros fichiers.
    let feed = tokio::spawn(async move { stdin.write_all(input.as_bytes()).await });
    let out = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
        .await
        .map_err(|_| AppError::msg("Le formateur ne répond pas"))??;
    let _ = feed.await;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(AppError::msg(format!("Mise en forme impossible : {}", err.trim())));
    }
    String::from_utf8(out.stdout).map_err(|_| AppError::msg("Réponse du formateur illisible"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn formats_rust_and_reports_errors() {
        let cwd = std::env::temp_dir();
        let out = format_code(Path::new("a.rs"), &cwd, "fn  main( ){let x=1;}").await.unwrap();
        assert!(out.contains("fn main() {"), "{out}");
        assert!(format_code(Path::new("a.rs"), &cwd, "fn (").await.is_err());
        assert!(format_code(Path::new("a.zzz"), &cwd, "").await.is_err());
    }
}

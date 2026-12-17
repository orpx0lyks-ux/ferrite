//! Différences textuelles et application tolérante de correctifs produits par un modèle.

use similar::{ChangeTag, TextDiff};

use crate::error::{AppError, Result};

pub fn unified(old: &str, new: &str, path: &str) -> String {
    TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string()
}

/// Nombre de lignes (ajoutées, supprimées).
pub fn stats(old: &str, new: &str) -> (usize, usize) {
    TextDiff::from_lines(old, new).iter_all_changes().fold((0, 0), |(a, r), c| match c.tag() {
        ChangeTag::Insert => (a + 1, r),
        ChangeTag::Delete => (a, r + 1),
        ChangeTag::Equal => (a, r),
    })
}

/// Exécute `f` sur un texte en fins de ligne LF puis rétablit CRLF si le fichier
/// l'utilisait partout. Un fichier mixte est traité tel quel.
fn with_lf(content: &str, f: impl FnOnce(&str) -> Result<String>) -> Result<String> {
    let crlf = content.matches("\r\n").count();
    if crlf > 0 && crlf == content.matches('\n').count() {
        Ok(f(&content.replace("\r\n", "\n"))?.replace("\r\n", "\n").replace('\n', "\r\n"))
    } else {
        f(content)
    }
}

/// Aligne les fins de ligne d'un contenu entièrement réécrit sur celles de l'original.
pub fn match_eol(original: &str, new: &str) -> String {
    with_lf(original, |_| Ok(new.to_string())).unwrap_or_else(|_| new.to_string())
}

pub fn replace_text(content: &str, old: &str, new: &str, all: bool) -> Result<String> {
    let (old, new) = (old.replace("\r\n", "\n"), new.replace("\r\n", "\n"));
    if old.is_empty() {
        return Err(AppError::msg("old_text est vide : indiquer le passage exact à remplacer"));
    }
    if old == new {
        return Err(AppError::msg("old_text et new_text sont identiques : aucune modification"));
    }
    with_lf(content, |text| match text.matches(&old).count() {
        1 => Ok(text.replacen(&old, &new, 1)),
        n if n > 1 && all => Ok(text.replace(&old, &new)),
        n if n > 1 => Err(AppError::msg(format!(
            "old_text apparaît {n} fois : ajouter des lignes de contexte pour le rendre unique, ou replace_all=true"
        ))),
        _ => {
            // Les modèles se trompent souvent sur les espaces de fin de ligne.
            let lines: Vec<&str> = text.split('\n').collect();
            let want: Vec<&str> = old.trim_matches('\n').split('\n').collect();
            let at = find_lines(&lines, &want, 0)?;
            let replacement: Vec<&str> = new.trim_matches('\n').split('\n').collect();
            Ok([&lines[..at], &replacement[..], &lines[at + want.len()..]].concat().join("\n"))
        }
    })
}

/// Position unique d'un bloc de lignes, en ignorant les espaces de fin.
fn find_lines(lines: &[&str], want: &[&str], from: usize) -> Result<usize> {
    let same = |i: usize| want.iter().enumerate().all(|(j, w)| lines[i + j].trim_end() == w.trim_end());
    let last = (lines.len() + 1).saturating_sub(want.len());
    let mut found = (from..last).filter(|&i| same(i));
    match (found.next(), found.next()) {
        (Some(i), None) => Ok(i),
        (Some(_), Some(_)) => Err(AppError::msg("le passage apparaît plusieurs fois : ajouter du contexte")),
        _ => {
            let first = want.iter().map(|l| l.trim()).find(|l| l.len() > 3);
            let hint = first.and_then(|f| lines.iter().position(|l| l.trim() == f)).map(|i| {
                let to = (i + want.len() + 2).min(lines.len());
                format!("\nPassage le plus proche, ligne {} :\n{}", i + 1, lines[i..to].join("\n"))
            });
            Err(AppError::msg(format!(
                "passage introuvable dans le fichier : le relire avec read_file et recopier le texte exact{}",
                hint.unwrap_or_default()
            )))
        }
    }
}

/// Applique un diff unifié. Les numéros de ligne ne servent qu'à départager des
/// positions ambiguës : les modèles les calculent rarement correctement.
pub fn apply_unified(content: &str, patch: &str) -> Result<String> {
    let patch = patch.replace("\r\n", "\n");
    let mut hunks: Vec<(usize, Vec<&str>, Vec<&str>)> = Vec::new();
    for l in patch.trim_end_matches('\n').split('\n') {
        if l.starts_with("@@") {
            let start = l.split('-').nth(1).and_then(|s| s.split([',', ' ']).next()).and_then(|n| n.parse().ok());
            hunks.push((start.unwrap_or(1), vec![], vec![]));
            continue;
        }
        // Avant la première section : en-têtes « --- / +++ / diff ».
        let Some((_, old, new)) = hunks.last_mut() else { continue };
        match l.split_at_checked(1) {
            Some(("-", r)) => old.push(r),
            Some(("+", r)) => new.push(r),
            Some((" ", r)) => {
                old.push(r);
                new.push(r);
            }
            None => {
                old.push("");
                new.push("");
            }
            Some(("\\", _)) => {}
            _ => return Err(AppError::msg(format!("ligne de diff invalide : « {l} »"))),
        }
    }
    if hunks.is_empty() {
        return Err(AppError::msg("le patch ne contient aucune section « @@ »"));
    }
    with_lf(content, |text| {
        let mut lines: Vec<String> = text.split('\n').map(Into::into).collect();
        let mut shift = 0isize;
        for (n, (start, old, new)) in hunks.iter().enumerate() {
            let view: Vec<&str> = lines.iter().map(String::as_str).collect();
            let guess = (*start as isize - 1 + shift).max(0) as usize;
            let fits = guess + old.len() <= view.len()
                && old.iter().enumerate().all(|(j, w)| view[guess + j].trim_end() == w.trim_end());
            let at = if old.is_empty() {
                (*start as isize + shift).clamp(0, view.len() as isize) as usize
            } else if fits {
                guess
            } else {
                find_lines(&view, old, 0).map_err(|e| AppError::msg(format!("section {} : {e}", n + 1)))?
            };
            lines.splice(at..at + old.len(), new.iter().map(|s| s.to_string()));
            shift += new.len() as isize - old.len() as isize;
        }
        Ok(lines.join("\n"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_exact_unique_and_eol() {
        assert_eq!(replace_text("a\r\nb\r\nc\r\n", "b\nc", "x\ny", false).unwrap(), "a\r\nx\r\ny\r\n");
        assert!(replace_text("a a", "a", "b", false).is_err());
        assert_eq!(replace_text("a a", "a", "b", true).unwrap(), "b b");
        assert_eq!(replace_text("fn a() {  \n  x\n}\n", "fn a() {\n  x\n}", "ok", false).unwrap(), "ok\n");
        let e = replace_text("fn main() {\n    foo();\n}", "fn main() {\n    bar();\n}", "", false).unwrap_err();
        assert!(e.to_string().contains("foo();"), "{e}");
        assert!(replace_text("a", "a\nb\nc", "x", false).is_err());
    }

    #[test]
    fn unified_round_trip_and_wrong_numbers() {
        let old: String = (1..40).map(|i| format!("ligne {i}\n")).collect();
        let new = old.replace("ligne 5\n", "cinq\n").replace("ligne 30\n", "").replace("ligne 35\n", "35\n36bis\n");
        let patch = unified(&old, &new, "f");
        assert_eq!(apply_unified(&old, &patch).unwrap(), new);
        let wrong = patch.replace("@@ -2,", "@@ -11,");
        assert_ne!(wrong, patch);
        assert_eq!(apply_unified(&old, &wrong).unwrap(), new);
        assert_eq!(apply_unified(&old.replace('\n', "\r\n"), &patch).unwrap(), new.replace('\n', "\r\n"));
        assert!(apply_unified("autre", &patch).is_err());
        assert_eq!(stats("a\nb\n", "a\nc\nd\n"), (2, 1));
    }
}

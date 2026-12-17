//! Recherche de fichiers par nom et de texte dans le contenu.

use globset::{GlobBuilder, GlobMatcher};
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};

use super::explorer::walk;
use super::reader;
use crate::error::{AppError, Result};
use crate::security::Sandbox;

#[derive(Debug, Clone, Serialize)]
pub struct Match {
    pub path: String,
    pub line: usize,
    /// Colonne (1 = début) en unités UTF-16, comme l'attend Monaco.
    pub column: usize,
    pub length: usize,
    pub text: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SearchOptions {
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub glob: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct SearchResult {
    pub matches: Vec<Match>,
    pub truncated: bool,
}

fn glob(pattern: &str) -> Result<GlobMatcher> {
    let p = pattern.replace('\\', "/");
    let p = p.trim_start_matches("./");
    // « *.rs » doit trouver les fichiers à toute profondeur.
    let p = if p.contains('/') { p.to_string() } else { format!("**/{p}") };
    Ok(GlobBuilder::new(&p)
        .case_insensitive(true)
        .literal_separator(true)
        .build()
        .map_err(|e| AppError::msg(format!("Motif invalide : {e}")))?
        .compile_matcher())
}

pub fn search_files(sb: &Sandbox, pattern: &str, limit: usize) -> Result<Vec<String>> {
    let pattern = pattern.trim();
    let is_glob = pattern.contains(['*', '?', '[', '{']);
    let matcher = if is_glob { Some(glob(pattern)?) } else { None };
    let needle = pattern.to_lowercase().replace('\\', "/");
    let mut out: Vec<String> = walk(sb.root())
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(|e| sb.rel(e.path()))
        .filter(|p| match &matcher {
            Some(g) => g.is_match(p),
            None => p.to_lowercase().contains(&needle),
        })
        .take(limit)
        .collect();
    out.sort_by_key(|p| (p.matches('/').count(), p.to_lowercase()));
    Ok(out)
}

pub fn search_in_files(sb: &Sandbox, query: &str, opt: &SearchOptions, limit: usize) -> Result<SearchResult> {
    if query.is_empty() {
        return Ok(SearchResult::default());
    }
    let mut pat = if opt.regex { query.to_string() } else { regex::escape(query) };
    if opt.whole_word {
        pat = format!(r"\b(?:{pat})\b");
    }
    let re = RegexBuilder::new(&pat)
        .case_insensitive(!opt.case_sensitive)
        .size_limit(1 << 22)
        .build()
        .map_err(|e| AppError::msg(format!("Expression régulière invalide : {e}")))?;
    let filter = opt.glob.as_deref().map(str::trim).filter(|g| !g.is_empty()).map(glob).transpose()?;

    let mut res = SearchResult::default();
    for e in walk(sb.root()).flatten() {
        if !e.file_type().is_some_and(|t| t.is_file()) || e.metadata().is_ok_and(|m| m.len() > 2_000_000) {
            continue;
        }
        let path = sb.rel(e.path());
        if filter.as_ref().is_some_and(|g| !g.is_match(&path)) {
            continue;
        }
        let Ok(file) = reader::read_text(e.path()) else { continue };
        for (i, line) in file.content.lines().enumerate() {
            for m in re.find_iter(line).filter(|m| !m.is_empty()) {
                if res.matches.len() >= limit {
                    res.truncated = true;
                    return Ok(res);
                }
                res.matches.push(Match {
                    path: path.clone(),
                    line: i + 1,
                    column: line[..m.start()].encode_utf16().count() + 1,
                    length: m.as_str().encode_utf16().count(),
                    text: line.chars().take(400).collect(),
                });
            }
        }
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_respects_ignores_and_options() {
        let d = tempfile::tempdir().unwrap();
        let w = |p: &str, c: &str| {
            let p = d.path().join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, c).unwrap();
        };
        w(".gitignore", "ignored.txt\n");
        w("ignored.txt", "needle");
        w("target/x.rs", "needle");
        w("src/deep/a.rs", "let é = 1; Needle needles\n");
        w("b.md", "needle");
        w("bin.dat", "needle\0");
        let sb = Sandbox::new(d.path()).unwrap();
        let find = |o: SearchOptions| search_in_files(&sb, "needle", &o, 100).unwrap().matches;
        assert_eq!(find(Default::default()).len(), 3);
        let one = find(SearchOptions { case_sensitive: true, whole_word: true, ..Default::default() });
        assert_eq!((one.len(), one[0].path.as_str()), (1, "b.md"));
        let rs = find(SearchOptions { glob: Some("*.rs".into()), ..Default::default() });
        assert_eq!((rs.len(), rs[0].column), (2, 12));
        assert!(search_in_files(&sb, "(", &SearchOptions { regex: true, ..Default::default() }, 9).is_err());
        assert_eq!(search_files(&sb, "*.rs", 10).unwrap(), ["src/deep/a.rs"]);
        assert_eq!(search_files(&sb, "deep\\A", 10).unwrap(), ["src/deep/a.rs"]);
    }
}

//! Confinement des opérations fichiers au dossier du projet.
//!
//! Tout chemin venant de l'interface ou du modèle passe par [`Sandbox::resolve`] :
//! 1. contrôle lexical (pas de `..` sortant, de lecteur, d'UNC, de flux NTFS, de nom réservé) ;
//! 2. résolution réelle du plus proche ancêtre existant, pour qu'une jonction ou un
//!    lien symbolique ne puisse pas mener hors du projet.

use std::path::{Component, Path, PathBuf};

use crate::error::{AppError, Result};

#[derive(Debug, Clone)]
pub struct Sandbox {
    root: PathBuf,
}

/// Retire le préfixe `\\?\` produit par `canonicalize`, mal géré par beaucoup d'outils.
pub fn simplify(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}

fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.chars().count() == 4
            && stem.chars().last().is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c)))
}

/// Vérifie un nom de fichier ou de dossier isolé.
pub fn validate_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name.chars().any(|c| c.is_control() || "<>:\"|?*/\\".contains(c))
        || name.ends_with(['.', ' '])
        || is_reserved(name);
    if bad {
        return Err(AppError::Denied(format!("nom de fichier invalide « {name} »")));
    }
    Ok(())
}

impl Sandbox {
    pub fn new(root: &Path) -> Result<Self> {
        let root = std::fs::canonicalize(root)
            .map_err(|e| AppError::msg(format!("Dossier de travail inaccessible ({}) : {e}", root.display())))?;
        if !root.is_dir() {
            return Err(AppError::msg("Le dossier de travail n'est pas un dossier"));
        }
        Ok(Self { root: simplify(root) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Chemin relatif au projet, avec des `/`.
    pub fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().replace('\\', "/")
    }

    /// Résout un chemin relatif (ou absolu mais interne au projet) vers un chemin sûr.
    pub fn resolve(&self, input: &str) -> Result<PathBuf> {
        let cleaned = input.trim().replace('/', "\\");
        let path = Path::new(&cleaned);
        let relative: PathBuf = if path.has_root() || matches!(path.components().next(), Some(Component::Prefix(_))) {
            // Comparaison purement lexicale : ne jamais toucher un chemin externe,
            // un simple accès UNC suffirait à divulguer des identifiants réseau.
            let root = self.root.to_string_lossy().to_lowercase();
            let lower = cleaned.to_lowercase();
            let outside = || {
                AppError::Denied(format!(
                    "« {input} » est hors du dossier du projet ; utiliser un chemin relatif à sa racine"
                ))
            };
            // `get` : to_lowercase peut décaler les octets sur de l'Unicode exotique.
            let rest = lower.strip_prefix(&root).and_then(|_| cleaned.get(root.len()..)).ok_or_else(outside)?;
            if !(rest.is_empty() || rest.starts_with('\\') || root.ends_with('\\')) {
                return Err(outside());
            }
            PathBuf::from(rest.trim_start_matches('\\'))
        } else {
            path.to_path_buf()
        };

        let mut parts: Vec<String> = Vec::new();
        for c in relative.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    parts.pop().ok_or_else(|| {
                        AppError::Denied(format!("« {input} » remonte au-dessus du dossier du projet"))
                    })?;
                }
                Component::Normal(n) => {
                    let n = n.to_string_lossy().into_owned();
                    validate_name(&n)?;
                    parts.push(n);
                }
                _ => return Err(AppError::Denied(format!("chemin invalide « {input} »"))),
            }
        }
        let target = parts.iter().fold(self.root.clone(), |acc, p| acc.join(p));

        // Ancêtre existant le plus proche, liens résolus. `symlink_metadata` repère
        // aussi les liens cassés, que `exists` ignorerait.
        let mut ancestor = target.as_path();
        while ancestor.symlink_metadata().is_err() {
            ancestor = ancestor.parent().ok_or_else(|| AppError::Denied("chemin invalide".into()))?;
        }
        let real = simplify(std::fs::canonicalize(ancestor)?);
        if !real.starts_with(&self.root) {
            return Err(AppError::Denied(format!("« {input} » mène hors du projet via un lien")));
        }
        Ok(target)
    }

    /// Comme [`resolve`](Self::resolve), en interdisant la racine et l'intérieur de `.git`.
    pub fn resolve_writable(&self, input: &str) -> Result<PathBuf> {
        let p = self.resolve(input)?;
        let rel = p.strip_prefix(&self.root).unwrap_or(&p);
        if rel.as_os_str().is_empty() {
            return Err(AppError::Denied("la racine du projet ne peut pas être modifiée".into()));
        }
        if rel.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git")) {
            return Err(AppError::Denied("le contenu de .git est protégé".into()));
        }
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox() -> (tempfile::TempDir, Sandbox) {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("proj/src")).unwrap();
        std::fs::create_dir_all(d.path().join("proj-secret")).unwrap();
        std::fs::write(d.path().join("proj/src/a.rs"), "x").unwrap();
        std::fs::write(d.path().join("secret.txt"), "s").unwrap();
        let s = Sandbox::new(&d.path().join("proj")).unwrap();
        (d, s)
    }

    #[test]
    fn accepts_internal_paths() {
        let (_d, s) = sandbox();
        assert_eq!(s.rel(&s.resolve("src/a.rs").unwrap()), "src/a.rs");
        assert_eq!(s.rel(&s.resolve("./src/../src/new/b.rs").unwrap()), "src/new/b.rs");
        assert_eq!(s.resolve("").unwrap(), s.root());
        let abs = s.root().join("src\\a.rs").to_string_lossy().to_uppercase();
        assert!(s.resolve(&abs).is_ok());
    }

    #[test]
    fn rejects_escapes() {
        let (d, s) = sandbox();
        let sibling = d.path().join("proj-secret").to_string_lossy().into_owned();
        for p in [
            "../secret.txt", "src/../../secret.txt", "..\\..\\x", "C:\\Windows\\win.ini", "C:evil", "\\Windows",
            "\\\\srv\\share\\f", "//srv/share", "\\\\?\\C:\\Windows", "src/a.rs:stream", "NUL", "src/com1.txt",
            "src/a.rs.", "src/a.rs ./x", "a\0b", &sibling,
        ] {
            assert!(s.resolve(p).is_err(), "aurait dû refuser {p:?}");
        }
    }

    #[test]
    fn rejects_junction_escape() {
        let (d, s) = sandbox();
        let link = s.root().join("link");
        let ok = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(d.path().join("proj-secret"))
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "création de la jonction");
        assert!(s.resolve("link/x.txt").is_err());
        assert!(s.resolve("link").is_err());
    }

    #[test]
    fn protects_root_and_git() {
        let (_d, s) = sandbox();
        assert!(s.resolve_writable(".").is_err());
        assert!(s.resolve_writable(".git/config").is_err());
        assert!(s.resolve_writable(".GIT/hooks/pre-commit").is_err());
        assert!(s.resolve_writable(".gitignore").is_ok());
    }
}

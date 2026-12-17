//! Écritures : atomiques, avec détection de conflit et suppression vers la corbeille.

use std::path::Path;

use super::reader::{self, Encoding};
use crate::error::{AppError, Result};

/// Écrit via un fichier temporaire voisin puis renommage, pour ne jamais laisser
/// un fichier tronqué en cas d'interruption.
pub fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| AppError::msg("Chemin invalide"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{}.ferrite-tmp", uuid::Uuid::new_v4().simple()));
    let atomic = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path));
    if atomic.is_err() {
        let _ = std::fs::remove_file(&tmp);
        // Cible verrouillée en renommage (antivirus, compilateur…) : écriture directe.
        std::fs::write(path, bytes)?;
    }
    Ok(())
}

/// Sauvegarde depuis l'éditeur. `expected` est l'empreinte connue de l'éditeur ;
/// `None` force l'écrasement. Retourne la nouvelle empreinte.
pub fn save_text(path: &Path, text: &str, enc: Encoding, expected: Option<&str>) -> Result<String> {
    if let Some(expected) = expected {
        match std::fs::read(path) {
            Ok(current) if reader::hash(&current) != expected => {
                return Err(AppError::Conflict("Le fichier a été modifié sur le disque depuis son ouverture".into()));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(AppError::Conflict("Le fichier a été supprimé du disque".into()));
            }
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
    }
    let bytes = reader::encode(text, enc)?;
    write_bytes(path, &bytes)?;
    Ok(reader::hash(&bytes))
}

pub fn create(path: &Path, is_dir: bool) -> Result<()> {
    if path.symlink_metadata().is_ok() {
        return Err(AppError::msg("Un élément portant ce nom existe déjà"));
    }
    if is_dir {
        std::fs::create_dir_all(path)?;
    } else {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::File::create_new(path)?;
    }
    Ok(())
}

pub fn rename(from: &Path, to: &Path) -> Result<()> {
    if from.symlink_metadata().is_err() {
        return Err(AppError::msg("L'élément à renommer n'existe pas"));
    }
    // Changer uniquement la casse vise le même fichier sous Windows : autorisé.
    let same = from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();
    if !same && to.symlink_metadata().is_ok() {
        return Err(AppError::msg("Un élément portant ce nom existe déjà"));
    }
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::rename(from, to)?;
    Ok(())
}

/// Envoie un fichier ou un dossier à la corbeille Windows.
pub fn trash(path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW,
    };

    if path.symlink_metadata().is_err() {
        return Err(AppError::msg("L'élément à supprimer n'existe pas"));
    }
    // SHFileOperation attend une liste terminée par deux zéros.
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    // SAFETY : structure entièrement initialisée, `from` vit pendant tout l'appel.
    let (code, aborted) = unsafe {
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16;
        (SHFileOperationW(&mut op), op.fAnyOperationsAborted)
    };
    if code != 0 || aborted != 0 {
        return Err(AppError::msg(format!("Suppression impossible (code {code}) : l'élément est peut-être utilisé")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_detects_external_change() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.txt");
        write_bytes(&f, b"un").unwrap();
        let h = reader::read_text(&f).unwrap().hash;
        let h2 = save_text(&f, "deux", Encoding::Utf8, Some(&h)).unwrap();
        std::fs::write(&f, "externe").unwrap();
        assert!(matches!(save_text(&f, "trois", Encoding::Utf8, Some(&h2)), Err(AppError::Conflict(_))));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "externe");
        save_text(&f, "trois", Encoding::Utf8, None).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "trois");
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1, "aucun fichier temporaire restant");
    }

    #[test]
    fn create_rename_never_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("sub/b"));
        create(&a, false).unwrap();
        assert!(create(&a, false).is_err());
        rename(&a, &b).unwrap();
        create(&a, false).unwrap();
        assert!(rename(&a, &b).is_err());
        rename(&a, &d.path().join("A")).unwrap();
    }
}

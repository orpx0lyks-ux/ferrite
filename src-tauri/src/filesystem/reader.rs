//! Lecture de fichiers texte avec détection d'encodage.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

pub const MAX_TEXT_SIZE: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

#[derive(Debug, Clone, Serialize)]
pub struct TextFile {
    pub content: String,
    pub encoding: Encoding,
    /// Empreinte du contenu brut, utilisée pour détecter une modification externe.
    pub hash: String,
}

pub fn hash(bytes: &[u8]) -> String {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    format!("{:016x}", h.finish())
}

pub fn decode(bytes: &[u8]) -> Option<(String, Encoding)> {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return std::str::from_utf8(rest).ok().map(|s| (s.into(), Encoding::Utf8Bom));
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        let s = encoding_rs::UTF_16LE.decode_without_bom_handling_and_without_replacement(rest)?;
        return Some((s.into_owned(), Encoding::Utf16Le));
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        let s = encoding_rs::UTF_16BE.decode_without_bom_handling_and_without_replacement(rest)?;
        return Some((s.into_owned(), Encoding::Utf16Be));
    }
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some((s.into(), Encoding::Utf8)),
        // windows-1252 décode tout octet : le contenu reste réversible à l'identique.
        Err(_) => {
            let (s, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
            Some((s.into_owned(), Encoding::Windows1252))
        }
    }
}

pub fn encode(text: &str, enc: Encoding) -> Result<Vec<u8>> {
    Ok(match enc {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => [b"\xEF\xBB\xBF", text.as_bytes()].concat(),
        Encoding::Utf16Le => [0xFEFF].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect(),
        Encoding::Utf16Be => [0xFEFF].into_iter().chain(text.encode_utf16()).flat_map(u16::to_be_bytes).collect(),
        Encoding::Windows1252 => {
            let (bytes, _, lossy) = encoding_rs::WINDOWS_1252.encode(text);
            if lossy {
                return Err(AppError::msg("Le texte contient des caractères absents de l'encodage Windows-1252 du fichier"));
            }
            bytes.into_owned()
        }
    })
}

pub fn read_text(path: &Path) -> Result<TextFile> {
    let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => AppError::msg(format!("Fichier introuvable : {}", path.display())),
        _ => e.into(),
    })?;
    if meta.is_dir() {
        return Err(AppError::msg(format!("{} est un dossier", path.display())));
    }
    if meta.len() > MAX_TEXT_SIZE {
        return Err(AppError::msg("Fichier trop volumineux pour être ouvert (plus de 10 Mo)"));
    }
    let bytes = std::fs::read(path)?;
    let (content, encoding) = decode(&bytes).ok_or_else(|| AppError::msg("Fichier binaire : affichage impossible"))?;
    Ok(TextFile { content, encoding, hash: hash(&bytes) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_round_trip() {
        let utf16: Vec<u8> = [0xFEFFu16].into_iter().chain("é€\r\n".encode_utf16()).flat_map(u16::to_le_bytes).collect();
        for (bytes, enc) in [
            ("héllo €\r\n".as_bytes().to_vec(), Encoding::Utf8),
            ([b"\xEF\xBB\xBF", "é".as_bytes()].concat(), Encoding::Utf8Bom),
            (utf16, Encoding::Utf16Le),
            (b"caf\xe9 \x80".to_vec(), Encoding::Windows1252),
        ] {
            let (text, got) = decode(&bytes).unwrap();
            assert_eq!(got, enc);
            assert_eq!(encode(&text, enc).unwrap(), bytes);
        }
        assert!(decode(b"MZ\0\0").is_none());
        assert!(encode("日本", Encoding::Windows1252).is_err());
    }
}

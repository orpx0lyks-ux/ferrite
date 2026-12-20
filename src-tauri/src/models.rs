//! Catalogue des modèles locaux : où les trouver, comment les télécharger, comment les lancer.
//!
//! Chaque entrée fixe une révision Hugging Face et l'empreinte SHA-256 de chaque fichier :
//! un téléchargement interrompu reprend où il s'était arrêté, et un fichier altéré est refusé.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use crate::settings::AppSettings;

pub struct ModelFile {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub struct CatalogModel {
    /// Nom envoyé au serveur (`--alias`) et enregistré dans les paramètres.
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub repo: &'static str,
    pub revision: &'static str,
    /// Le premier fichier est celui passé à `--model` ; les autres l'accompagnent.
    pub files: &'static [ModelFile],
    /// Adaptateur chargé avec `--lora`, parmi `files`.
    pub lora: Option<&'static str>,
    /// Arguments propres au modèle pour llama-server.
    pub server_args: &'static [&'static str],
    pub temperature: f32,
    pub top_p: f32,
    pub context_size: u32,
}

impl CatalogModel {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

pub const CATALOG: &[CatalogModel] = &[
    CatalogModel {
        id: "Qwen3-Coder-30B-A3B-Instruct",
        label: "Qwen3 Coder 30B A3B",
        description: "Spécialisé en code, appels d'outils fiables. Q4_K_M, tient entièrement dans 24 Go.",
        repo: "unsloth/Qwen3-Coder-30B-A3B-Instruct-GGUF",
        revision: "b17cb02dd882d5b6ab62fc777ad2995f19668350",
        files: &[ModelFile {
            name: "Qwen3-Coder-30B-A3B-Instruct-Q4_K_M.gguf",
            size: 18_556_689_568,
            sha256: "fadc3e5f8d42bf7e894a785b05082e47daee4df26680389817e2093056f088ad",
        }],
        lora: None,
        server_args: &[],
        temperature: 0.3,
        top_p: 0.8,
        context_size: 32768,
    },
    CatalogModel {
        id: "Qwen4-35B-A3B-Uncensored",
        label: "Qwen4 35B A3B Uncensored",
        description: "Généraliste avec réflexion, sans refus. AD-IQ3_S + Repair LoRA (v6) : 19,6 Go en mémoire \
                      vidéo, table n-grammes de 11,5 Go en mémoire vive.",
        repo: "AtomicChat/Qwen4-35B-A3B-Uncensored-GGUF",
        revision: "49f35b4c7e2180028143ce868754e005f9912439",
        files: &[
            ModelFile {
                name: "Qwen4-35B-A3B-Uncensored-AD-IQ3_S-00001-of-00002.gguf",
                size: 19_568_091_424,
                sha256: "62aff77b4b3e26b23c6e1e50c3e9eb6f185585a4b9d5f2361789377de966d0dc",
            },
            ModelFile {
                name: "Qwen4-35B-A3B-Uncensored-AD-IQ3_S-00002-of-00002.gguf",
                size: 11_520_258_240,
                sha256: "49b857ad091ade192fedea77effbb613853803ec78cfef2a021d0502106ad089",
            },
            ModelFile {
                name: "Qwen4-35B-A3B-Uncensored-Repair-LoRA.gguf",
                size: 4_006_208,
                sha256: "3b7dcd443e382f838a2e39a8a20d499bee2adf2f1095d1e99e263975618fb1ae",
            },
        ],
        lora: Some("Qwen4-35B-A3B-Uncensored-Repair-LoRA.gguf"),
        // La table n-grammes (11,5 Go) n'est qu'une table de correspondance : elle reste en
        // mémoire vive, ce qui laisse la mémoire vidéo de la 3090 aux poids et au contexte.
        // Le prétokeniseur « qwen4 » est celui de Qwen3.5 (llama.cpp les confond depuis peu) :
        // le nommer ainsi permet aux versions de llama.cpp qui ne connaissent que « qwen35 ».
        server_args: &[
            "--override-tensor",
            "per_layer_token_embd=CPU",
            "--override-kv",
            "tokenizer.ggml.pre=str:qwen35",
        ],
        temperature: 0.6,
        top_p: 0.95,
        context_size: 65536,
    },
];

pub fn find(id: &str) -> Option<&'static CatalogModel> {
    CATALOG.iter().find(|m| m.id.eq_ignore_ascii_case(id))
}

/// Dossier où télécharger : celui des paramètres, sinon celui du modèle actuel, sinon ~/models.
pub fn download_dir(s: &AppSettings) -> PathBuf {
    let configured = s.models_dir.trim();
    if !configured.is_empty() {
        return PathBuf::from(configured);
    }
    if let Some(parent) = Path::new(s.model_file.trim()).parent().filter(|p| !p.as_os_str().is_empty()) {
        return parent.to_path_buf();
    }
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("models")
}

/// Dossiers parcourus pour trouver un modèle déjà présent.
pub fn search_dirs(s: &AppSettings) -> Vec<PathBuf> {
    let mut v = vec![download_dir(s)];
    if let Some(exe) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        v.push(exe.join("models"));
    }
    if let Some(h) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        v.push(h.join(r".lmstudio\models"));
        v.push(h.join(r".cache\huggingface\hub"));
        v.push(h.join("models"));
    }
    if let Some(l) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        v.push(l.join("llama.cpp"));
    }
    let mut seen = std::collections::HashSet::new();
    v.into_iter().filter(|d| d.is_dir() && seen.insert(d.to_string_lossy().to_lowercase())).collect()
}

/// Cherche un fichier par son nom dans les dossiers donnés (sous-dossiers compris).
pub fn locate(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    let want = name.to_lowercase();
    let mut stack: Vec<PathBuf> = dirs.iter().rev().cloned().collect();
    let mut seen = 0;
    while let Some(d) = stack.pop() {
        seen += 1;
        if seen > 2000 {
            break;
        }
        let mut subdirs = vec![];
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                subdirs.push(p);
            } else if e.file_name().to_string_lossy().to_lowercase() == want {
                return Some(p);
            }
        }
        stack.extend(subdirs.into_iter().rev());
    }
    None
}

/// Fichier principal d'un modèle du catalogue, si tous ses fichiers sont présents et complets.
pub fn installed(m: &CatalogModel, dirs: &[PathBuf]) -> Option<PathBuf> {
    let main = locate(dirs, m.files[0].name)?;
    let dir = main.parent()?;
    let complete = m.files.iter().all(|f| std::fs::metadata(dir.join(f.name)).is_ok_and(|md| md.len() == f.size));
    complete.then_some(main)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Download,
    Verify,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub phase: Phase,
    pub file: String,
    pub done: u64,
    pub total: u64,
    /// Octets par seconde, moyenne glissante.
    pub speed: u64,
    pub message: String,
}

#[derive(Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
    pub description: String,
    pub repo: String,
    pub size: u64,
    pub path: Option<String>,
    pub temperature: f32,
    pub top_p: f32,
    pub context_size: u32,
    pub download: Option<Progress>,
}

type Job = (Arc<Mutex<Progress>>, CancellationToken);

#[derive(Default)]
pub struct Downloads {
    jobs: Mutex<HashMap<String, Job>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Downloads {
    pub fn catalog(&self, s: &AppSettings) -> Vec<ModelInfo> {
        let dirs = search_dirs(s);
        let jobs = lock(&self.jobs);
        CATALOG
            .iter()
            .map(|m| ModelInfo {
                id: m.id.into(),
                label: m.label.into(),
                description: m.description.into(),
                repo: m.repo.into(),
                size: m.size(),
                path: installed(m, &dirs).map(|p| p.to_string_lossy().to_string()),
                temperature: m.temperature,
                top_p: m.top_p,
                context_size: m.context_size,
                download: jobs.get(m.id).map(|(p, _)| lock(p).clone()),
            })
            .collect()
    }

    /// Lance le téléchargement en arrière-plan ; l'avancement se lit avec `catalog`.
    pub fn start(self: &Arc<Self>, id: &str, dir: PathBuf) -> Result<(), String> {
        let m = find(id).ok_or_else(|| format!("Modèle inconnu : {id}"))?;
        let mut jobs = lock(&self.jobs);
        if jobs.get(m.id).is_some_and(|(p, _)| matches!(lock(p).phase, Phase::Download | Phase::Verify)) {
            return Err("Téléchargement déjà en cours".into());
        }
        let progress = Arc::new(Mutex::new(Progress {
            phase: Phase::Download,
            file: String::new(),
            done: 0,
            total: m.size(),
            speed: 0,
            message: String::new(),
        }));
        let cancel = CancellationToken::new();
        jobs.insert(m.id.into(), (progress.clone(), cancel.clone()));
        tokio::spawn(async move {
            let result = download(m, &dir, &progress, &cancel).await;
            let mut p = lock(&progress);
            match result {
                Ok(()) => {
                    p.phase = Phase::Done;
                    p.done = p.total;
                    p.message = dir.to_string_lossy().to_string();
                }
                Err(_) if cancel.is_cancelled() => {
                    p.phase = Phase::Cancelled;
                    p.message = "Téléchargement interrompu ; il reprendra où il s'est arrêté.".into();
                }
                Err(e) => {
                    p.phase = Phase::Failed;
                    p.message = e;
                }
            }
        });
        Ok(())
    }

    pub fn cancel(&self, id: &str) {
        if let Some((_, c)) = lock(&self.jobs).get(id) {
            c.cancel();
        }
    }
}

fn url(m: &CatalogModel, f: &ModelFile) -> String {
    format!("https://huggingface.co/{}/resolve/{}/{}", m.repo, m.revision, f.name)
}

/// Télécharge les fichiers manquants dans `dir`, en reprenant les fichiers `.part`.
pub async fn download(m: &CatalogModel, dir: &Path, progress: &Mutex<Progress>, cancel: &CancellationToken) -> Result<(), String> {
    download_from(m, dir, progress, cancel, |f| url(m, f)).await
}

async fn download_from(
    m: &CatalogModel,
    dir: &Path,
    progress: &Mutex<Progress>,
    cancel: &CancellationToken,
    url: impl Fn(&ModelFile) -> String,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Dossier {} impossible à créer : {e}", dir.display()))?;
    let need: u64 = m
        .files
        .iter()
        .filter(|f| !std::fs::metadata(dir.join(f.name)).is_ok_and(|md| md.len() == f.size))
        .map(|f| f.size - part_len(dir, f))
        .sum();
    if let Some(free) = free_space(dir).filter(|free| *free < need + 1_000_000_000) {
        return Err(format!(
            "Espace insuffisant sur le disque de {} : {:.1} Go nécessaires, {:.1} Go libres",
            dir.display(),
            need as f64 / 1e9,
            free as f64 / 1e9
        ));
    }
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .user_agent(concat!("Ferrite/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let mut before = 0;
    for f in m.files {
        let target = dir.join(f.name);
        if std::fs::metadata(&target).is_ok_and(|md| md.len() == f.size) {
            before += f.size;
            lock(progress).done = before;
            continue;
        }
        let part = dir.join(format!("{}.part", f.name));
        let mut attempts = 0;
        loop {
            match fetch(&http, &url(f), &part, f.size, before, progress, cancel).await {
                Ok(()) => break,
                Err(e) if cancel.is_cancelled() => return Err(e),
                // Coupure réseau : on reprend à l'octet près, quelques fois.
                Err(e) if attempts < 5 && !e.starts_with("HTTP") => {
                    attempts += 1;
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(3 * attempts)) => {}
                        _ = cancel.cancelled() => return Err("annulé".into()),
                    }
                }
                Err(e) => return Err(format!("{} : {e}", f.name)),
            }
        }
        {
            let mut p = lock(progress);
            p.phase = Phase::Verify;
            p.file = f.name.into();
        }
        let path = part.clone();
        let hash = tokio::task::spawn_blocking(move || sha256(&path)).await.map_err(|e| e.to_string())??;
        if !hash.eq_ignore_ascii_case(f.sha256) {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{} : empreinte SHA-256 incorrecte, fichier supprimé. Relancer le téléchargement.", f.name));
        }
        std::fs::rename(&part, &target).map_err(|e| format!("{} : {e}", f.name))?;
        before += f.size;
        let mut p = lock(progress);
        p.phase = Phase::Download;
        p.done = before;
    }
    Ok(())
}

fn part_len(dir: &Path, f: &ModelFile) -> u64 {
    std::fs::metadata(dir.join(format!("{}.part", f.name))).map(|m| m.len()).unwrap_or(0).min(f.size)
}

async fn fetch(
    http: &reqwest::Client,
    url: &str,
    part: &Path,
    size: u64,
    before: u64,
    progress: &Mutex<Progress>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let mut have = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if have > size {
        have = 0;
    }
    if have < size {
        let mut req = http.get(url);
        if have > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let resp = tokio::select! {
            r = req.send() => r.map_err(|e| e.to_string())?,
            _ = cancel.cancelled() => return Err("annulé".into()),
        };
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("HTTP {status}"));
        }
        // 200 au lieu de 206 : le serveur renvoie tout, on repart de zéro.
        if status != reqwest::StatusCode::PARTIAL_CONTENT {
            have = 0;
        }
        let file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(have > 0)
            .truncate(have == 0)
            .open(part)
            .await
            .map_err(|e| e.to_string())?;
        let mut out = tokio::io::BufWriter::with_capacity(4 << 20, file);
        let mut stream = resp.bytes_stream();
        let (mut mark, mut mark_bytes, mut speed) = (Instant::now(), have, 0u64);
        {
            let mut p = lock(progress);
            p.file = part.file_name().map(|n| n.to_string_lossy().trim_end_matches(".part").to_string()).unwrap_or_default();
            p.done = before + have;
        }
        loop {
            let chunk = tokio::select! {
                c = stream.next() => c,
                _ = cancel.cancelled() => {
                    let _ = out.flush().await;
                    return Err("annulé".into());
                }
            };
            let Some(chunk) = chunk else { break };
            let chunk = match chunk {
                Ok(c) => c,
                Err(e) => {
                    let _ = out.flush().await;
                    return Err(e.to_string());
                }
            };
            out.write_all(&chunk).await.map_err(|e| e.to_string())?;
            have += chunk.len() as u64;
            let elapsed = mark.elapsed();
            if elapsed >= Duration::from_millis(500) {
                let now = (have - mark_bytes) as f64 / elapsed.as_secs_f64();
                speed = if speed == 0 { now as u64 } else { (speed as f64 * 0.7 + now * 0.3) as u64 };
                (mark, mark_bytes) = (Instant::now(), have);
                let mut p = lock(progress);
                p.done = before + have;
                p.speed = speed;
            }
        }
        out.flush().await.map_err(|e| e.to_string())?;
    }
    if have != size {
        return Err(format!("connexion interrompue ({have} octets sur {size})"));
    }
    Ok(())
}

fn sha256(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 8 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY : chaîne terminée par un zéro ; pointeurs nuls acceptés pour les valeurs inutiles.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    const DATA: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

    /// Serveur de fichiers minimal : honore `Range`, coupe la première réponse à mi-chemin.
    async fn serve() -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            let mut first = true;
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let start: usize = req
                    .split("range: bytes=")
                    .nth(1)
                    .and_then(|r| r.split('-').next())
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                let body = &DATA[start..];
                let status = if start > 0 { "206 Partial Content" } else { "200 OK" };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(head.as_bytes()).await;
                let send = if first { &body[..10] } else { body };
                first = false;
                let _ = s.write_all(send).await;
            }
        });
        url
    }

    fn hex(data: &[u8]) -> String {
        Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[tokio::test]
    async fn resumes_after_a_cut_and_checks_the_hash() {
        let base = serve().await;
        let dir = tempfile::tempdir().unwrap();
        let sum: &'static str = Box::leak(hex(DATA).into_boxed_str());
        let files: &'static [ModelFile] = Box::leak(Box::new([ModelFile { name: "m.gguf", size: DATA.len() as u64, sha256: sum }]));
        let m = CatalogModel { files, ..clone_shape(&CATALOG[0]) };
        let p = Mutex::new(Progress { phase: Phase::Download, file: String::new(), done: 0, total: 0, speed: 0, message: String::new() });
        download_from(&m, dir.path(), &p, &CancellationToken::new(), |f| format!("{base}/{}", f.name)).await.unwrap();
        assert_eq!(std::fs::read(dir.path().join("m.gguf")).unwrap(), DATA);
        assert!(!dir.path().join("m.gguf.part").exists());
        assert_eq!(installed(&m, &[dir.path().to_path_buf()]), Some(dir.path().join("m.gguf")));
    }

    #[tokio::test]
    async fn a_wrong_hash_is_refused() {
        let base = serve().await;
        let dir = tempfile::tempdir().unwrap();
        let files: &'static [ModelFile] = Box::leak(Box::new([ModelFile { name: "m.gguf", size: DATA.len() as u64, sha256: "00" }]));
        let m = CatalogModel { files, ..clone_shape(&CATALOG[0]) };
        let p = Mutex::new(Progress { phase: Phase::Download, file: String::new(), done: 0, total: 0, speed: 0, message: String::new() });
        let e = download_from(&m, dir.path(), &p, &CancellationToken::new(), |f| format!("{base}/{}", f.name)).await.unwrap_err();
        assert!(e.contains("SHA-256"), "{e}");
        assert!(!dir.path().join("m.gguf").exists() && !dir.path().join("m.gguf.part").exists());
    }

    /// Termine (ou fait) le vrai téléchargement d'un modèle du catalogue :
    /// `FERRITE_TEST_MODEL=<id> FERRITE_TEST_MODELS_DIR=<dossier> cargo test real_download -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn real_download() {
        let m = find(&std::env::var("FERRITE_TEST_MODEL").unwrap()).unwrap();
        let dir = PathBuf::from(std::env::var("FERRITE_TEST_MODELS_DIR").unwrap());
        let p = Mutex::new(Progress { phase: Phase::Download, file: String::new(), done: 0, total: m.size(), speed: 0, message: String::new() });
        let t = Instant::now();
        download(m, &dir, &p, &CancellationToken::new()).await.unwrap();
        eprintln!("terminé en {:?}", t.elapsed());
        assert!(installed(m, &[dir]).is_some());
    }

    fn clone_shape(m: &CatalogModel) -> CatalogModel {
        CatalogModel { files: &[], lora: None, server_args: &[], ..*m }
    }

    #[test]
    fn catalog_is_consistent() {
        for m in CATALOG {
            assert!(!m.files.is_empty());
            assert!(m.files.iter().all(|f| f.sha256.len() == 64 && f.size > 0));
            assert!(m.lora.is_none_or(|l| m.files.iter().any(|f| f.name == l)));
            assert!(find(&m.id.to_lowercase()).is_some());
        }
    }
}

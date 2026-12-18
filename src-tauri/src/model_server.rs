//! Démarrage du serveur du modèle (llama-server) avec Ferrite.
//!
//! Seulement si l'adresse du modèle est locale et que rien n'y répond déjà : un serveur
//! lancé à la main, ou par Ollama / LM Studio, est laissé tel quel. Le serveur démarré ici
//! est rattaché au job de Ferrite et s'arrête avec lui, ce qui libère la mémoire vidéo.

use std::fs::File;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;

use crate::automation::job;
use crate::settings::AppSettings;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ServerState {
    /// Démarrage automatique désactivé, ou adresse distante.
    Off,
    /// Un serveur répondait déjà : Ferrite ne s'en occupe pas.
    External,
    Starting { model: String },
    Ready { model: String },
    Failed { message: String },
}

pub struct ModelServer {
    state: Mutex<ServerState>,
    child: Mutex<Option<Child>>,
    log: PathBuf,
}

impl ModelServer {
    pub fn new(data_dir: &Path) -> Self {
        Self { state: Mutex::new(ServerState::Off), child: Mutex::new(None), log: data_dir.join("llama-server.log") }
    }

    pub fn state(&self) -> ServerState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn log_path(&self) -> &Path {
        &self.log
    }

    fn set(&self, s: ServerState) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
    }

    fn running(&self) -> bool {
        let mut c = self.child.lock().unwrap_or_else(|e| e.into_inner());
        matches!(c.as_mut().map(|c| c.try_wait()), Some(Ok(None)))
    }

    /// Démarre le serveur si nécessaire et attend qu'il réponde. `force` ignore le réglage
    /// de démarrage automatique (bouton « Démarrer »).
    pub async fn ensure(&self, settings: &AppSettings, force: bool) -> ServerState {
        if !settings.model_autostart && !force {
            self.set(ServerState::Off);
            return self.state();
        }
        let Some(port) = local_port(&settings.ai.base_url) else {
            self.set(ServerState::Off);
            return self.state();
        };
        if self.running() {
            return self.state();
        }
        if listening(port) {
            self.set(ServerState::External);
            return self.state();
        }
        match self.spawn(settings, port) {
            Ok(model) => {
                self.set(ServerState::Starting { model: model.clone() });
                let url = format!("http://127.0.0.1:{port}/health");
                let client = reqwest::Client::new();
                // Chargement de 18 Go en mémoire vidéo : jusqu'à quelques minutes sur un disque lent.
                for _ in 0..600 {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    if !self.running() {
                        let tail = log_tail(&self.log, 6);
                        self.set(ServerState::Failed { message: format!("llama-server s'est arrêté.\n{tail}") });
                        return self.state();
                    }
                    let r = client.get(&url).timeout(Duration::from_secs(2)).send().await;
                    if r.is_ok_and(|r| r.status().is_success()) {
                        self.set(ServerState::Ready { model });
                        return self.state();
                    }
                }
                self.set(ServerState::Failed { message: "llama-server ne répond pas après 5 minutes".into() });
            }
            Err(message) => self.set(ServerState::Failed { message }),
        }
        self.state()
    }

    fn spawn(&self, s: &AppSettings, port: u16) -> Result<String, String> {
        let server = find_server(&s.model_server).ok_or_else(|| {
            "llama-server introuvable. Installer llama.cpp ou Ollama, ou indiquer llama-server.exe dans les paramètres."
                .to_string()
        })?;
        let model = find_model(&s.model_file, &s.ai.model).ok_or_else(|| {
            format!("Modèle introuvable (fichier .gguf de {}). Indiquer son emplacement dans les paramètres.", s.ai.model)
        })?;
        let log = File::create(&self.log).map_err(|e| format!("Journal impossible à créer : {e}"))?;
        let err = log.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&server);
        cmd.args(["--model"])
            .arg(&model)
            .args(["--alias", &s.ai.model, "--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--ctx-size", &s.ai.context_size.to_string(), "--n-gpu-layers", "999", "--flash-attn", "on"])
            .args(["--cache-type-k", "q8_0", "--cache-type-v", "q8_0", "--parallel", "1", "--jinja"])
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(err)
            .creation_flags(CREATE_NO_WINDOW);
        // Le llama-server d'Ollama range son module CUDA à part : sans lui, tout irait au processeur.
        if let Some(cuda) = cuda_dir(&server) {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let mut paths = vec![cuda.clone()];
            paths.extend(std::env::split_paths(&path));
            cmd.env("GGML_BACKEND_PATH", cuda.join("ggml-cuda.dll"));
            if let Ok(p) = std::env::join_paths(paths) {
                cmd.env("PATH", p);
            }
        }
        let child = cmd.spawn().map_err(|e| format!("Impossible de lancer {} : {e}", server.display()))?;
        job::attach(child.id());
        *self.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
        Ok(model.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())
    }

    pub fn stop(&self) {
        if let Some(mut c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.set(ServerState::Off);
    }
}

/// Port d'une adresse locale (127.0.0.1, localhost, ::1), sinon rien.
pub fn local_port(base_url: &str) -> Option<u16> {
    let u = reqwest::Url::parse(base_url).ok()?;
    let host = u.host_str()?;
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1").then(|| u.port_or_known_default()).flatten()
}

fn listening(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(300)).is_ok()
}

fn find_server(configured: &str) -> Option<PathBuf> {
    let configured = configured.trim();
    if !configured.is_empty() {
        return Some(PathBuf::from(configured)).filter(|p| p.is_file());
    }
    crate::terminal::process::find_program("llama-server").or_else(|| {
        let ollama = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Programs\Ollama\lib\ollama\llama-server.exe");
        ollama.is_file().then_some(ollama)
    })
}

fn cuda_dir(server: &Path) -> Option<PathBuf> {
    let dir = server.parent()?;
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("cuda_v")) && p.join("ggml-cuda.dll").is_file()
        })
        .collect();
    found.sort();
    found.pop()
}

/// Dossiers où chercher un modèle quand aucun fichier n'est indiqué.
fn model_dirs() -> Vec<PathBuf> {
    let mut v = vec![];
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
    v.into_iter().filter(|d| d.is_dir()).collect()
}

fn find_model(configured: &str, name: &str) -> Option<PathBuf> {
    let configured = configured.trim();
    if !configured.is_empty() {
        return Some(PathBuf::from(configured)).filter(|p| p.is_file());
    }
    let want = name.to_lowercase();
    let mut stack = model_dirs();
    let mut fallback = None;
    let mut seen = 0;
    while let Some(d) = stack.pop() {
        seen += 1;
        if seen > 2000 {
            break;
        }
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let file = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !file.ends_with(".gguf") || file.contains("mmproj") {
                continue;
            }
            if file.contains(&want) {
                return Some(p);
            }
            if fallback.is_none() && file.contains("qwen3-coder") {
                fallback = Some(p);
            }
        }
    }
    fallback
}

fn log_tail(path: &Path, n: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_addresses() {
        assert_eq!(local_port("http://127.0.0.1:8080/v1"), Some(8080));
        assert_eq!(local_port("http://localhost:11434/v1"), Some(11434));
        assert_eq!(local_port("http://192.168.1.5:8080/v1"), None);
        assert_eq!(local_port("https://api.example.com/v1"), None);
    }

    #[tokio::test]
    async fn missing_files_are_reported_and_busy_ports_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let m = ModelServer::new(dir.path());
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut s = AppSettings::default();
        s.ai.base_url = format!("http://127.0.0.1:{}/v1", l.local_addr().unwrap().port());
        assert_eq!(m.ensure(&s, false).await, ServerState::External);
        drop(l);
        s.model_server = dir.path().join("absent.exe").to_string_lossy().to_string();
        assert!(matches!(m.ensure(&s, false).await, ServerState::Failed { message } if message.contains("llama-server")));
        s.model_autostart = false;
        assert_eq!(m.ensure(&s, false).await, ServerState::Off);
    }
}

//! Démarrage du serveur du modèle (llama-server) avec Ferrite.
//!
//! Seulement si l'adresse du modèle est locale et que rien n'y répond déjà : un serveur
//! lancé à la main, ou par Ollama / LM Studio, est laissé tel quel. Le serveur démarré ici
//! est rattaché au job de Ferrite et s'arrête avec lui, ce qui libère la mémoire vidéo.
//!
//! Un seul modèle tient en mémoire vidéo : quand une conversation en demande un autre, le
//! serveur est relancé avec celui-ci, sauf si une autre conversation en cours utilise l'actuel.

use std::fs::File;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;

use crate::automation::job;
use crate::models;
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
    /// Nom (alias) du modèle chargé par le serveur lancé ici.
    loaded: Mutex<Option<String>>,
    /// Conversations en cours et modèle qu'elles utilisent.
    users: Mutex<HashMap<String, String>>,
    /// Un seul démarrage ou changement de modèle à la fois.
    switching: tokio::sync::Mutex<()>,
    log: PathBuf,
}

impl ModelServer {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            state: Mutex::new(ServerState::Off),
            child: Mutex::new(None),
            loaded: Mutex::new(None),
            users: Mutex::new(HashMap::new()),
            switching: tokio::sync::Mutex::new(()),
            log: data_dir.join("llama-server.log"),
        }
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
        let _one = self.switching.lock().await;
        self.ensure_locked(settings, force).await
    }

    /// Le serveur lancé ici doit-il changer de modèle pour ces réglages ?
    pub fn needs_switch(&self, settings: &AppSettings) -> bool {
        local_port(&settings.ai.base_url).is_some()
            && self.running()
            && !lock(&self.loaded).as_deref().is_some_and(|m| m.eq_ignore_ascii_case(&settings.ai.model))
    }

    /// Prépare le modèle d'une conversation avant son tour : relance le serveur avec le bon
    /// modèle si besoin, ou le démarre s'il ne tourne pas (démarrage automatique activé).
    /// Un serveur externe est laissé tel quel : il reçoit le nom du modèle dans chaque requête.
    pub async fn use_model(&self, session: &str, settings: &AppSettings) -> Result<(), String> {
        let Some(port) = local_port(&settings.ai.base_url) else { return Ok(()) };
        let _one = self.switching.lock().await;
        let want = settings.ai.model.clone();
        if self.needs_switch(settings) {
            let busy: Vec<String> = lock(&self.users)
                .iter()
                .filter(|(s, m)| s.as_str() != session && !m.eq_ignore_ascii_case(&want))
                .map(|(_, m)| m.clone())
                .collect();
            if let Some(other) = busy.first() {
                return Err(format!(
                    "Une autre conversation utilise {other} en ce moment : un seul modèle tient en mémoire vidéo. \
                     Attendre la fin de son travail, ou l'arrêter, puis relancer."
                ));
            }
            self.stop();
        } else if self.running() || listening(port) {
            lock(&self.users).insert(session.into(), want);
            return Ok(());
        } else if !settings.model_autostart {
            return Ok(());
        }
        match self.ensure_locked(settings, true).await {
            ServerState::Ready { .. } | ServerState::External => {
                lock(&self.users).insert(session.into(), want);
                Ok(())
            }
            ServerState::Failed { message } => Err(format!("Le modèle {} n'a pas pu démarrer : {message}", settings.ai.model)),
            _ => Ok(()),
        }
    }

    /// La conversation a fini son tour : son modèle peut être remplacé.
    pub fn release(&self, session: &str) {
        lock(&self.users).remove(session);
    }

    async fn ensure_locked(&self, settings: &AppSettings, force: bool) -> ServerState {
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
                *lock(&self.loaded) = Some(settings.ai.model.clone());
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
        let model = find_model(s).ok_or_else(|| match models::find(&s.ai.model) {
            Some(_) => format!("Modèle {} absent : le télécharger dans Paramètres › Modèles.", s.ai.model),
            None => format!("Modèle introuvable (fichier .gguf de {}). Indiquer son emplacement dans les paramètres.", s.ai.model),
        })?;
        let entry = models::find(&s.ai.model).filter(|m| model.file_name().is_some_and(|n| n.to_string_lossy() == m.files[0].name));
        let log = File::create(&self.log).map_err(|e| format!("Journal impossible à créer : {e}"))?;
        let err = log.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&server);
        cmd.args(["--model"])
            .arg(&model)
            .args(["--alias", &s.ai.model, "--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--ctx-size", &s.ai.context_size.to_string(), "--n-gpu-layers", "999", "--flash-attn", "on"])
            .args(["--cache-type-k", "q8_0", "--cache-type-v", "q8_0", "--parallel", "1", "--jinja"])
            .args(entry.map(|m| m.server_args).unwrap_or_default())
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
        if let Some(lora) = entry.and_then(|m| m.lora) {
            let path = model.with_file_name(lora);
            if path.is_file() {
                cmd.arg("--lora").arg(path);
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
        *lock(&self.loaded) = None;
        self.set(ServerState::Off);
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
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
    // Une version officielle de llama.cpp passe avant celle d'Ollama, souvent plus ancienne.
    let home = |rel: &str| Some(PathBuf::from(std::env::var_os("USERPROFILE")?).join(rel)).filter(|p| p.is_file());
    let local = |rel: &str| Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(rel)).filter(|p| p.is_file());
    crate::terminal::process::find_program("llama-server")
        .or_else(|| home(r"llama.cpp\llama-server.exe"))
        .or_else(|| local(r"Programs\Ollama\lib\ollama\llama-server.exe"))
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

/// Fichier du modèle demandé : celui du catalogue s'il est présent, sinon le fichier indiqué
/// dans les paramètres, sinon un .gguf dont le nom contient celui du modèle.
fn find_model(s: &AppSettings) -> Option<PathBuf> {
    let dirs = models::search_dirs(s);
    if let Some(p) = models::find(&s.ai.model).and_then(|m| models::installed(m, &dirs)) {
        return Some(p);
    }
    let configured = s.model_file.trim();
    let name = s.ai.model.to_lowercase();
    if !configured.is_empty() {
        let p = PathBuf::from(configured);
        let file = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        // Le fichier indiqué sert au modèle par défaut, ou à un modèle hors catalogue.
        if p.is_file() && (file.contains(&name) || models::find(&s.ai.model).is_none()) {
            return Some(p);
        }
    }
    search_gguf(&dirs, &name)
}

fn search_gguf(dirs: &[PathBuf], want: &str) -> Option<PathBuf> {
    let mut stack: Vec<PathBuf> = dirs.to_vec();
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
            if file.ends_with(".gguf") && !file.contains("mmproj") && !file.contains("lora") && file.contains(want) {
                return Some(p);
            }
        }
    }
    None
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

    /// Change de modèle sur la vraie carte graphique : `FERRITE_TEST_MODEL_FILE=<Qwen3-Coder .gguf>
    /// cargo test --lib switches_models_on_the_gpu -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn switches_models_on_the_gpu() {
        let dir = tempfile::tempdir().unwrap();
        let m = ModelServer::new(dir.path());
        let mut s = AppSettings { model_file: std::env::var("FERRITE_TEST_MODEL_FILE").unwrap(), ..Default::default() };
        s.ai.base_url = "http://127.0.0.1:8091/v1".into();
        let ask = |s: AppSettings| async move {
            let c = crate::ai::client::ChatClient::new(&s.ai.base_url).unwrap();
            let msgs = vec![serde_json::json!({"role": "user", "content": "Quel est ton nom de modèle ? Puis lis le fichier README.md avec l'outil."})];
            let tools = serde_json::json!([{"type": "function", "function": {"name": "read_file", "description": "Lit un fichier",
                "parameters": {"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}}}]);
            let mut ai = s.ai.clone();
            ai.streaming = true;
            let t = std::time::Instant::now();
            let done = c.chat(&ai, msgs, Some(tools.clone()), &tokio_util::sync::CancellationToken::new(), |_| {}).await.map_err(|e| format!("{e:?}")).unwrap();
            eprintln!("[{}] {:?} | réflexion {} car. | texte {:?} | outils {:?}", ai.model, t.elapsed(), done.reasoning.len(), done.content.chars().take(200).collect::<String>(), done.tool_calls.iter().map(|c| format!("{} {}", c.name, c.arguments)).collect::<Vec<_>>());
        };
        for model in ["Qwen4-35B-A3B-Uncensored", "Qwen3-Coder-30B-A3B-Instruct", "Qwen4-35B-A3B-Uncensored"] {
            let mut s = s.clone();
            let entry = crate::models::find(model).unwrap();
            s.ai.model = model.into();
            s.ai.context_size = entry.context_size;
            (s.ai.temperature, s.ai.top_p) = (entry.temperature, entry.top_p);
            let t = std::time::Instant::now();
            m.use_model("essai", &s).await.unwrap_or_else(|e| panic!("{e}\n{}", log_tail(&m.log, 30)));
            eprintln!("{model} prêt en {:?}", t.elapsed());
            let out = std::process::Command::new("nvidia-smi").args(["--query-gpu=memory.used", "--format=csv,noheader"]).output().unwrap();
            eprintln!("mémoire vidéo : {}", String::from_utf8_lossy(&out.stdout).trim());
            ask(s.clone()).await;
            m.release("essai");
        }
        std::fs::copy(&m.log, std::env::temp_dir().join("ferrite-switch-test.log")).unwrap();
        m.stop();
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

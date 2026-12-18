//! Client minimal du protocole Chrome DevTools, sur WebSocket. Suffit pour Edge, WebView2
//! (applications Tauri) et Electron.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

use crate::error::{AppError, Result};

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<std::result::Result<Value, String>>>>>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Cdp {
    tx: mpsc::UnboundedSender<String>,
    pending: Pending,
    next: AtomicU64,
    alive: Arc<AtomicBool>,
    /// Erreurs de la page (console, exceptions, échecs réseau) depuis la dernière lecture.
    problems: Arc<Mutex<Vec<String>>>,
}

/// Page inspectable d'un navigateur ou d'une application, d'après `http://127.0.0.1:<port>/json`.
#[derive(Debug, Clone)]
pub struct Target {
    pub id: String,
    pub url: String,
    pub title: String,
    pub ws: String,
}

pub async fn targets(port: u16) -> Result<Vec<Target>> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(3)).no_proxy().build()?;
    let list: Value = client
        .get(format!("http://127.0.0.1:{port}/json/list"))
        .send()
        .await
        .map_err(|e| AppError::msg(format!("Inspection indisponible sur le port {port} : {e}")))?
        .json()
        .await?;
    Ok(list
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["type"] == "page")
        .filter(|t| !t["url"].as_str().unwrap_or("").starts_with("devtools://"))
        .map(|t| Target {
            id: t["id"].as_str().unwrap_or("").into(),
            url: t["url"].as_str().unwrap_or("").into(),
            title: t["title"].as_str().unwrap_or("").into(),
            ws: t["webSocketDebuggerUrl"].as_str().unwrap_or("").into(),
        })
        .filter(|t| !t.ws.is_empty())
        .collect())
}

impl Cdp {
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub async fn connect(ws_url: &str) -> Result<Self> {
        let (ws, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .map_err(|e| AppError::msg(format!("Connexion à la page impossible : {e}")))?;
        let (mut sink, mut stream) = ws.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let pending: Pending = Arc::default();
        let alive = Arc::new(AtomicBool::new(true));
        let problems: Arc<Mutex<Vec<String>>> = Arc::default();

        tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                if sink.send(Message::text(m)).await.is_err() {
                    break;
                }
            }
        });
        let (p, a, pr) = (pending.clone(), alive.clone(), problems.clone());
        tokio::spawn(async move {
            while let Some(Ok(msg)) = stream.next().await {
                let Message::Text(text) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                if let Some(id) = v["id"].as_u64() {
                    if let Some(tx) = lock(&p).remove(&id) {
                        let r = match v.get("error") {
                            Some(e) => Err(e["message"].as_str().unwrap_or("erreur").to_string()),
                            None => Ok(v["result"].clone()),
                        };
                        let _ = tx.send(r);
                    }
                    continue;
                }
                if let Some(problem) = problem_of(&v) {
                    let mut list = lock(&pr);
                    if list.len() < 50 {
                        list.push(problem);
                    }
                }
            }
            a.store(false, Ordering::SeqCst);
            for (_, tx) in lock(&p).drain() {
                let _ = tx.send(Err("la page a été fermée".into()));
            }
        });
        let cdp = Self { tx, pending, next: AtomicU64::new(1), alive, problems };
        for domain in ["Runtime.enable", "Log.enable", "Page.enable", "Network.enable"] {
            cdp.call(domain, json!({})).await?;
        }
        Ok(cdp)
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id, tx);
        if self.tx.send(json!({"id": id, "method": method, "params": params}).to_string()).is_err() {
            lock(&self.pending).remove(&id);
            return Err(AppError::msg("La page a été fermée"));
        }
        match tokio::time::timeout(Duration::from_secs(30), rx).await {
            Ok(Ok(r)) => r.map_err(|e| AppError::msg(format!("{method} : {e}"))),
            Ok(Err(_)) => Err(AppError::msg("La page a été fermée")),
            Err(_) => {
                lock(&self.pending).remove(&id);
                Err(AppError::msg(format!("{method} : la page ne répond pas")))
            }
        }
    }

    /// Évalue une expression JavaScript et rend sa valeur (les promesses sont attendues).
    pub async fn eval(&self, expression: &str) -> Result<Value> {
        let r = self
            .call(
                "Runtime.evaluate",
                json!({"expression": expression, "returnByValue": true, "awaitPromise": true}),
            )
            .await?;
        if let Some(e) = r.get("exceptionDetails") {
            let msg = e["exception"]["description"].as_str().or(e["text"].as_str()).unwrap_or("erreur JavaScript");
            return Err(AppError::msg(msg.lines().next().unwrap_or(msg).to_string()));
        }
        Ok(r["result"]["value"].clone())
    }

    pub fn take_problems(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.problems))
    }
}

fn problem_of(v: &Value) -> Option<String> {
    let p = &v["params"];
    let text = match v["method"].as_str()? {
        "Runtime.exceptionThrown" => {
            let d = &p["exceptionDetails"];
            format!(
                "Exception : {}",
                d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("?").lines().next()?
            )
        }
        "Runtime.consoleAPICalled" if p["type"] == "error" || p["type"] == "assert" => {
            let args: Vec<String> = p["args"]
                .as_array()?
                .iter()
                .map(|a| a["value"].as_str().map(String::from).unwrap_or_else(|| a["description"].as_str().unwrap_or("").into()))
                .collect();
            format!("console.error : {}", args.join(" "))
        }
        // Doublon des réponses HTTP en erreur, déjà relevées ci-dessous.
        "Log.entryAdded" if p["entry"]["text"].as_str().is_some_and(|t| t.starts_with("Failed to load resource")) => return None,
        "Log.entryAdded" if p["entry"]["level"] == "error" => {
            format!("{} {}", p["entry"]["text"].as_str()?, p["entry"]["url"].as_str().unwrap_or(""))
        }
        "Network.responseReceived"
            if p["response"]["status"].as_u64().unwrap_or(0) >= 400
                && !p["response"]["url"].as_str().unwrap_or("").ends_with("/favicon.ico") =>
        {
            format!("HTTP {} : {}", p["response"]["status"], p["response"]["url"].as_str().unwrap_or("?"))
        }
        "Network.loadingFailed" if p["canceled"] != true => {
            format!("Échec réseau : {}", p["errorText"].as_str().unwrap_or("?"))
        }
        _ => return None,
    };
    Some(text.chars().take(400).collect())
}

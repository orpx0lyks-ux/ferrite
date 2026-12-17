//! Client HTTP pour tout serveur compatible OpenAI (llama.cpp, Ollama, vLLM, LM Studio…).

use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::streaming::{Completion, Delta, SseDecoder};
use crate::error::{AppError, Result};
use crate::settings::AiSettings;

pub struct ChatClient {
    http: reqwest::Client,
    base: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    /// Le serveur ne sait pas traiter le champ `tools` (llama.cpp sans `--jinja`, par exemple).
    #[error("{0}")]
    ToolsUnsupported(String),
    #[error(transparent)]
    Other(#[from] AppError),
}

impl ChatClient {
    pub fn new(base_url: &str) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            // L'évaluation d'un long prompt peut prendre plusieurs minutes sans rien émettre.
            .read_timeout(Duration::from_secs(900))
            .no_proxy()
            .build()?;
        Ok(Self { http, base: base_url.trim().trim_end_matches('/').to_string() })
    }

    fn explain(&self, e: reqwest::Error) -> AppError {
        if e.is_connect() {
            AppError::msg(format!("Serveur IA injoignable à {} : vérifier que llama-server est démarré", self.base))
        } else if e.is_timeout() {
            AppError::msg("Le serveur IA ne répond plus")
        } else {
            e.into()
        }
    }

    pub async fn models(&self) -> Result<Vec<String>> {
        let r = self
            .http
            .get(format!("{}/models", self.base))
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .map_err(|e| self.explain(e))?;
        if !r.status().is_success() {
            return Err(AppError::msg(format!("Le serveur IA a répondu {}", r.status())));
        }
        let v: Value = r.json().await?;
        Ok(v["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(Into::into)).collect())
    }

    /// Envoie la conversation. En cas d'annulation, retourne ce qui a déjà été reçu.
    pub async fn chat(
        &self,
        s: &AiSettings,
        messages: Vec<Value>,
        tools: Option<Value>,
        cancel: &CancellationToken,
        mut on_delta: impl FnMut(Delta),
    ) -> Result<Completion, ChatError> {
        let has_tools = tools.is_some();
        let mut body = json!({
            "model": s.model,
            "messages": messages,
            "temperature": s.temperature,
            "top_p": s.top_p,
            "max_tokens": s.max_tokens,
            "stream": s.streaming,
        });
        if s.streaming {
            body["stream_options"] = json!({"include_usage": true});
        }
        if let Some(t) = tools {
            body["tools"] = t;
        }
        let mut done = Completion::default();
        let request = self.http.post(format!("{}/chat/completions", self.base)).json(&body).send();
        let response = tokio::select! {
            r = request => r.map_err(|e| self.explain(e))?,
            _ = cancel.cancelled() => return Ok(done),
        };
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            let detail = error_text(&text);
            let lower = detail.to_lowercase();
            if has_tools && ["tool", "jinja", "function call"].iter().any(|k| lower.contains(k)) {
                return Err(ChatError::ToolsUnsupported(detail));
            }
            return Err(AppError::msg(format!("Le serveur IA a répondu {status} : {detail}")).into());
        }
        if !s.streaming {
            let v: Value = tokio::select! {
                v = response.json() => v.map_err(AppError::from)?,
                _ = cancel.cancelled() => return Ok(done),
            };
            check_error(&v)?;
            done.absorb(&v).into_iter().for_each(&mut on_delta);
            return Ok(done);
        }

        let (mut stream, mut sse) = (response.bytes_stream(), SseDecoder::default());
        loop {
            let chunk = tokio::select! {
                c = stream.next() => c,
                // Abandonner le flux ferme la connexion : llama.cpp arrête aussitôt de générer.
                _ = cancel.cancelled() => return Ok(done),
            };
            let Some(chunk) = chunk else { break };
            for data in sse.push(&chunk.map_err(|e| self.explain(e))?) {
                if data == "[DONE]" {
                    return Ok(done);
                }
                // Une ligne illisible isolée ne doit pas faire perdre toute la réponse.
                let Ok(v) = serde_json::from_str::<Value>(&data) else { continue };
                check_error(&v)?;
                done.absorb(&v).into_iter().for_each(&mut on_delta);
            }
        }
        if done.finish_reason.is_none() {
            return Err(AppError::msg("La connexion au serveur IA a été interrompue pendant la réponse").into());
        }
        Ok(done)
    }
}

fn check_error(v: &Value) -> Result<()> {
    match v.get("error").filter(|e| !e.is_null()) {
        Some(_) => Err(AppError::msg(format!("Erreur du serveur IA : {}", error_text(&v.to_string())))),
        None => Ok(()),
    }
}

fn error_text(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let m = v["error"]["message"].as_str().or_else(|| v["error"].as_str()).unwrap_or(body);
    m.chars().take(600).collect()
}

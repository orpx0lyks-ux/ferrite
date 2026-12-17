//! Décodage du flux SSE et assemblage des fragments de réponse.

use serde_json::Value;

/// Découpe un flux d'octets en charges utiles `data:`, quel que soit le découpage réseau.
#[derive(Default)]
pub struct SseDecoder {
    buf: Vec<u8>,
}

impl SseDecoder {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line);
            if let Some(data) = line.trim_end().strip_prefix("data:") {
                out.push(data.trim_start().to_string());
            }
        }
        out
    }
}

/// Appel d'outil tel que reçu, arguments non encore validés.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Default)]
pub struct Completion {
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<RawToolCall>,
    pub finish_reason: Option<String>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    Content(String),
    Reasoning(String),
    /// Le modèle rédige un appel d'outil (nom, octets d'arguments reçus).
    Tool(String, usize),
}

impl Completion {
    /// Intègre un objet `chat.completion.chunk` ou une réponse complète.
    pub fn absorb(&mut self, v: &Value) -> Vec<Delta> {
        let mut out = Vec::new();
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.prompt_tokens = u["prompt_tokens"].as_u64().or(self.prompt_tokens);
            self.completion_tokens = u["completion_tokens"].as_u64().or(self.completion_tokens);
        }
        let choice = &v["choices"][0];
        if let Some(r) = choice["finish_reason"].as_str() {
            self.finish_reason = Some(r.into());
        }
        let d = if choice["delta"].is_object() { &choice["delta"] } else { &choice["message"] };
        let reasoning = d["reasoning_content"].as_str().or_else(|| d["reasoning"].as_str());
        if let Some(t) = reasoning.filter(|t| !t.is_empty()) {
            self.reasoning.push_str(t);
            out.push(Delta::Reasoning(t.into()));
        }
        if let Some(t) = d["content"].as_str().filter(|t| !t.is_empty()) {
            self.content.push_str(t);
            out.push(Delta::Content(t.into()));
        }
        for (pos, c) in d["tool_calls"].as_array().into_iter().flatten().enumerate() {
            let i = c["index"].as_u64().map_or(pos, |i| i as usize).min(63);
            if self.tool_calls.len() <= i {
                self.tool_calls.resize_with(i + 1, Default::default);
            }
            let t = &mut self.tool_calls[i];
            if let Some(id) = c["id"].as_str().filter(|s| !s.is_empty()) {
                t.id = id.into();
            }
            if let Some(n) = c["function"]["name"].as_str() {
                // Certains serveurs répètent le nom complet à chaque fragment.
                if t.name != n {
                    t.name.push_str(n);
                }
            }
            match &c["function"]["arguments"] {
                Value::String(s) => t.arguments.push_str(s),
                Value::Null => {}
                // Quelques serveurs renvoient directement un objet.
                other => t.arguments = other.to_string(),
            }
            out.push(Delta::Tool(t.name.clone(), t.arguments.len()));
        }
        out
    }
}

/// Masque à l'affichage les balises d'appel d'outil écrites en texte par le modèle.
#[derive(Default)]
pub struct VisibleText {
    full: String,
    shown: usize,
    closed: bool,
}

const MARKERS: [&str; 2] = ["<tool_call>", "<function="];

impl VisibleText {
    pub fn push(&mut self, t: &str) -> String {
        self.full.push_str(t);
        if self.closed {
            return String::new();
        }
        let rest = &self.full[self.shown..];
        let end = if let Some(i) = MARKERS.iter().filter_map(|m| rest.find(m)).min() {
            self.closed = true;
            i
        } else {
            // Retient une éventuelle balise commencée en fin de tampon.
            rest.rfind('<').filter(|&i| MARKERS.iter().any(|m| m.starts_with(&rest[i..]))).unwrap_or(rest.len())
        };
        let out = rest[..end].to_string();
        self.shown += end;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sse_survives_any_split() {
        let raw = "data: {\"é\":1}\r\n\r\n: ping\ndata: [DONE]\n\n".as_bytes();
        for cut in 1..raw.len() {
            let mut d = SseDecoder::default();
            let mut got = d.push(&raw[..cut]);
            got.extend(d.push(&raw[cut..]));
            assert_eq!(got, ["{\"é\":1}", "[DONE]"]);
        }
    }

    #[test]
    fn assembles_tool_calls() {
        let mut c = Completion::default();
        for tc in [
            json!([{"index":0,"id":"a","function":{"name":"read_file","arguments":""}}]),
            json!([{"index":0,"function":{"arguments":"{\"path\":"}}]),
            json!([{"index":1,"id":"b","function":{"name":"git_status","arguments":{}}}]),
            json!([{"index":0,"function":{"arguments":"\"x\"}"}}]),
        ] {
            c.absorb(&json!({"choices":[{"delta":{"tool_calls":tc}}]}));
        }
        c.absorb(&json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":9}}));
        assert_eq!(c.tool_calls[0].arguments, "{\"path\":\"x\"}");
        assert_eq!((c.tool_calls[1].name.as_str(), c.tool_calls[1].arguments.as_str()), ("git_status", "{}"));
        assert_eq!((c.finish_reason.as_deref(), c.prompt_tokens), (Some("tool_calls"), Some(9)));
    }

    #[test]
    fn hides_textual_tool_calls() {
        let mut v = VisibleText::default();
        let out: String = ["a < b ", "<to", "ol_", "call>{..}", "fin"].iter().map(|t| v.push(t)).collect();
        assert_eq!(out, "a < b ");
        let mut v = VisibleText::default();
        assert_eq!(["x <t", "able>"].iter().map(|t| v.push(t)).collect::<String>(), "x <table>");
    }
}

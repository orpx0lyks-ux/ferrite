//! Serveurs d'outils externes au format MCP (Model Context Protocol), par exemple REA.
//!
//! Chaque serveur est un programme local qui dialogue en JSON-RPC sur son entrée et sa
//! sortie standard. Il est démarré à la première utilisation, puis gardé ouvert.
//! L'agent n'en voit que deux outils, `mcp_tools` et `mcp_call` : un serveur peut en
//! déclarer des centaines, qui ne tiendraient pas dans le contexte d'un modèle local.

mod client;

use std::collections::HashMap;
use std::sync::Arc;

pub use client::{Client, McpTool};

use crate::error::{AppError, Result};
use crate::settings::McpServerConfig;

#[derive(Default)]
pub struct McpManager {
    clients: tokio::sync::Mutex<HashMap<String, Arc<Client>>>,
}

impl McpManager {
    /// Client prêt à l'emploi, relancé si le processus s'est arrêté ou si sa commande a changé.
    pub async fn client(&self, cfg: &McpServerConfig) -> Result<Arc<Client>> {
        let mut clients = self.clients.lock().await;
        if let Some(c) = clients.get(&cfg.name).filter(|c| c.is_alive() && c.command() == cfg.command) {
            return Ok(c.clone());
        }
        clients.remove(&cfg.name);
        let c = Arc::new(Client::start(&cfg.command).await.map_err(|e| {
            AppError::msg(format!("Le serveur MCP « {} » n'a pas démarré : {e}", cfg.name))
        })?);
        clients.insert(cfg.name.clone(), c.clone());
        Ok(c)
    }

    /// Arrête les serveurs qui ne figurent plus parmi ceux activés.
    pub async fn retain(&self, enabled: &[McpServerConfig]) {
        self.clients.lock().await.retain(|name, c| enabled.iter().any(|s| &s.name == name && s.command == c.command()));
    }
}

/// Découpe une ligne de commande en respectant les guillemets doubles.
pub fn split_command(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_arguments() {
        assert_eq!(split_command(r#"npx -y  rea-agents@7.2.0 mcp"#), ["npx", "-y", "rea-agents@7.2.0", "mcp"]);
        assert_eq!(split_command(r#""C:\Program Files\x\s.exe" --a "b c" """#), [
            r"C:\Program Files\x\s.exe",
            "--a",
            "b c",
            ""
        ]);
    }
}

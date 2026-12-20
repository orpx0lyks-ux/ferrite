//! Paramètres globaux et surcharges par session.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    /// Chaque modification et chaque commande est soumise à validation.
    Ask,
    /// Les modifications sont appliquées puis révisables ; les commandes reconnues
    /// sans risque passent seules. Suppressions, commits et commandes sensibles
    /// restent toujours soumis à validation.
    AutoEdit,
    /// Comme AutoEdit, et toute commande non dangereuse passe seule. Les commandes
    /// dangereuses (suppression, réseau, système, hors du projet…) restent soumises
    /// à validation, sauf dans les dossiers autorisés.
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolMode {
    /// API native, repli automatique sur le prompt si le serveur la refuse.
    Auto,
    Native,
    Prompt,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub base_url: String,
    pub model: String,
    pub temperature: f32,
    pub top_p: f32,
    pub context_size: u32,
    pub max_tokens: u32,
    pub streaming: bool,
    pub tool_mode: ToolMode,
    pub permission_mode: PermissionMode,
    pub max_steps: u32,
    pub command_timeout_s: u64,
    pub instructions: String,
    /// Fenêtre du navigateur de test visible (sinon, sans fenêtre).
    pub test_browser_visible: bool,
    /// Fenêtres ouvertes par l'agent envoyées sur son propre bureau virtuel.
    pub agent_desktop: bool,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:8080/v1".into(),
            model: "Qwen3-Coder-30B-A3B-Instruct".into(),
            // Valeurs recommandées par Qwen pour Qwen3-Coder, température abaissée
            // pour des appels d'outils plus stables.
            temperature: 0.3,
            top_p: 0.8,
            context_size: 32768,
            max_tokens: 8192,
            streaming: true,
            tool_mode: ToolMode::Auto,
            permission_mode: PermissionMode::Ask,
            max_steps: 60,
            command_timeout_s: 300,
            instructions: String::new(),
            test_browser_visible: true,
            agent_desktop: true,
        }
    }
}

/// Serveur d'outils externe (Model Context Protocol), lancé en local sur stdio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    /// Identifiant court, donné au modèle : lettres, chiffres, « - » et « _ ».
    pub name: String,
    /// Ligne de commande, par exemple `npx -y rea-agents@7.2.0 mcp`.
    pub command: String,
    pub enabled: bool,
}

/// REA (Reverse Engineer Anything), proposé désactivé : son premier lancement télécharge
/// le paquet npm, ce que l'utilisateur doit choisir.
pub fn rea_preset() -> McpServerConfig {
    McpServerConfig { name: "rea".into(), command: "npx -y rea-agents@7.2.0 mcp".into(), enabled: false }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub ai: AiSettings,
    pub mcp_servers: Vec<McpServerConfig>,
    pub auto_save: bool,
    pub auto_save_delay_ms: u32,
    pub format_on_save: bool,
    pub font_size: u32,
    pub default_shell: String,
    /// Dossiers hors du projet que les commandes de l'agent peuvent viser sans confirmation.
    pub trusted_dirs: Vec<String>,
    /// Démarrer le serveur du modèle (llama-server) avec Ferrite s'il ne tourne pas.
    pub model_autostart: bool,
    /// Fichier .gguf du modèle ; vide : recherche dans les dossiers habituels.
    pub model_file: String,
    /// llama-server.exe ; vide : PATH, puis ~\\llama.cpp, puis celui d'Ollama.
    pub model_server: String,
    /// Dossier où télécharger les modèles ; vide : celui du modèle actuel, sinon ~/models.
    pub models_dir: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            ai: AiSettings::default(),
            mcp_servers: vec![rea_preset()],
            auto_save: false,
            auto_save_delay_ms: 1000,
            format_on_save: false,
            font_size: 13,
            default_shell: "powershell".into(),
            trusted_dirs: vec![],
            model_autostart: true,
            model_file: String::new(),
            model_server: String::new(),
            models_dir: String::new(),
        }
    }
}

impl AppSettings {
    /// Refuse les valeurs incohérentes avant de les enregistrer.
    pub fn validate(&self) -> Result<(), String> {
        self.ai.validate()?;
        if !(8..=40).contains(&self.font_size) {
            return Err("La taille de police doit être comprise entre 8 et 40".into());
        }
        let mut names = std::collections::HashSet::new();
        for s in &self.mcp_servers {
            let valid = (1..=32).contains(&s.name.len())
                && s.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if !valid {
                return Err(format!(
                    "Nom de serveur MCP invalide « {} » : 1 à 32 lettres, chiffres, « - » ou « _ »",
                    s.name
                ));
            }
            if !names.insert(s.name.to_lowercase()) {
                return Err(format!("Deux serveurs MCP portent le nom « {} »", s.name));
            }
            if s.command.trim().is_empty() {
                return Err(format!("La commande du serveur MCP « {} » est vide", s.name));
            }
        }
        for d in &self.trusted_dirs {
            let p = std::path::Path::new(d.trim());
            if !p.is_absolute() || p.parent().is_none() {
                return Err(format!("Dossier de confiance invalide « {d} » : chemin complet, pas un disque entier"));
            }
        }
        if self.auto_save_delay_ms < 200 {
            return Err("Le délai de sauvegarde automatique doit être d'au moins 200 ms".into());
        }
        Ok(())
    }
}

impl AiSettings {
    pub fn validate(&self) -> Result<(), String> {
        let url = reqwest::Url::parse(&self.base_url).map_err(|e| format!("Adresse du serveur invalide : {e}"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("L'adresse du serveur doit commencer par http:// ou https://".into());
        }
        if !(0.0..=2.0).contains(&self.temperature) {
            return Err("La température doit être comprise entre 0 et 2".into());
        }
        if !(0.0..=1.0).contains(&self.top_p) {
            return Err("top_p doit être compris entre 0 et 1".into());
        }
        if self.context_size < 4096 {
            return Err("Le contexte doit être d'au moins 4096 jetons".into());
        }
        if self.max_tokens < 256 || self.max_tokens > self.context_size / 2 {
            return Err("La réponse maximale doit être comprise entre 256 jetons et la moitié du contexte".into());
        }
        if self.max_steps == 0 || self.command_timeout_s == 0 {
            return Err("Le nombre d'étapes et le délai des commandes doivent être supérieurs à 0".into());
        }
        Ok(())
    }

    /// Applique les surcharges d'une session (objet JSON partiel).
    pub fn with_overrides(&self, overrides: &Value) -> Result<Self, String> {
        let mut base = serde_json::to_value(self).map_err(|e| e.to_string())?;
        if let (Some(base), Some(over)) = (base.as_object_mut(), overrides.as_object()) {
            for (k, v) in over.iter().filter(|(_, v)| !v.is_null()) {
                base.insert(k.clone(), v.clone());
            }
        }
        let merged: Self = serde_json::from_value(base).map_err(|e| format!("Paramètre de session invalide : {e}"))?;
        merged.validate()?;
        Ok(merged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn overrides_merge_and_validate() {
        let s = AiSettings::default();
        let m = s.with_overrides(&json!({"temperature": 0.9, "model": null, "permission_mode": "auto_edit"})).unwrap();
        assert_eq!(m.temperature, 0.9);
        assert_eq!(m.model, s.model);
        assert_eq!(m.permission_mode, PermissionMode::AutoEdit);
        assert!(s.with_overrides(&json!({"temperature": 9})).is_err());
        assert!(s.with_overrides(&json!({"base_url": "file:///c:/x"})).is_err());
    }
}

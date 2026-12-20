//! Ferrite — IDE agentique local.
//!
//! Toute la logique vit ici, en Rust ; l'interface React n'est qu'une couche
//! d'affichage qui passe par les commandes de [`commands`].
//!
//! - [`agent`] : boucle autonome, outils, permissions, annulation
//! - [`ai`] : client compatible OpenAI, flux SSE, appels d'outils, contexte
//! - [`filesystem`], [`editor`], [`project`], [`git`], [`terminal`], [`browser`]
//! - [`sessions`] : persistance SQLite
//! - [`security`] : confinement des chemins et classement des commandes

pub mod agent;
pub mod automation;
pub mod model_server;
pub mod models;
pub mod ai;
mod app;
pub mod browser;
mod commands;
pub mod editor;
pub mod error;
pub mod filesystem;
pub mod git;
pub mod mcp;
pub mod project;
pub mod security;
pub mod sessions;
pub mod settings;
pub mod terminal;
mod updates;

pub use app::run;

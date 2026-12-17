//! Confinement des chemins ([`sandbox`]) et classement des commandes ([`validation`]).

pub mod sandbox;
pub mod validation;

pub use sandbox::Sandbox;
pub use validation::{CommandRisk, classify_command};

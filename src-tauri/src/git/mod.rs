//! Intégration Git, via l'exécutable `git` de l'utilisateur (mêmes règles, hooks et identité).

pub mod repository;

pub use repository::Repo;

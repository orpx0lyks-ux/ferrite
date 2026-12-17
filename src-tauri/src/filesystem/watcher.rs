//! Surveillance du projet ouvert. Les événements sont regroupés avant d'être transmis.

use std::collections::BTreeSet;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use notify::{EventKind, RecursiveMode, Watcher};
use serde::Serialize;

use super::explorer::is_noise;
use crate::error::{AppError, Result};
use crate::security::Sandbox;

#[derive(Debug, Clone, Serialize)]
pub struct FsChange {
    /// Chemins relatifs modifiés.
    pub paths: Vec<String>,
    /// L'état Git (index, HEAD, branches) a pu changer.
    pub git: bool,
}

/// Arrête la surveillance lorsqu'il est détruit.
pub struct ProjectWatcher {
    _inner: notify::RecommendedWatcher,
}

impl ProjectWatcher {
    pub fn start(sb: Sandbox, on_change: impl Fn(FsChange) + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let err = |e: notify::Error| AppError::msg(format!("Surveillance du dossier impossible : {e}"));
        let mut inner = notify::recommended_watcher(move |ev| drop(tx.send(ev))).map_err(err)?;
        inner.watch(sb.root(), RecursiveMode::Recursive).map_err(err)?;

        std::thread::spawn(move || {
            // Le canal se ferme quand le watcher est détruit, ce qui termine le fil.
            while let Ok(first) = rx.recv() {
                let (mut paths, mut git) = (BTreeSet::new(), false);
                let mut absorb = |ev: notify::Result<notify::Event>| {
                    let Ok(ev) = ev else { return };
                    if matches!(ev.kind, EventKind::Access(_)) {
                        return;
                    }
                    for p in ev.paths {
                        let rel = sb.rel(&p);
                        if rel.split('/').next() == Some(".git") {
                            git |= !rel.ends_with(".lock") && !rel.starts_with(".git/objects");
                        } else if !rel.ends_with(".ferrite-tmp") && !rel.split('/').rev().skip(1).any(is_noise) {
                            paths.insert(rel);
                        }
                    }
                };
                absorb(first);
                let start = Instant::now();
                loop {
                    match rx.recv_timeout(Duration::from_millis(150)) {
                        Ok(ev) => absorb(ev),
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                    if start.elapsed() > Duration::from_secs(1) {
                        break;
                    }
                }
                if git || !paths.is_empty() {
                    on_change(FsChange { paths: paths.into_iter().collect(), git });
                }
            }
        });
        Ok(Self { _inner: inner })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_changes_and_skips_noise() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("target/debug")).unwrap();
        let sb = Sandbox::new(d.path()).unwrap();
        let (tx, rx) = mpsc::channel();
        let _w = ProjectWatcher::start(sb, move |c| drop(tx.send(c))).unwrap();
        std::fs::write(d.path().join("target/debug/x"), "1").unwrap();
        std::fs::write(d.path().join("new.rs"), "1").unwrap();
        let c = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(c.paths.contains(&"new.rs".to_string()), "{c:?}");
        assert!(!c.paths.iter().any(|p| p.contains("debug/x")), "{c:?}");
    }
}

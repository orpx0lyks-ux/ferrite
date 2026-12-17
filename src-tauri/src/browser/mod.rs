//! Navigateur intégré : une webview WebView2 enfant par onglet, superposée à la zone
//! réservée par l'interface.
//!
//! Ces webviews affichent du contenu distant : elles n'ont aucune capacité Tauri
//! (voir `capabilities/main.json`) et leurs appels IPC sont rejetés dans `app.rs`.

use serde::{Deserialize, Serialize};
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Rect, Url, Webview, WebviewBuilder, WebviewUrl};

use crate::error::{AppError, Result};

const PREFIX: &str = "browser-";

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Bounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl From<Bounds> for Rect {
    fn from(b: Bounds) -> Self {
        Rect {
            position: LogicalPosition::new(b.x, b.y).into(),
            size: LogicalSize::new(b.width.max(1.0), b.height.max(1.0)).into(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum BrowserEvent {
    Navigated { tab: String, url: String, loading: bool },
    Title { tab: String, title: String },
    NewTab { url: String },
    DownloadBlocked { url: String },
}

fn emit(app: &AppHandle, e: BrowserEvent) {
    let _ = app.emit_to("main", "browser", e);
}

fn label(tab: &str) -> Result<String> {
    if tab.is_empty() || !tab.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(AppError::msg("Onglet invalide"));
    }
    Ok(format!("{PREFIX}{tab}"))
}

fn get(app: &AppHandle, tab: &str) -> Result<Webview> {
    app.get_webview(&label(tab)?).ok_or_else(|| AppError::msg("Onglet de navigateur fermé"))
}

pub fn parse_url(input: &str) -> Result<Url> {
    let url = Url::parse(input.trim()).map_err(|_| AppError::msg(format!("Adresse invalide : {input}")))?;
    if !is_web(&url) {
        return Err(AppError::Denied("seules les adresses http et https sont autorisées".into()));
    }
    Ok(url)
}

fn is_web(url: &Url) -> bool {
    // L'origine interne de l'application ne doit jamais être chargée dans un onglet.
    matches!(url.scheme(), "http" | "https") && !url.host_str().is_some_and(|h| h == "tauri.localhost" || h == "ipc.localhost")
}

pub fn open(app: &AppHandle, tab: &str, url: &str, bounds: Bounds) -> Result<()> {
    let url = parse_url(url)?;
    let label = label(tab)?;
    if let Some(w) = app.get_webview(&label) {
        w.set_bounds(bounds.into())?;
        w.show()?;
        return Ok(w.navigate(url)?);
    }
    let window = app.get_window("main").ok_or_else(|| AppError::msg("Fenêtre principale introuvable"))?;
    let (a1, a2, a3, a4) = (app.clone(), app.clone(), app.clone(), app.clone());
    let (t1, t2) = (tab.to_string(), tab.to_string());
    let builder = WebviewBuilder::new(label, WebviewUrl::External(url))
        .on_navigation(|u| is_web(u) || u.as_str() == "about:blank")
        .on_page_load(move |_, p| {
            let loading = matches!(p.event(), PageLoadEvent::Started);
            emit(&a1, BrowserEvent::Navigated { tab: t1.clone(), url: p.url().to_string(), loading });
        })
        .on_document_title_changed(move |_, title| emit(&a2, BrowserEvent::Title { tab: t2.clone(), title }))
        .on_new_window(move |u, _| {
            if is_web(&u) {
                emit(&a3, BrowserEvent::NewTab { url: u.to_string() });
            }
            NewWindowResponse::Deny
        })
        .on_download(move |_, e| {
            if let DownloadEvent::Requested { url, .. } = e {
                emit(&a4, BrowserEvent::DownloadBlocked { url: url.to_string() });
            }
            false
        });
    let r: Rect = bounds.into();
    window.add_child(builder, r.position, r.size)?;
    Ok(())
}

pub fn action(app: &AppHandle, tab: &str, action: &str) -> Result<()> {
    let w = get(app, tab)?;
    match action {
        "back" => w.eval("history.back()")?,
        "forward" => w.eval("history.forward()")?,
        "reload" => w.reload()?,
        "close" => w.close()?,
        _ => return Err(AppError::msg("Action de navigateur inconnue")),
    }
    Ok(())
}

/// Place l'onglet visible et masque tous les autres. `None` masque tout.
pub fn layout(app: &AppHandle, visible: Option<(&str, Bounds)>) -> Result<()> {
    let shown = visible.map(|(t, b)| Ok::<_, AppError>((label(t)?, b))).transpose()?;
    for (name, w) in app.webviews() {
        if !name.starts_with(PREFIX) {
            continue;
        }
        match &shown {
            Some((l, b)) if *l == name => {
                w.set_bounds((*b).into())?;
                w.show()?;
            }
            _ => w.hide()?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_urls() {
        assert!(parse_url("https://doc.rust-lang.org/std/").is_ok());
        assert!(parse_url("http://localhost:3000").is_ok());
        for u in ["file:///c:/x", "javascript:alert(1)", "http://tauri.localhost/", "http://ipc.localhost/x", "data:text/html,x", "rust"] {
            assert!(parse_url(u).is_err(), "{u}");
        }
        assert!(label("a/b").is_err());
    }
}

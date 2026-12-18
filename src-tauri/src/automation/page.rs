//! Actions sur une page : lecture sous forme de texte, clic, saisie, touches, attente.
//!
//! Le modèle ne voit pas d'images : la page lui est décrite en texte, chaque élément
//! utilisable portant un repère (`e12`) qu'il réutilise pour agir.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::cdp::Cdp;
use crate::error::{AppError, Result};

/// Taille maximale d'une description de page.
const MAX_SNAPSHOT: usize = 7000;

/// Parcourt la page visible et la décrit ligne par ligne. Les repères sont gardés sur les
/// éléments (`data-ferrite-ref`) : ils restent valables d'une lecture à l'autre.
const SNAPSHOT_JS: &str = r#"(() => {
  const w = window;
  w.__ferriteN = w.__ferriteN || 0;
  const out = [];
  const visible = (el) => {
    if (!el.getClientRects().length) return false;
    const s = getComputedStyle(el);
    return s.visibility !== 'hidden' && s.display !== 'none' && s.opacity !== '0';
  };
  const ref = (el) => {
    if (!el.dataset.ferriteRef) el.dataset.ferriteRef = 'e' + (++w.__ferriteN);
    return el.dataset.ferriteRef;
  };
  const clean = (t) => (t || '').replace(/\s+/g, ' ').trim();
  const cut = (t, n) => (t.length > n ? t.slice(0, n) + '…' : t);
  const labelOf = (el) => {
    const id = el.id && document.querySelector('label[for="' + CSS.escape(el.id) + '"]');
    return clean(el.getAttribute('aria-label') || (id && id.innerText) || el.closest('label')?.innerText
      || el.getAttribute('placeholder') || el.getAttribute('title') || el.getAttribute('name') || '');
  };
  const interactive = (el) => {
    const t = el.tagName;
    if (['A', 'BUTTON', 'INPUT', 'TEXTAREA', 'SELECT', 'SUMMARY'].includes(t)) return t !== 'A' || el.hasAttribute('href');
    const role = el.getAttribute('role');
    if (['button', 'link', 'checkbox', 'radio', 'tab', 'menuitem', 'option', 'switch', 'textbox', 'combobox'].includes(role)) return true;
    if (el.isContentEditable && !el.parentElement?.isContentEditable) return true;
    return el.onclick != null || (getComputedStyle(el).cursor === 'pointer' && !el.parentElement?.closest('a,button,[role=button]')
      && getComputedStyle(el.parentElement || el).cursor !== 'pointer');
  };
  const describe = (el) => {
    const t = el.tagName, r = '[' + ref(el) + '] ';
    const dis = el.disabled ? ' (désactivé)' : '';
    if (t === 'A') return r + 'lien « ' + cut(clean(el.innerText) || labelOf(el), 80) + ' »' + (el.getAttribute('href')?.startsWith('#') ? '' : ' → ' + cut(el.getAttribute('href') || '', 60));
    if (t === 'BUTTON' || el.getAttribute('role') === 'button' || t === 'SUMMARY') return r + 'bouton « ' + cut(clean(el.innerText) || labelOf(el), 80) + ' »' + dis;
    if (t === 'SELECT') return r + 'liste « ' + labelOf(el) + ' » = « ' + clean(el.selectedOptions[0]?.innerText) + ' » parmi : ' + cut([...el.options].map((o) => clean(o.innerText)).join(', '), 160) + dis;
    if (t === 'INPUT' && ['checkbox', 'radio'].includes(el.type)) return r + (el.type === 'checkbox' ? 'case' : 'option') + ' « ' + labelOf(el) + ' »' + (el.checked ? ' (cochée)' : ' (non cochée)') + dis;
    if (t === 'INPUT' && ['submit', 'button', 'reset'].includes(el.type)) return r + 'bouton « ' + (el.value || labelOf(el)) + ' »' + dis;
    if (t === 'INPUT' || t === 'TEXTAREA' || el.isContentEditable) {
      const v = el.isContentEditable ? el.innerText : el.type === 'password' ? '•'.repeat(el.value.length) : el.value;
      const val = clean(v);
      return r + 'champ' + (el.type && t === 'INPUT' && el.type !== 'text' ? ' ' + el.type : '') + ' « ' + labelOf(el) + ' »' + (val ? ' = « ' + cut(val, 120) + ' »' : ' (vide)') + dis;
    }
    return r + (el.getAttribute('role') || 'élément cliquable') + ' « ' + cut(clean(el.innerText) || labelOf(el), 80) + ' »';
  };
  const walk = (node) => {
    for (const c of node.childNodes) {
      if (c.nodeType === 3) {
        const t = clean(c.textContent);
        if (t) out.push(cut(t, 300));
        continue;
      }
      if (c.nodeType !== 1) continue;
      if (['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'SVG', 'svg'].includes(c.tagName)) continue;
      if (!visible(c)) continue;
      if (interactive(c)) { out.push(describe(c)); if (c.tagName !== 'A' && c.tagName !== 'BUTTON' && !c.isContentEditable && c.children.length && !['SELECT', 'TEXTAREA'].includes(c.tagName)) walk(c); continue; }
      if (/^H[1-6]$/.test(c.tagName)) { out.push('#'.repeat(+c.tagName[1]) + ' ' + cut(clean(c.innerText), 200)); continue; }
      if (c.tagName === 'IMG') { const a = clean(c.alt); if (a) out.push('[image « ' + cut(a, 80) + ' »]'); continue; }
      if (c.tagName === 'IFRAME') { out.push('[cadre ' + (c.src || '') + ']'); continue; }
      if (c.shadowRoot) walk(c.shadowRoot);
      walk(c);
    }
  };
  walk(document.body || document.documentElement);
  // Fusionne les fragments de texte consécutifs.
  const lines = [];
  for (const l of out) {
    const last = lines[lines.length - 1];
    if (last !== undefined && !l.startsWith('[') && !l.startsWith('#') && !last.startsWith('[') && !last.startsWith('#') && last.length + l.length < 300) lines[lines.length - 1] = last + ' ' + l;
    else lines.push(l);
  }
  const f = document.activeElement;
  return { url: location.href, title: document.title, focus: f && f !== document.body && f.dataset ? f.dataset.ferriteRef || null : null, lines };
})()"#;

pub struct Page {
    pub cdp: Cdp,
}

#[derive(Debug, Clone, Copy)]
pub struct Key {
    name: &'static str,
    code: &'static str,
    vk: u32,
    text: Option<&'static str>,
}

const KEYS: &[Key] = &[
    Key { name: "Enter", code: "Enter", vk: 13, text: Some("\r") },
    Key { name: "Tab", code: "Tab", vk: 9, text: None },
    Key { name: "Escape", code: "Escape", vk: 27, text: None },
    Key { name: "Backspace", code: "Backspace", vk: 8, text: None },
    Key { name: "Delete", code: "Delete", vk: 46, text: None },
    Key { name: "ArrowUp", code: "ArrowUp", vk: 38, text: None },
    Key { name: "ArrowDown", code: "ArrowDown", vk: 40, text: None },
    Key { name: "ArrowLeft", code: "ArrowLeft", vk: 37, text: None },
    Key { name: "ArrowRight", code: "ArrowRight", vk: 39, text: None },
    Key { name: "Home", code: "Home", vk: 36, text: None },
    Key { name: "End", code: "End", vk: 35, text: None },
    Key { name: "PageUp", code: "PageUp", vk: 33, text: None },
    Key { name: "PageDown", code: "PageDown", vk: 34, text: None },
    Key { name: "Space", code: "Space", vk: 32, text: Some(" ") },
    Key { name: "F5", code: "F5", vk: 116, text: None },
];

fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

impl Page {
    pub async fn new(ws: &str) -> Result<Self> {
        Ok(Self { cdp: Cdp::connect(ws).await? })
    }

    /// Description textuelle de la page, avec les erreurs relevées depuis la dernière lecture.
    pub async fn snapshot(&self) -> Result<String> {
        self.settle().await;
        let v = self.cdp.eval(SNAPSHOT_JS).await?;
        let mut text = format!(
            "Page : {} — {}\n",
            v["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("(sans titre)"),
            v["url"].as_str().unwrap_or("")
        );
        if let Some(f) = v["focus"].as_str() {
            text.push_str(&format!("Élément actif : [{f}]\n"));
        }
        text.push('\n');
        let lines: Vec<&str> = v["lines"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let mut used = text.len();
        let mut shown = 0;
        for l in &lines {
            if used + l.len() > MAX_SNAPSHOT {
                break;
            }
            text.push_str(l);
            text.push('\n');
            used += l.len() + 1;
            shown += 1;
        }
        if lines.is_empty() {
            text.push_str("(page vide)\n");
        } else if shown < lines.len() {
            text.push_str(&format!("[… {} lignes non affichées : utiliser wait ou faire défiler]\n", lines.len() - shown));
        }
        let problems = self.cdp.take_problems();
        if !problems.is_empty() {
            text.push_str("\nErreurs de la page :\n");
            for p in problems.iter().take(15) {
                text.push_str(&format!("- {p}\n"));
            }
        }
        Ok(text)
    }

    /// Laisse la page finir de se charger et de réagir.
    async fn settle(&self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            match self.cdp.eval("document.readyState").await {
                Ok(v) if v == "complete" => break,
                Err(_) => break,
                _ => tokio::time::sleep(Duration::from_millis(150)).await,
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    pub async fn navigate(&self, url: &str) -> Result<()> {
        let r = self.cdp.call("Page.navigate", json!({"url": url})).await?;
        if let Some(e) = r["errorText"].as_str().filter(|e| !e.is_empty()) {
            return Err(AppError::msg(format!("Page inaccessible ({e}) : {url}")));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        Ok(())
    }

    pub async fn url(&self) -> Result<String> {
        Ok(self.cdp.eval("location.href").await?.as_str().unwrap_or("").to_string())
    }

    /// Centre visible d'un élément désigné par son repère, après défilement jusqu'à lui.
    async fn locate(&self, r: &str) -> Result<(f64, f64)> {
        let js = format!(
            r#"(() => {{
  const el = document.querySelector('[data-ferrite-ref=' + {r} + ']');
  if (!el) return {{ error: 'absent' }};
  el.scrollIntoView({{ block: 'center', inline: 'center' }});
  const b = el.getBoundingClientRect();
  if (!b.width || !b.height) return {{ error: 'invisible' }};
  const x = b.left + b.width / 2, y = b.top + b.height / 2;
  const hit = document.elementFromPoint(x, y);
  if (hit && hit !== el && !el.contains(hit) && !hit.contains(el)) {{
    const d = (hit.innerText || hit.tagName).replace(/\s+/g, ' ').trim().slice(0, 60);
    return {{ error: 'masqué par « ' + d + ' »' }};
  }}
  return {{ x, y }};
}})()"#,
            r = js_str(r)
        );
        let v = self.cdp.eval(&js).await?;
        if let Some(e) = v["error"].as_str() {
            return Err(AppError::msg(match e {
                "absent" => format!("Aucun élément [{r}] : relire la page avec snapshot, les repères ont pu changer"),
                other => format!("L'élément [{r}] est {other}"),
            }));
        }
        Ok((v["x"].as_f64().unwrap_or(0.0), v["y"].as_f64().unwrap_or(0.0)))
    }

    /// Repère d'un élément utilisable dont le texte correspond.
    pub async fn find_by_text(&self, text: &str) -> Result<String> {
        self.cdp.eval(SNAPSHOT_JS).await?;
        let js = format!(
            r#"(() => {{
  const want = {t}.toLowerCase();
  const all = [...document.querySelectorAll('[data-ferrite-ref]')].filter((e) => e.getClientRects().length);
  const txt = (e) => (e.innerText || e.value || e.getAttribute('aria-label') || e.title || '').replace(/\s+/g, ' ').trim().toLowerCase();
  const hit = all.find((e) => txt(e) === want) || all.find((e) => txt(e).includes(want));
  return hit ? hit.dataset.ferriteRef : null;
}})()"#,
            t = js_str(text)
        );
        self.cdp
            .eval(&js)
            .await?
            .as_str()
            .map(String::from)
            .ok_or_else(|| AppError::msg(format!("Aucun élément utilisable ne contient « {text} »")))
    }

    async fn mouse(&self, kind: &str, x: f64, y: f64) -> Result<()> {
        self.cdp
            .call(
                "Input.dispatchMouseEvent",
                json!({"type": kind, "x": x, "y": y, "button": "left", "buttons": if kind == "mouseReleased" { 0 } else { 1 }, "clickCount": 1}),
            )
            .await?;
        Ok(())
    }

    /// Clic réel de souris au centre de l'élément, comme un utilisateur.
    pub async fn click(&self, r: &str) -> Result<()> {
        let (x, y) = self.locate(r).await?;
        self.cdp.call("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y})).await?;
        self.mouse("mousePressed", x, y).await?;
        self.mouse("mouseReleased", x, y).await?;
        Ok(())
    }

    /// Remplace le contenu du champ par `text`, en le tapant.
    pub async fn fill(&self, r: &str, text: &str) -> Result<()> {
        let js = format!(
            r#"(() => {{
  const el = document.querySelector('[data-ferrite-ref=' + {r} + ']');
  if (!el) return 'absent';
  el.scrollIntoView({{ block: 'center' }});
  el.focus();
  if (document.activeElement !== el && !el.contains(document.activeElement)) return 'non modifiable';
  if (el.isContentEditable) {{ document.execCommand('selectAll'); }}
  else if (typeof el.select === 'function') el.select();
  return 'ok';
}})()"#,
            r = js_str(r)
        );
        match self.cdp.eval(&js).await?.as_str() {
            Some("ok") => {}
            Some("absent") => return Err(AppError::msg(format!("Aucun élément [{r}] : relire la page avec snapshot"))),
            _ => return Err(AppError::msg(format!("L'élément [{r}] n'accepte pas de saisie"))),
        }
        // Une sélection remplacée par du texte vide : on efface explicitement.
        if text.is_empty() {
            self.key("Delete").await?;
        } else {
            self.cdp.call("Input.insertText", json!({"text": text})).await?;
        }
        Ok(())
    }

    /// Touche, éventuellement combinée : « Enter », « Ctrl+A », « Shift+Tab ».
    pub async fn key(&self, combo: &str) -> Result<()> {
        let parts: Vec<&str> = combo.split('+').map(str::trim).collect();
        let (mods, name) = parts.split_at(parts.len().saturating_sub(1));
        let name = name.first().copied().unwrap_or("");
        let mut modifiers = 0;
        for m in mods {
            modifiers |= match m.to_lowercase().as_str() {
                "alt" => 1,
                "ctrl" | "control" => 2,
                "meta" | "cmd" => 4,
                "shift" => 8,
                other => return Err(AppError::msg(format!("Modificateur inconnu : {other}"))),
            };
        }
        let (key, code, vk, text) = if let Some(k) = KEYS.iter().find(|k| k.name.eq_ignore_ascii_case(name)) {
            (k.name.to_string(), k.code.to_string(), k.vk, k.text.map(String::from))
        } else if name.chars().count() == 1 {
            let c = name.chars().next().unwrap_or(' ');
            let up = c.to_ascii_uppercase();
            let code = if up.is_ascii_digit() { format!("Digit{up}") } else { format!("Key{up}") };
            (c.to_string(), code, up as u32, Some(c.to_string()))
        } else {
            let names: Vec<_> = KEYS.iter().map(|k| k.name).collect();
            return Err(AppError::msg(format!("Touche inconnue « {name} ». Touches : {}, ou un caractère", names.join(", "))));
        };
        // Avec Ctrl ou Alt, la touche est un raccourci : pas de texte inséré.
        let text = text.filter(|_| modifiers & 3 == 0);
        let mut down = json!({"type": if text.is_some() { "keyDown" } else { "rawKeyDown" }, "key": key, "code": code,
            "windowsVirtualKeyCode": vk, "modifiers": modifiers});
        if let Some(t) = &text {
            down["text"] = json!(t);
        }
        self.cdp.call("Input.dispatchKeyEvent", down).await?;
        self.cdp
            .call(
                "Input.dispatchKeyEvent",
                json!({"type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk, "modifiers": modifiers}),
            )
            .await?;
        Ok(())
    }

    /// Attend que `text` apparaisse dans la page (ou disparaisse avec `gone`).
    pub async fn wait_text(&self, text: &str, gone: bool, timeout: Duration) -> Result<bool> {
        let js = format!("(document.body?.innerText || '').toLowerCase().includes({}.toLowerCase())", js_str(text));
        let start = Instant::now();
        loop {
            let present = self.cdp.eval(&js).await.ok().and_then(|v| v.as_bool()).unwrap_or(false);
            if present != gone {
                return Ok(true);
            }
            if start.elapsed() > timeout {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

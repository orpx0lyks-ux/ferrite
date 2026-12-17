import { openUrl } from "@tauri-apps/plugin-opener";
import { ArrowLeft, ArrowRight, ExternalLink, Plus, RotateCw, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { api } from "../../services/ipc";
import { toUrl } from "../../services/paths";
import { report, useApp } from "../../stores/app";
import { HOME, useBrowser } from "../../stores/browser";
import type { Bounds } from "../../types";

const LINKS = [
  ["Bibliothèque standard Rust", HOME],
  ["docs.rs", "https://docs.rs"],
  ["The Rust Book", "https://doc.rust-lang.org/book/"],
  ["Documentation Cargo", "https://doc.rust-lang.org/cargo/"],
  ["Tauri", "https://tauri.app"],
  ["MDN", "https://developer.mozilla.org/fr/"],
  ["Microsoft Learn", "https://learn.microsoft.com/fr-fr/"],
];

const boundsOf = (el: HTMLElement): Bounds => {
  const r = el.getBoundingClientRect();
  return { x: r.x, y: r.y, width: r.width, height: r.height };
};

export function Browser() {
  const { tabs, active, add, activate, close, patch } = useBrowser();
  // Une webview native recouvre tout : la masquer dès qu'une boîte s'affiche au-dessus.
  const covered = useApp((s) => !!s.modal || !!s.dialog);
  const tab = tabs.find((t) => t.id === active);
  const tabId = tab?.id;
  const area = useRef<HTMLDivElement>(null);
  const bar = useRef<HTMLInputElement>(null);
  const [address, setAddress] = useState("");
  const [editing, setEditing] = useState(false);

  useEffect(() => {
    if (!editing) setAddress(tab?.url ?? "");
  }, [tab?.url, tabId, editing]);

  useEffect(() => {
    const el = area.current;
    if (!el || !tabId || covered) {
      void api.browserLayout(null, null).catch(report);
      return;
    }
    let shown = true;
    const place = () => {
      if (shown) void api.browserLayout(tabId, boundsOf(el)).catch(() => {});
    };
    const known = useBrowser.getState().tabs.find((t) => t.id === tabId);
    if (known && !known.live) {
      patch(tabId, { live: true });
      // Si l'utilisateur a changé d'onglet entre-temps, la page ne doit pas rester visible.
      api.browserOpen(tabId, known.url, boundsOf(el)).then(
        () => (shown ? place() : useApp.getState().rightTab !== "browser" && api.browserLayout(null, null)),
        report,
      );
    } else place();
    const observer = new ResizeObserver(place);
    observer.observe(el);
    window.addEventListener("resize", place);
    // Le panneau peut se déplacer sans changer de taille.
    let previous = JSON.stringify(boundsOf(el));
    const timer = setInterval(() => {
      const now = JSON.stringify(boundsOf(el));
      if (now !== previous) place();
      previous = now;
    }, 200);
    return () => {
      shown = false;
      observer.disconnect();
      clearInterval(timer);
      window.removeEventListener("resize", place);
      void api.browserLayout(null, null).catch(() => {});
    };
  }, [tabId, covered, patch]);

  const go = (input: string) => {
    if (!input.trim()) return;
    const target = toUrl(input);
    setEditing(false);
    bar.current?.blur();
    if (!tab) return add(target);
    patch(tab.id, { url: target, live: true, loading: true });
    api.browserOpen(tab.id, target, boundsOf(area.current!)).catch(report);
  };
  const act = (a: "back" | "forward" | "reload") => tab && void api.browserAction(tab.id, a).catch(report);

  return (
    <div className="pane">
      <div className="subtabs">
        <div className="subtabs-scroll" role="tablist">
          {tabs.map((t) => (
            <div key={t.id} role="tab" aria-selected={t.id === active} className="subtab" title={t.url} onMouseDown={(e) => e.button === 0 && activate(t.id)}>
              <span className="ellipsis">{t.title || t.url.replace(/^https?:\/\//, "")}</span>
              <button className="icon" title="Fermer l'onglet" onMouseDown={(e) => e.stopPropagation()} onClick={() => close(t.id)}><X size={12} /></button>
            </div>
          ))}
        </div>
        <button className="icon" title="Nouvel onglet" onClick={() => add(HOME)}><Plus size={15} /></button>
      </div>
      <form
        className="address"
        onSubmit={(e) => {
          e.preventDefault();
          go(address);
        }}
      >
        <button type="button" className="icon" title="Précédent" disabled={!tab} onClick={() => act("back")}><ArrowLeft size={15} /></button>
        <button type="button" className="icon" title="Suivant" disabled={!tab} onClick={() => act("forward")}><ArrowRight size={15} /></button>
        <button type="button" className="icon" title="Actualiser" disabled={!tab} onClick={() => act("reload")}>
          <RotateCw size={14} className={tab?.loading ? "spin" : ""} />
        </button>
        <input
          ref={bar} value={address} placeholder="Adresse ou recherche" aria-label="Adresse"
          onFocus={(e) => {
            setEditing(true);
            e.target.select();
          }}
          onBlur={() => setEditing(false)} onChange={(e) => setAddress(e.target.value)}
        />
        <button type="button" className="icon" title="Ouvrir dans le navigateur du système" disabled={!tab} onClick={() => tab && void openUrl(tab.url).catch(report)}>
          <ExternalLink size={14} />
        </button>
      </form>
      <div className="browser-area" ref={area}>
        {!tab && (
          <div className="links">
            <h3>Documentation</h3>
            {LINKS.map(([name, u]) => (
              <button key={u} className="list-row" onClick={() => add(u)}>{name}<small className="ellipsis">{u.slice(8)}</small></button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

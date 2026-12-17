// Onglets du navigateur intégré. Les pages vivent dans des webviews natives côté Rust.

import { create } from "zustand";
import { api } from "../services/ipc";
import { toUrl } from "../services/paths";
import type { BrowserEvent } from "../types";
import { saveUiState, useApp } from "./app";

export interface BrowserTab {
  id: string;
  url: string;
  title: string;
  loading: boolean;
  /** La webview native existe. */
  live: boolean;
}

interface BrowserStore {
  tabs: BrowserTab[];
  active: string | null;
  add: (url: string) => void;
  patch: (id: string, p: Partial<BrowserTab>) => void;
  activate: (id: string) => void;
  close: (id: string) => void;
  load: (urls: string[], active: number) => void;
  receive: (e: BrowserEvent) => void;
}

export const HOME = "https://doc.rust-lang.org/std/";
const make = (url: string): BrowserTab => ({ id: crypto.randomUUID(), url, title: "", loading: false, live: false });

function persist() {
  const { tabs, active } = useBrowser.getState();
  useApp.setState({
    browserState: { urls: tabs.map((t) => t.url), active: Math.max(0, tabs.findIndex((t) => t.id === active)) },
  });
  saveUiState();
}

const closeNative = (t: BrowserTab) => t.live && void api.browserAction(t.id, "close").catch(() => {});

export const useBrowser = create<BrowserStore>()((set, get) => ({
  tabs: [],
  active: null,

  add: (url) => {
    const t = make(url);
    set((s) => ({ tabs: [...s.tabs, t], active: t.id }));
    persist();
  },
  patch: (id, p) => {
    set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, ...p } : t)) }));
    if (p.url) persist();
  },
  activate: (active) => {
    set({ active });
    persist();
  },
  close: (id) => {
    const { tabs, active } = get();
    const i = tabs.findIndex((t) => t.id === id);
    if (i < 0) return;
    closeNative(tabs[i]);
    const rest = tabs.toSpliced(i, 1);
    set({ tabs: rest, active: active === id ? (rest[Math.min(i, rest.length - 1)]?.id ?? null) : active });
    persist();
  },
  /** Remplace tous les onglets, au changement de session. Les pages se chargent à l'affichage. */
  load: (urls, active) => {
    get().tabs.forEach(closeNative);
    const tabs = urls.map(make);
    set({ tabs, active: tabs[active]?.id ?? tabs[0]?.id ?? null });
  },
  receive: (e) => {
    if (e.type === "navigated") get().patch(e.tab, { loading: e.loading, ...(e.url.startsWith("http") ? { url: e.url } : {}) });
    else if (e.type === "title") get().patch(e.tab, { title: e.title });
    else if (e.type === "new_tab") get().add(e.url);
    else useApp.getState().toast("Téléchargement bloqué : ouvrir la page dans le navigateur du système pour télécharger");
  },
}));

export function openInBrowser(href: string) {
  if (!/^https?:/i.test(href)) return;
  useBrowser.getState().add(toUrl(href));
  useApp.getState().setRightTab("browser");
}

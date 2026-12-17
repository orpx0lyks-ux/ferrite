// État général : sessions, paramètres, onglet de droite, boîtes de dialogue, notifications.

import { create } from "zustand";
import { api, errorOf } from "../services/ipc";
import type { AppSettings, FsChange, RightTab, Session, SessionData, UiState } from "../types";
import { useAgent } from "./agent";
import { useBrowser } from "./browser";
import { useEditor } from "./editor";
import { useTerminals } from "./terminals";

export interface Toast {
  id: number;
  kind: "error" | "info";
  text: string;
}

export interface DialogSpec {
  title: string;
  body?: string;
  confirm: string;
  danger?: boolean;
  /** Présent : la boîte demande une saisie. */
  input?: { value: string; placeholder?: string };
  /** Troisième choix, par exemple « Ne pas enregistrer ». */
  alt?: string;
}

/** `null` : annulé ; `"alt"` : troisième choix ; sinon texte saisi (vide pour une confirmation). */
export type DialogResult = null | "alt" | { text: string };

interface AppStore {
  ready: boolean;
  settings: AppSettings | null;
  sessions: Session[];
  query: string;
  session: Session | null;
  available: boolean;
  opening: boolean;
  rightTab: RightTab;
  expanded: string[];
  browserState: UiState["browser"];
  /** Dernière salve de modifications sur disque, avec un compteur pour déclencher les effets. */
  fs: FsChange & { tick: number };
  toasts: Toast[];
  dialog: (DialogSpec & { resolve: (r: DialogResult) => void }) | null;
  modal: "settings" | "new-session" | "quick-open" | null;
  searchFocus: number;

  init: () => Promise<void>;
  refreshSessions: () => Promise<void>;
  setQuery: (q: string) => void;
  openSession: (id: string) => Promise<void>;
  createSession: (name: string, workspace: string) => Promise<boolean>;
  renameSession: (id: string, name: string) => Promise<void>;
  deleteSession: (s: Session) => Promise<void>;
  saveSettings: (s: AppSettings) => Promise<boolean>;
  saveSessionSettings: (s: Session["settings"]) => Promise<boolean>;
  setRightTab: (t: RightTab) => void;
  openSearch: () => void;
  ask: (d: DialogSpec) => Promise<DialogResult>;
  toast: (text: string, kind?: Toast["kind"]) => void;
  dismiss: (id: number) => void;
}

let toastId = 0;
let openSeq = 0;

export const useApp = create<AppStore>()((set, get) => ({
  ready: false,
  settings: null,
  sessions: [],
  query: "",
  session: null,
  available: true,
  opening: false,
  rightTab: "explorer",
  expanded: [],
  browserState: { urls: [], active: 0 },
  fs: { paths: [], git: false, tick: 0 },
  toasts: [],
  dialog: null,
  modal: null,
  searchFocus: 0,

  init: async () => {
    try {
      const [settings, sessions] = await Promise.all([api.settingsGet(), api.sessionList("")]);
      set({ settings, sessions, ready: true });
      if (sessions[0]) await get().openSession(sessions[0].id);
    } catch (e) {
      set({ ready: true });
      report(e);
    }
  },

  refreshSessions: async () => {
    const q = get().query;
    try {
      const sessions = await api.sessionList(q);
      if (get().query === q) set({ sessions });
    } catch (e) {
      report(e);
    }
  },

  setQuery: (query) => {
    set({ query });
    void get().refreshSessions();
  },

  openSession: async (id) => {
    if (get().session?.id === id) return;
    const seq = ++openSeq;
    await flushUiState();
    set({ opening: true });
    useAgent.getState().begin(id);
    let data: SessionData;
    try {
      data = await api.sessionOpen(id, (c) => {
        if (get().session?.id !== id) return;
        set((s) => ({ fs: { ...c, tick: s.fs.tick + 1 } }));
        void useEditor.getState().onDiskChange(c.paths);
      });
    } catch (e) {
      if (seq === openSeq) set({ opening: false });
      return report(e);
    }
    if (seq !== openSeq) return;
    const ui = data.session.ui_state;
    useEditor.getState().reset();
    useAgent.getState().load(data);
    set({
      session: data.session,
      available: data.available,
      rightTab: ui.right_tab ?? "explorer",
      expanded: ui.expanded ?? [],
      browserState: ui.browser ?? { urls: [], active: 0 },
      opening: false,
    });
    useBrowser.getState().load(ui.browser?.urls ?? [], ui.browser?.active ?? 0);
    if (data.available) await useEditor.getState().restore(ui);
  },

  createSession: async (name, workspace) => {
    try {
      const s = await api.sessionCreate(name, workspace);
      set({ query: "", modal: null });
      await get().refreshSessions();
      await get().openSession(s.id);
      return true;
    } catch (e) {
      report(e);
      return false;
    }
  },

  renameSession: async (id, name) => {
    try {
      await api.sessionRename(id, name);
      set((s) => (s.session?.id === id ? { session: { ...s.session, name: name.trim() } } : {}));
      await get().refreshSessions();
    } catch (e) {
      report(e);
    }
  },

  deleteSession: async (s) => {
    const ok = await get().ask({
      title: `Supprimer la session « ${s.name} » ?`,
      body: "La conversation, le journal et l'historique des modifications seront effacés définitivement. Les fichiers du projet ne sont pas touchés.",
      confirm: "Supprimer",
      danger: true,
    });
    if (!ok) return;
    try {
      const current = get().session?.id === s.id;
      if (current) {
        clearTimeout(uiTimer);
        useEditor.getState().reset();
        useAgent.getState().begin(null);
        useBrowser.getState().load([], 0);
        set({ session: null });
      }
      useTerminals.getState().closeSession(s.id);
      await api.sessionDelete(s.id);
      await get().refreshSessions();
      const next = get().sessions[0];
      if (current && next) await get().openSession(next.id);
    } catch (e) {
      report(e);
    }
  },

  saveSettings: async (settings) => {
    try {
      await api.settingsSave(settings);
      set({ settings });
      return true;
    } catch (e) {
      report(e);
      return false;
    }
  },

  saveSessionSettings: async (settings) => {
    const { session } = get();
    if (!session) return false;
    try {
      await api.sessionSaveSettings(session.id, settings);
      set((s) => (s.session?.id === session.id ? { session: { ...s.session, settings } } : {}));
      return true;
    } catch (e) {
      report(e);
      return false;
    }
  },

  setRightTab: (rightTab) => {
    set({ rightTab });
    saveUiState();
  },
  openSearch: () => {
    get().setRightTab("explorer");
    set((s) => ({ searchFocus: s.searchFocus + 1 }));
  },

  ask: (d) =>
    new Promise((resolve) => {
      get().dialog?.resolve(null);
      set({
        dialog: {
          ...d,
          resolve: (r) => {
            set({ dialog: null });
            resolve(r);
          },
        },
      });
    }),

  toast: (text, kind = "info") => {
    const id = ++toastId;
    set((s) => ({ toasts: [...s.toasts.filter((t) => t.text !== text).slice(-3), { id, kind, text }] }));
    setTimeout(() => get().dismiss(id), kind === "error" ? 9000 : 4000);
  },
  dismiss: (id) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })),
}));

/** Affiche une erreur venue de Rust. */
export function report(e: unknown) {
  const err = errorOf(e);
  if (err.kind !== "cancelled") useApp.getState().toast(err.message, "error");
}

/** Paramètres IA effectifs de la session ouverte. */
export function effectiveAi(s: Pick<AppStore, "settings" | "session">) {
  if (!s.settings) return null;
  const over = Object.fromEntries(Object.entries(s.session?.settings ?? {}).filter(([, v]) => v != null));
  return { ...s.settings.ai, ...over };
}

// --- Sauvegarde de l'état d'interface, regroupée ---

let uiTimer: ReturnType<typeof setTimeout> | undefined;
let uiPending = false;

export function saveUiState() {
  uiPending = true;
  clearTimeout(uiTimer);
  uiTimer = setTimeout(() => void flushUiState(), 600);
}

export async function flushUiState() {
  clearTimeout(uiTimer);
  const s = useApp.getState();
  if (!uiPending || !s.session) return;
  uiPending = false;
  const state: UiState = {
    ...useEditor.getState().snapshot(),
    right_tab: s.rightTab,
    expanded: s.expanded,
    browser: s.browserState,
    input: useAgent.getState().input,
  };
  try {
    await api.sessionSaveUi(s.session.id, state);
    useApp.setState((a) => ({
      sessions: a.sessions.map((x) => (x.id === s.session!.id ? { ...x, ui_state: state } : x)),
    }));
  } catch (e) {
    report(e);
  }
}

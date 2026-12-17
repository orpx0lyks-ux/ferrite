// Fichiers ouverts, modèles Monaco, sauvegarde et conflits avec le disque.

import { create } from "zustand";
import { api, errorOf } from "../services/ipc";
import { languageOf, monaco, uriOf } from "../services/monaco";
import { baseName, isWithin, rebase } from "../services/paths";
import type { ApprovalRequest, Draft, UiState } from "../types";
import { report, saveUiState, useApp } from "./app";

export interface FileTab {
  kind: "file";
  id: string;
  path: string;
  dirty: boolean;
  /** Écart avec le disque pendant que le fichier a des modifications non enregistrées. */
  conflict: null | "changed" | "deleted";
}
export interface DiffTab {
  kind: "diff";
  id: string;
  title: string;
  path: string;
  before: string;
  after: string;
  source: "approval" | "review" | "git" | "conflict";
  approval?: ApprovalRequest;
}
export interface TextTab {
  kind: "text";
  id: string;
  title: string;
  text: string;
  language: string;
}
export type Tab = FileTab | DiffTab | TextTab;

interface Doc {
  model: monaco.editor.ITextModel;
  hash: string;
  encoding: string;
  /** Version du modèle correspondant au disque. */
  saved: number;
  view: monaco.editor.ICodeEditorViewState | null;
  timer?: ReturnType<typeof setTimeout>;
}

interface EditorStore {
  tabs: Tab[];
  active: string | null;
  /** Position à révéler, avec un compteur pour rejouer une même demande. */
  reveal: { id: string; line: number; column: number; length: number; n: number } | null;

  openFile: (path: string, at?: { line: number; column: number; length?: number }) => Promise<void>;
  openDiff: (t: Omit<DiffTab, "kind">) => void;
  openText: (t: Omit<TextTab, "kind">) => void;
  openApproval: (r: ApprovalRequest) => void;
  openReview: (path: string) => Promise<void>;
  refreshReview: (path: string) => void;
  activate: (id: string) => void;
  /** Ferme sans poser de question. */
  close: (id: string) => void;
  requestClose: (id: string) => Promise<boolean>;
  move: (id: string, before: string | null) => void;
  save: (path: string, opts?: { force?: boolean; auto?: boolean }) => Promise<boolean>;
  saveAll: () => Promise<boolean>;
  offerSaveAll: () => Promise<boolean>;
  format: (path: string) => Promise<boolean>;
  reload: (path: string) => Promise<void>;
  compareWithDisk: (path: string) => Promise<void>;
  onDiskChange: (paths: string[]) => Promise<void>;
  onRenamed: (from: string, to: string) => Promise<void>;
  reset: () => void;
  snapshot: () => Pick<UiState, "open" | "active" | "views" | "drafts">;
  restore: (ui: Partial<UiState>) => Promise<void>;
}

/** Modèles Monaco, hors de React : ils portent l'historique d'annulation. */
export const docs = new Map<string, Doc>();

/** Onglets consultés, du plus ancien au plus récent. */
let recent: string[] = [];

const sessionId = () => useApp.getState().session?.id ?? null;
const isFile = (t: Tab): t is FileTab => t.kind === "file";

export const useEditor = create<EditorStore>()((set, get) => {
  const patch = (id: string, p: Partial<FileTab>) =>
    set((s) => ({ tabs: s.tabs.map((t) => (t.id === id && isFile(t) ? { ...t, ...p } : t)) }));

  /** Insère ou remplace un onglet, puis l'active. */
  const show = (tab: Tab) =>
    set((s) => {
      const i = s.tabs.findIndex((t) => t.id === tab.id);
      const at = s.tabs.findIndex((t) => t.id === s.active);
      const tabs = i >= 0 ? s.tabs.with(i, tab) : s.tabs.toSpliced(at + 1, 0, tab);
      return { tabs, active: tab.id };
    });

  const replaceText = (doc: Doc, text: string) => {
    // Passe par une édition pour conserver l'annulation et la position du curseur.
    doc.model.pushStackElement();
    doc.model.pushEditOperations([], [{ range: doc.model.getFullModelRange(), text }], () => null);
    doc.model.pushStackElement();
  };

  const load = async (path: string): Promise<Doc> => {
    const known = docs.get(path);
    if (known) return known;
    const session = sessionId();
    if (!session) throw new Error("Aucune session ouverte");
    const f = await api.read(session, path);
    if (sessionId() !== session) throw new Error("La session a changé pendant l'ouverture");
    const again = docs.get(path);
    if (again) return again;
    const uri = uriOf(session, path);
    const existing = monaco.editor.getModel(uri);
    if (existing) existing.setValue(f.content);
    const model = existing ?? monaco.editor.createModel(f.content, languageOf(path), uri);
    const doc: Doc = { model, hash: f.hash, encoding: f.encoding, saved: model.getAlternativeVersionId(), view: null };
    docs.set(path, doc);
    model.onDidChangeContent(() => {
      const d = docs.get(path);
      if (d !== doc) return;
      const dirty = model.getAlternativeVersionId() !== doc.saved;
      const tab = get().tabs.find((t) => t.id === path);
      if (tab && isFile(tab) && tab.dirty !== dirty) patch(path, { dirty, ...(dirty ? {} : { conflict: null }) });
      saveUiState();
      const st = useApp.getState().settings;
      clearTimeout(doc.timer);
      if (st?.auto_save && dirty) doc.timer = setTimeout(() => void get().save(path, { auto: true }), st.auto_save_delay_ms);
    });
    return doc;
  };

  const dispose = (path: string) => {
    const d = docs.get(path);
    if (!d) return;
    clearTimeout(d.timer);
    docs.delete(path);
    d.model.dispose();
  };

  return {
    tabs: [],
    active: null,
    reveal: null,

    openFile: async (path, at) => {
      try {
        await load(path);
      } catch (e) {
        return report(e);
      }
      const tab = get().tabs.find((t) => t.id === path);
      if (tab) set({ active: path });
      else show({ kind: "file", id: path, path, dirty: false, conflict: null });
      if (at) set((s) => ({ reveal: { length: 0, ...at, id: path, n: (s.reveal?.n ?? 0) + 1 } }));
      saveUiState();
    },

    openDiff: (t) => show({ kind: "diff", ...t }),
    openText: (t) => show({ kind: "text", ...t }),

    openApproval: (r) => {
      if (!r.path) return;
      get().openDiff({
        id: `approval:${r.id}`, title: `${baseName(r.path)} (proposition)`, path: r.path, before: r.before ?? "",
        after: r.after ?? "", source: "approval", approval: r,
      });
    },

    openReview: async (path) => {
      const session = sessionId();
      if (!session) return;
      try {
        const d = await api.changeDiff(session, path);
        get().openDiff({ id: `review:${path}`, title: `${baseName(path)} (modifications)`, path, ...d, source: "review" });
      } catch (e) {
        report(e);
      }
    },

    refreshReview: (path) => {
      const id = `review:${path}`;
      const session = sessionId();
      if (!session || !get().tabs.some((t) => t.id === id)) return;
      api.changeDiff(session, path).then(
        (d) => set((s) => ({ tabs: s.tabs.map((t) => (t.id === id && t.kind === "diff" ? { ...t, ...d } : t)) })),
        () => get().close(id),
      );
    },

    activate: (active) => {
      set({ active });
      saveUiState();
    },

    close: (id) => {
      const { tabs, active } = get();
      const i = tabs.findIndex((t) => t.id === id);
      if (i < 0) return;
      const rest = tabs.toSpliced(i, 1);
      // Revient à l'onglet consulté juste avant, sinon au voisin.
      const previous = recent.findLast((r) => rest.some((t) => t.id === r));
      set({ tabs: rest, active: active === id ? (previous ?? rest[Math.min(i, rest.length - 1)]?.id ?? null) : active });
      if (tabs[i].kind === "file") dispose(id);
      saveUiState();
    },

    requestClose: async (id) => {
      const tab = get().tabs.find((t) => t.id === id);
      if (tab && isFile(tab) && tab.dirty) {
        const r = await useApp.getState().ask({
          title: `Enregistrer ${baseName(tab.path)} avant de fermer ?`,
          body: "Les modifications non enregistrées seront perdues.",
          confirm: "Enregistrer",
          alt: "Ne pas enregistrer",
        });
        if (!r) return false;
        if (r !== "alt" && !(await get().save(id))) return false;
      }
      get().close(id);
      return true;
    },

    move: (id, before) => {
      set((s) => {
        const tab = s.tabs.find((t) => t.id === id);
        if (!tab || id === before) return s;
        const rest = s.tabs.filter((t) => t.id !== id);
        const at = before ? rest.findIndex((t) => t.id === before) : rest.length;
        return { tabs: rest.toSpliced(at < 0 ? rest.length : at, 0, tab) };
      });
      saveUiState();
    },

    save: async (path, opts = {}) => {
      const doc = docs.get(path);
      const session = sessionId();
      const tab = get().tabs.find((t) => t.id === path);
      if (!doc || !session || !tab || !isFile(tab)) return false;
      // La sauvegarde automatique ne tranche jamais un conflit à la place de l'utilisateur.
      if (opts.auto && tab.conflict) return false;
      clearTimeout(doc.timer);
      if (!opts.auto && useApp.getState().settings?.format_on_save) await get().format(path).catch(() => false);
      const version = doc.model.getAlternativeVersionId();
      try {
        const expected = opts.force ? null : doc.hash;
        doc.hash = await api.save(session, path, doc.model.getValue(), doc.encoding, expected);
        doc.saved = version;
        // L'utilisateur a pu continuer à taper pendant l'écriture.
        if (docs.get(path) === doc) {
          patch(path, { dirty: doc.model.getAlternativeVersionId() !== version, conflict: null });
        }
        saveUiState();
        return true;
      } catch (e) {
        const err = errorOf(e);
        if (err.kind !== "conflict") {
          report(e);
          return false;
        }
        patch(path, { conflict: err.message.includes("supprimé") ? "deleted" : "changed" });
        if (!opts.auto) useApp.getState().toast(err.message, "error");
        return false;
      }
    },

    saveAll: async () => {
      let ok = true;
      for (const t of get().tabs) if (isFile(t) && t.dirty) ok = (await get().save(t.path)) && ok;
      return ok;
    },

    offerSaveAll: async () => {
      const dirty = get().tabs.filter((t) => isFile(t) && t.dirty);
      if (!dirty.length) return true;
      const r = await useApp.getState().ask({
        title: "Enregistrer avant d'envoyer ?",
        body: `L'agent lit les fichiers sur le disque. Non enregistrés : ${dirty.map((t) => baseName(t.id)).join(", ")}`,
        confirm: "Tout enregistrer",
        alt: "Envoyer sans enregistrer",
      });
      if (!r) return false;
      if (r === "alt" || (await get().saveAll())) return true;
      const blocked = get().tabs.find((t) => isFile(t) && t.dirty);
      if (blocked) get().activate(blocked.id);
      useApp.getState().toast("Message non envoyé : un fichier n'a pas pu être enregistré", "error");
      return false;
    },

    format: async (path) => {
      const doc = docs.get(path);
      const session = sessionId();
      if (!doc || !session) return false;
      const lang = doc.model.getLanguageId();
      // Monaco sait formater les langages du web ; Rust s'occupe des autres.
      if (["typescript", "javascript", "json", "css", "scss", "less", "html"].includes(lang)) {
        const ed = monaco.editor.getEditors().find((e) => e.getModel() === doc.model);
        await ed?.getAction("editor.action.formatDocument")?.run();
        return !!ed;
      }
      const version = doc.model.getVersionId();
      const text = await api.format(session, path, doc.model.getValue());
      if (doc.model.isDisposed() || doc.model.getVersionId() !== version) return false;
      const eol = doc.model.getEOL();
      const next = text.replace(/\r?\n/g, eol);
      if (next !== doc.model.getValue()) {
        const ed = monaco.editor.getEditors().find((e) => e.getModel() === doc.model);
        const view = ed?.saveViewState();
        replaceText(doc, next);
        if (view) ed?.restoreViewState(view);
      }
      return true;
    },

    reload: async (path) => {
      const doc = docs.get(path);
      const session = sessionId();
      if (!doc || !session) return;
      try {
        const f = await api.read(session, path);
        if (docs.get(path) !== doc) return;
        const ed = monaco.editor.getEditors().find((e) => e.getModel() === doc.model);
        const view = ed?.saveViewState();
        replaceText(doc, f.content);
        if (view) ed?.restoreViewState(view);
        Object.assign(doc, { hash: f.hash, encoding: f.encoding, saved: doc.model.getAlternativeVersionId() });
        patch(path, { dirty: false, conflict: null });
        saveUiState();
      } catch (e) {
        report(e);
      }
    },

    compareWithDisk: async (path) => {
      const doc = docs.get(path);
      const session = sessionId();
      if (!doc || !session) return;
      try {
        const f = await api.read(session, path);
        get().openDiff({
          id: `conflict:${path}`, title: `${baseName(path)} (disque ↔ éditeur)`, path, before: f.content,
          after: doc.model.getValue(), source: "conflict",
        });
      } catch (e) {
        report(e);
      }
    },

    onDiskChange: async (paths) => {
      const session = sessionId();
      if (!session) return;
      for (const t of get().tabs.filter(isFile)) {
        // Un dossier renommé ou supprimé ne signale que lui-même.
        if (!paths.some((p) => isWithin(t.path, p))) continue;
        const doc = docs.get(t.path);
        if (!doc) continue;
        const f = await api.read(session, t.path).catch(() => null);
        if (docs.get(t.path) !== doc) continue;
        const now = get().tabs.find((x) => x.id === t.id);
        if (!now || !isFile(now)) continue;
        if (!f) patch(t.path, { conflict: "deleted" });
        else if (f.hash === doc.hash) {
          if (now.conflict === "deleted") patch(t.path, { conflict: null });
        } else if (now.dirty) patch(t.path, { conflict: "changed" });
        else await get().reload(t.path);
      }
    },

    onRenamed: async (from, to) => {
      for (const t of get().tabs.filter(isFile).filter((t) => isWithin(t.path, from))) {
        const old = docs.get(t.path);
        const path = rebase(t.path, from, to);
        const text = t.dirty ? old?.model.getValue() : undefined;
        const wasActive = get().active === t.id;
        try {
          const doc = await load(path);
          if (text !== undefined) replaceText(doc, text);
        } catch {
          continue;
        }
        set((s) => ({
          tabs: s.tabs.map((x) =>
            x.id === t.id ? { kind: "file", id: path, path, dirty: text !== undefined, conflict: null } : x,
          ),
          active: wasActive ? path : s.active,
        }));
        dispose(t.path);
      }
      saveUiState();
    },

    reset: () => {
      set({ tabs: [], active: null, reveal: null });
      for (const p of [...docs.keys()]) dispose(p);
      // Modèles chargés seulement pour l'aperçu des définitions.
      monaco.editor.getModels().filter((m) => m.uri.scheme === "ferrite").forEach((m) => m.dispose());
    },

    snapshot: () => {
      const files = get().tabs.filter(isFile);
      const drafts: Record<string, Draft> = {};
      const views: UiState["views"] = {};
      for (const t of files) {
        const d = docs.get(t.path);
        if (!d) continue;
        if (t.dirty) drafts[t.path] = { content: d.model.getValue(), hash: d.hash, encoding: d.encoding };
        const ed = monaco.editor.getEditors().find((e) => e.getModel() === d.model);
        const pos = ed?.getPosition() ?? d.view?.cursorState[0]?.position;
        if (pos) views[t.path] = { line: pos.lineNumber, column: pos.column };
      }
      const active = files.some((t) => t.id === get().active) ? get().active : (files[0]?.id ?? null);
      return { open: files.map((t) => t.path), active, drafts, views };
    },

    restore: async (ui) => {
      const session = sessionId();
      for (const path of ui.open ?? []) {
        const draft = ui.drafts?.[path];
        try {
          const doc = await load(path);
          if (sessionId() !== session) return;
          const tab: FileTab = { kind: "file", id: path, path, dirty: false, conflict: null };
          if (draft) {
            tab.dirty = true;
            tab.conflict = draft.hash === doc.hash ? null : "changed";
            doc.hash = draft.hash;
            replaceText(doc, draft.content);
          }
          const pos = ui.views?.[path];
          if (pos) {
            const position = { lineNumber: pos.line, column: pos.column };
            doc.view = {
              cursorState: [{ inSelectionMode: false, selectionStart: position, position }],
              viewState: { scrollLeft: 0, firstPosition: { lineNumber: Math.max(1, pos.line - 10), column: 1 }, firstPositionDeltaTop: 0 },
              contributionsState: {},
            };
          }
          set((s) => (s.tabs.some((t) => t.id === path) ? s : { tabs: [...s.tabs, tab] }));
        } catch {
          if (!draft) continue;
          // Fichier disparu, mais brouillon non enregistré : ne pas perdre le travail.
          get().openText({ id: `draft:${path}`, title: `${baseName(path)} (brouillon récupéré)`, text: draft.content, language: languageOf(path) });
        }
      }
      const active = ui.active && get().tabs.some((t) => t.id === ui.active) ? ui.active : (get().tabs[0]?.id ?? null);
      set({ active });
    },
  };
});

useEditor.subscribe((s, before) => {
  if (s.active && s.active !== before.active) recent = [...recent.filter((r) => r !== s.active).slice(-49), s.active];
});

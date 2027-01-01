// Conversation et activité de l'agent pour la session ouverte.

import { create } from "zustand";
import { api } from "../services/ipc";
import type {
  AgentEvent, ApprovalRequest, Change, Decision, Message, Operation, SessionData, ProcessInfo } from "../types";
import { report, saveUiState, useApp } from "./app";
import { useEditor } from "./editor";

interface AgentStore {
  sessionId: string | null;
  loaded: boolean;
  messages: Message[];
  operations: Operation[];
  changes: Change[];
  approvals: ApprovalRequest[];
  /** Sortie en direct des commandes en cours, par opération. */
  outputs: Record<string, string>;
  content: string;
  reasoning: string;
  activity: string;
  running: boolean;
  /** Instant (ms) du début du tour courant, pour afficher le temps écoulé. Null au repos. */
  startedAt: number | null;
  usage: { used: number; size: number; prompt: number } | null;
  /** Programmes lancés par l'agent dans cette session. */
  processes: ProcessInfo[];
  /** Identifiants des messages envoyés en plein tour, pas encore intégrés au fil du modèle. */
  pending: number[];
  input: string;
  /** Autres sessions où l'agent travaille ou attend une réponse. */
  background: Record<string, "running" | "waiting">;

  begin: (id: string | null) => void;
  load: (d: SessionData) => void;
  receive: (id: string, e: AgentEvent) => void;
  setInput: (t: string) => void;
  send: (text: string) => Promise<boolean>;
  /** Résume la conversation et repart du résumé (commande « /compact »). */
  compact: () => Promise<boolean>;
  /** Force une recherche web, exécutée avant la réponse du modèle (commande « /web »). */
  webSearch: (query: string) => Promise<boolean>;
  stop: () => Promise<void>;
  decide: (r: ApprovalRequest, d: Decision) => Promise<void>;
  review: (ids: string[], accept: boolean) => Promise<void>;
}

const empty = {
  loaded: false, messages: [], operations: [], changes: [], approvals: [], outputs: {}, content: "", reasoning: "",
  activity: "", running: false, startedAt: null as number | null, usage: null, processes: [] as ProcessInfo[], pending: [] as number[], input: "",
};

/** Événements reçus pendant le chargement de la session. */
let queued: AgentEvent[] = [];

/** Vrai quand le dernier compactage a été déclenché seul : à sa fin, relancer la tâche. */
let resumeAfterCompact = false;

const upsert = <T extends { id: string | number }>(list: T[], item: T): T[] => {
  const i = list.findIndex((x) => x.id === item.id);
  return i < 0 ? [...list, item] : list.with(i, item);
};

/** Au-delà de ce taux de remplissage, on compacte seul en fin de tour. On mesure l'ENTRÉE
 *  (jetons du prompt) seule, pas entrée+sortie : l'entrée est plafonnée sous le contexte, donc
 *  le total ne monte jamais jusqu'à 0,98 et le seuil resterait inatteignable. Même seuil que la
 *  boucle de l'agent, qui compacte aussi d'elle-même en plein tour. */
const AUTO_COMPACT_AT = 0.8;

/** Compacte automatiquement quand le contexte est presque plein, après une réponse réussie. */
function autoCompact(store: AgentStore) {
  const { usage, running, messages, compact } = store;
  if (!usage || running || usage.size === 0) return;
  if (usage.prompt / usage.size < AUTO_COMPACT_AT) return;
  // Assez d'échanges pour qu'un résumé ait du sens (le backend refuse en deçà).
  if (messages.filter((m) => m.role === "user" || m.role === "assistant").length < 3) return;
  // Compactage déclenché seul : une fois terminé, reprendre la tâche automatiquement.
  resumeAfterCompact = true;
  void compact();
}

export const useAgent = create<AgentStore>()((set, get) => ({
  sessionId: null,
  background: {},
  ...empty,

  begin: (sessionId) => {
    queued = [];
    resumeAfterCompact = false;
    set((s) => {
      const background = { ...s.background };
      // La session quittée continue de travailler en arrière-plan.
      if (s.sessionId && s.running) background[s.sessionId] = s.approvals.length ? "waiting" : "running";
      if (sessionId) delete background[sessionId];
      return { ...empty, sessionId, background };
    });
  },

  load: (d) => {
    const { agent } = d;
    set({
      loaded: true,
      messages: d.messages,
      operations: d.operations,
      changes: d.changes,
      processes: d.processes ?? [],
      approvals: agent.approvals,
      content: agent.content,
      reasoning: agent.reasoning,
      activity: agent.activity,
      running: agent.running,
      // Le backend ne transmet pas l'instant de début : à la réouverture d'un tour en cours,
      // on repart de maintenant (approximation) pour que le chrono tourne quand même.
      startedAt: agent.running ? Date.now() : null,
      pending: agent.pending ?? [],
      input: d.session.ui_state.input ?? "",
    });
    const missed = queued.filter((e) => e.type !== "delta");
    queued = [];
    missed.forEach((e) => get().receive(d.session.id, e));
  },

  receive: (id, e) => {
    const s = get();
    if (id !== s.sessionId) {
      const state = e.type === "approval" ? "waiting" : e.type === "finished" ? null : "running";
      // Seuls les événements marquants comptent : les fragments sont trop nombreux.
      if (["approval", "approval_resolved", "finished", "message"].includes(e.type) && s.background[id] !== state) {
        set(({ background: { [id]: _, ...rest } }) => ({ background: state ? { ...rest, [id]: state } : rest }));
      }
      if (e.type === "finished") void useApp.getState().refreshSessions();
      return;
    }
    if (!s.loaded) {
      queued.push(e);
      return;
    }
    switch (e.type) {
      case "message":
        set({
          messages: upsert(s.messages, e.message),
          ...(e.message.role === "assistant" ? { content: "", reasoning: "" } : {}),
          ...(e.message.role === "user" ? { running: true } : {}),
          // Début d'un tour depuis le repos : démarrer le chrono.
          ...(e.message.role === "user" && !s.running ? { startedAt: Date.now() } : {}),
        });
        break;
      case "delta":
        set({ content: s.content + e.content, reasoning: s.reasoning + e.reasoning });
        break;
      case "activity":
        set({ activity: e.label });
        break;
      case "operation": {
        const { [e.operation.id]: _, ...outputs } = s.outputs;
        const finished = e.operation.finished_at !== null;
        set({ operations: upsert(s.operations, e.operation), ...(finished ? { outputs } : {}) });
        break;
      }
      case "operation_output":
        set({ outputs: { ...s.outputs, [e.id]: ((s.outputs[e.id] ?? "") + e.chunk).slice(-20000) } });
        break;
      case "approval":
        set({ approvals: upsert(s.approvals, e.request) });
        if (e.request.kind === "edit") useEditor.getState().openApproval(e.request);
        break;
      case "approval_resolved":
        set({ approvals: s.approvals.filter((a) => a.id !== e.id) });
        useEditor.getState().close(`approval:${e.id}`);
        break;
      case "change":
        set({ changes: upsert(s.changes, e.change) });
        useEditor.getState().refreshReview(e.change.path);
        break;
      case "processes":
        set({ processes: e.list });
        break;
      case "usage":
        set({ usage: { used: e.prompt_tokens + e.completion_tokens, prompt: e.prompt_tokens, size: e.context_size } });
        break;
      case "pending":
        set({ pending: e.ids });
        break;
      case "finished":
        set({ running: false, startedAt: null, activity: "", content: "", reasoning: "", approvals: [], outputs: {}, pending: [] });
        void useApp.getState().refreshSessions();
        if (e.status === "done") {
          if (resumeAfterCompact) {
            // Le compactage automatique vient de finir : relancer la tâche en cours.
            resumeAfterCompact = false;
            void get().send("Continue la tâche en cours.");
          } else {
            // Contexte presque plein après une réponse réussie : compacter sans attendre.
            autoCompact(get());
          }
        } else {
          // Compactage échoué ou interrompu : ne pas relancer ensuite par erreur.
          resumeAfterCompact = false;
        }
        break;
    }
  },

  setInput: (input) => {
    set({ input });
    saveUiState();
  },

  send: async (text) => {
    const { sessionId } = get();
    if (!sessionId || !text.trim()) return false;
    // Bloque un double envoi pendant l'éventuelle question ci-dessous.
    if (useApp.getState().dialog) return false;
    // Commande « /compact » : résumer la conversation au lieu d'envoyer un message.
    if (text.trim() === "/compact") return get().compact();
    // Commande « /web <requête> » : forcer une recherche web.
    const web = text.trim().match(/^\/web\s+(\S[\s\S]*)$/i);
    if (web) return get().webSearch(web[1].trim());
    // L'agent lit les fichiers sur le disque : lui transmettre l'état visible dans l'éditeur.
    if (!(await useEditor.getState().offerSaveAll())) return false;
    if (get().sessionId !== sessionId) return false;
    // En plein tour, le message part en file côté backend et sera intégré à la prochaine
    // étape : l'état « en cours » ne change pas. Au repos, on passe « au travail » aussitôt.
    const busy = get().running;
    if (!busy) set({ running: true, activity: "Envoi…", startedAt: Date.now() });
    try {
      await api.send(sessionId, text);
      get().setInput("");
      void useApp.getState().refreshSessions();
      return true;
    } catch (e) {
      if (!busy) set({ running: false, activity: "" });
      report(e);
      return false;
    }
  },

  compact: async () => {
    const { sessionId, running } = get();
    if (!sessionId || running) return false;
    if (useApp.getState().dialog) return false;
    set({ running: true, activity: "Compactage…", startedAt: Date.now() });
    try {
      await api.compact(sessionId);
      get().setInput("");
      void useApp.getState().refreshSessions();
      return true;
    } catch (e) {
      set({ running: false, activity: "" });
      report(e);
      return false;
    }
  },

  webSearch: async (query) => {
    const { sessionId } = get();
    if (!sessionId || !query.trim()) return false;
    if (useApp.getState().dialog) return false;
    // Au repos, on passe « au travail » aussitôt ; en plein tour, la recherche est mise en file.
    const busy = get().running;
    if (!busy) set({ running: true, activity: "Recherche web…", startedAt: Date.now() });
    try {
      await api.webSearch(sessionId, query);
      get().setInput("");
      void useApp.getState().refreshSessions();
      return true;
    } catch (e) {
      if (!busy) set({ running: false, activity: "", startedAt: null });
      report(e);
      return false;
    }
  },

  stop: async () => {
    const { sessionId } = get();
    if (!sessionId) return;
    set({ activity: "Arrêt en cours…" });
    await api.stop(sessionId).catch(report);
  },

  decide: async (r, d) => {
    await api.decide(r.id, d).catch(report);
    // « Toujours autoriser ce dossier » enregistre le dossier côté Rust : relire les réglages
    // pour qu'un enregistrement ultérieur des paramètres ne l'efface pas.
    if (d.decision === "approve_always" && r.folders?.length) {
      setTimeout(() => void api.settingsGet().then((settings) => useApp.setState({ settings })), 800);
    }
  },

  review: async (ids, accept) => {
    const { sessionId, changes } = get();
    if (!sessionId) return;
    const paths = new Set(changes.filter((c) => ids.includes(c.id)).map((c) => c.path));
    try {
      const updated = await api.changeReview(sessionId, ids, accept);
      if (get().sessionId === sessionId) set({ changes: updated });
    } catch (e) {
      report(e);
    }
    paths.forEach((p) => useEditor.getState().refreshReview(p));
  },
}));

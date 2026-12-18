// Application des événements de l'agent à l'état d'une session.
// Utilisé à l'identique par l'extension et par la vue, pour qu'elles restent d'accord.

import type { AgentEvent, SessionData } from "./types";

function upsert<T extends { id: string }>(list: T[], item: T): T[] {
  const i = list.findIndex((x) => x.id === item.id);
  if (i < 0) return [...list, item];
  const copy = list.slice();
  copy[i] = item;
  return copy;
}

export function applyEvent(d: SessionData, e: AgentEvent): SessionData {
  const agent = d.agent;
  switch (e.type) {
    case "message":
      return {
        ...d,
        messages: d.messages.some((m) => m.id === e.message.id) ? d.messages : [...d.messages, e.message],
        // Le texte en cours de génération est désormais enregistré.
        agent: e.message.role === "assistant" ? { ...agent, content: "", reasoning: "" } : agent,
      };
    case "delta":
      return { ...d, agent: { ...agent, content: agent.content + e.content, reasoning: agent.reasoning + e.reasoning } };
    case "activity":
      return { ...d, agent: { ...agent, activity: e.label } };
    case "operation":
      return { ...d, operations: upsert(d.operations, e.operation) };
    case "operation_output":
      return d;
    case "approval":
      return {
        ...d,
        agent: { ...agent, approvals: [...agent.approvals.filter((a) => a.id !== e.request.id), e.request] },
      };
    case "approval_resolved":
      return { ...d, agent: { ...agent, approvals: agent.approvals.filter((a) => a.id !== e.id) } };
    case "change":
      return { ...d, changes: upsert(d.changes, e.change) };
    case "usage":
      return d;
    case "processes":
      return { ...d, processes: e.list };
    case "finished":
      return {
        ...d,
        session: { ...d.session, status: e.status as SessionData["session"]["status"] },
        agent: { running: false, content: "", reasoning: "", activity: "", approvals: [] },
      };
  }
}

/** Modifications appliquées par l'agent et pas encore acceptées ni annulées, une par fichier. */
export function pendingChanges(d: SessionData) {
  const applied = d.changes.filter((c) => c.status === "applied");
  const byPath = new Map<string, { path: string; ids: string[]; kind: string }>();
  for (const c of applied) {
    const p = byPath.get(c.path) ?? { path: c.path, ids: [], kind: c.kind };
    p.ids.push(c.id);
    byPath.set(c.path, p);
  }
  return [...byPath.values()];
}

import { Pencil, Plus, Search, Settings, Trash2 } from "lucide-react";
import { useAgent } from "../../stores/agent";
import { useApp } from "../../stores/app";
import type { Session } from "../../types";
import { Logo } from "./Logo";
import { UpdateNotice } from "./UpdateNotice";

const DAY = 86_400_000;

function period(t: number): string {
  const today = new Date().setHours(0, 0, 0, 0);
  if (t >= today) return "Aujourd'hui";
  if (t >= today - DAY) return "Hier";
  if (t >= today - 7 * DAY) return "7 derniers jours";
  return "Plus ancien";
}

const STATUS: Record<string, string> = {
  running: "En cours", waiting: "Attend votre réponse", interrupted: "Interrompue", error: "Erreur", done: "", idle: "",
};

function Item({ s }: { s: Session }) {
  const { session, openSession, renameSession, deleteSession, ask } = useApp();
  const current = session?.id === s.id;
  const { running, approvals, background } = useAgent();
  const live = current ? (approvals.length ? "waiting" : running ? "running" : null) : background[s.id];
  const status = live ?? (s.status === "running" ? "idle" : s.status);
  const rename = async () => {
    const r = await ask({ title: "Renommer la session", confirm: "Renommer", input: { value: s.name } });
    if (r && r !== "alt") await renameSession(s.id, r.text);
  };
  return (
    <div
      className={`session ${current ? "active" : ""}`} role="button" tabIndex={0} title={s.workspace}
      onClick={() => void openSession(s.id)}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget) return;
        if (e.key === "Enter") void openSession(s.id);
        if (e.key === "F2") void rename();
        if (e.key === "Delete") void deleteSession(s);
      }}
    >
      <div className="session-text">
        <span className="session-name">{s.name}</span>
        <span className="session-sub">{STATUS[status] || s.workspace.split("\\").pop()}</span>
      </div>
      {STATUS[status] && <i className={`dot ${status}`} title={STATUS[status]} />}
      <div className="session-actions" onClick={(e) => e.stopPropagation()}>
        <button className="icon" title="Renommer" onClick={() => void rename()}><Pencil size={13} /></button>
        <button className="icon" title="Supprimer" onClick={() => void deleteSession(s)}><Trash2 size={13} /></button>
      </div>
    </div>
  );
}

export function Sidebar() {
  const { sessions, query, setQuery } = useApp();
  const groups = Map.groupBy(sessions, (s) => period(s.last_activity));
  return (
    <nav className="sidebar">
      <div className="brand"><Logo size={22} /> Ferrite</div>
      <button className="btn new-session" title="Ctrl+N" onClick={() => useApp.setState({ modal: "new-session" })}>
        <Plus size={15} /> Nouvelle session
      </button>
      <label className="search">
        <Search size={14} />
        <input placeholder="Rechercher une session" value={query} onChange={(e) => setQuery(e.target.value)} />
      </label>
      <div className="sessions">
        {[...groups].map(([name, list]) => (
          <section key={name}>
            <h3>{name}</h3>
            {list.map((s) => <Item key={s.id} s={s} />)}
          </section>
        ))}
        {!sessions.length && <p className="empty">{query ? "Aucune session trouvée" : "Aucune session"}</p>}
      </div>
      <UpdateNotice />
      <button className="sidebar-footer" onClick={() => useApp.setState({ modal: "settings" })}>
        <Settings size={15} /> Paramètres
      </button>
    </nav>
  );
}

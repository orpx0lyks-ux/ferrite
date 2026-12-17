import { Check, GitBranch, Minus, Plus, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { api, errorOf } from "../../services/ipc";
import { baseName, dirName } from "../../services/paths";
import { report, useApp } from "../../stores/app";
import { useEditor } from "../../stores/editor";
import type { Commit, GitFile, GitStatus } from "../../types";

const LABEL: Record<string, string> = {
  M: "Modifié", A: "Ajouté", D: "Supprimé", R: "Renommé", C: "Copié", U: "Conflit", T: "Type modifié", "?": "Nouveau",
};

export function Git() {
  const session = useApp((s) => s.session!.id);
  const fs = useApp((s) => s.fs);
  const toast = useApp((s) => s.toast);
  const { openDiff, openText } = useEditor();
  const [status, setStatus] = useState<GitStatus | null>(null);
  const [log, setLog] = useState<Commit[]>([]);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const [identity, setIdentity] = useState<{ name: string; email: string } | null>(null);
  const [busy, setBusy] = useState(false);

  const refresh = useCallback(async () => {
    try {
      const [s, l] = await Promise.all([api.gitStatus(session), api.gitLog(session)]);
      setStatus(s);
      setLog(l);
      setError("");
    } catch (e) {
      setError(errorOf(e).message);
    }
  }, [session]);
  useEffect(() => {
    const t = setTimeout(() => void refresh(), 120);
    return () => clearTimeout(t);
  }, [refresh, fs.tick]);

  const run = async (f: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await f();
      return true;
    } catch (e) {
      if (errorOf(e).message.startsWith("Identité Git absente")) setIdentity({ name: "", email: "" });
      report(e);
      return false;
    } finally {
      setBusy(false);
      await refresh();
    }
  };
  const diff = async (f: GitFile) => {
    try {
      const d = await api.gitFileDiff(session, f.path, f.old_path);
      openDiff({ id: `git:${f.path}`, title: `${baseName(f.path)} (Git)`, path: f.path, ...d, source: "git" });
    } catch (e) {
      report(e);
    }
  };
  const show = async (c: Commit) => {
    try {
      const text = await api.gitShow(session, c.hash);
      openText({ id: `commit:${c.hash}`, title: `${c.hash} ${c.subject}`, text, language: "diff" });
    } catch (e) {
      report(e);
    }
  };
  const commit = async () => {
    if (await run(() => api.gitCommit(session, message))) {
      setMessage("");
      toast("Commit créé");
    }
  };

  if (error) return <p className="empty error-text">{error}</p>;
  if (!status) return null;
  if (!status.is_repo) {
    return (
      <div className="empty">
        <p>Ce dossier n'est pas un dépôt Git.</p>
        <button className="btn primary" onClick={() => void run(() => api.gitInit(session))}>Initialiser un dépôt</button>
      </div>
    );
  }
  const staged = status.files.filter((f) => f.index !== " " && f.index !== "?");
  const changed = status.files.filter((f) => f.worktree !== " ");
  const section = (title: string, files: GitFile[], stage: boolean) =>
    files.length > 0 && (
      <section>
        <h3>
          <span className="grow">{title} ({files.length})</span>
          <button className="icon" disabled={busy} title={stage ? "Tout indexer" : "Tout désindexer"} onClick={() => void run(() => api.gitStage(session, ["."], stage))}>
            {stage ? <Plus size={14} /> : <Minus size={14} />}
          </button>
        </h3>
        {files.map((f) => {
          const code = stage ? f.worktree : f.index;
          const letter = code === "?" ? "N" : code;
          return (
            <div key={f.path} className="list-row" role="button" tabIndex={0} title={f.path} onClick={() => void diff(f)} onKeyDown={(e) => e.key === "Enter" && void diff(f)}>
              <b className={`git-code g${letter}`} title={LABEL[code]}>{letter}</b>
              <span className="grow ellipsis">{baseName(f.path)} <small>{dirName(f.path)}</small></span>
              <button
                className="icon" disabled={busy} title={stage ? "Indexer" : "Désindexer"}
                onClick={(e) => {
                  e.stopPropagation();
                  // Un renommage touche deux chemins.
                  void run(() => api.gitStage(session, f.old_path ? [f.path, f.old_path] : [f.path], stage));
                }}
              >
                {stage ? <Plus size={13} /> : <Minus size={13} />}
              </button>
            </div>
          );
        })}
      </section>
    );

  return (
    <div className="pane git">
      <div className="toolbar">
        <GitBranch size={14} />
        <span className="grow ellipsis strong" title="Branche actuelle">{status.branch}</span>
        <button className="icon" title="Actualiser" onClick={() => void refresh()}><RefreshCw size={14} /></button>
      </div>
      <div className="scroll">
        <div className="commit-box">
          <textarea
            rows={3} placeholder="Message de commit" value={message} onChange={(e) => setMessage(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && e.ctrlKey && staged.length && message.trim()) void commit();
            }}
          />
          {identity && (
            <form
              className="identity"
              onSubmit={async (e) => {
                e.preventDefault();
                if (await run(() => api.gitIdentity(session, identity.name, identity.email))) {
                  setIdentity(null);
                  toast("Identité enregistrée pour ce dépôt");
                }
              }}
            >
              <p>Git a besoin d'une identité pour signer les commits de ce dépôt.</p>
              <input placeholder="Nom" value={identity.name} onChange={(e) => setIdentity({ ...identity, name: e.target.value })} />
              <input placeholder="Adresse e-mail" value={identity.email} onChange={(e) => setIdentity({ ...identity, email: e.target.value })} />
              <button className="btn" disabled={!identity.name.trim() || !identity.email.includes("@")}>Enregistrer l'identité</button>
            </form>
          )}
          <button
            className="btn primary" disabled={busy || !staged.length || !message.trim()} onClick={() => void commit()}
            title={staged.length ? "Ctrl+Entrée" : "Indexer d'abord des fichiers"}
          >
            <Check size={14} /> Valider {staged.length > 0 && `${staged.length} fichier${staged.length > 1 ? "s" : ""}`}
          </button>
        </div>
        {section("Indexés", staged, false)}
        {section("Modifiés", changed, true)}
        {!status.files.length && <p className="empty">Aucune modification</p>}
        <section>
          <h3><span className="grow">Historique</span></h3>
          {log.map((c) => (
            <button key={c.hash} className="commit" onClick={() => void show(c)}>
              <span className="ellipsis">{c.subject}</span>
              <small>{c.hash} · {c.author} · {new Date(c.date * 1000).toLocaleDateString("fr-FR")}</small>
            </button>
          ))}
          {!log.length && <p className="empty">Aucun commit</p>}
        </section>
      </div>
    </div>
  );
}

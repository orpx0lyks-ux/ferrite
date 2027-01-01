import { ArrowDown, ArrowUp, Eye, Pencil, Square } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useAgent } from "../../stores/agent";
import { effectiveAi, useApp } from "../../stores/app";
import type { CatalogModel, PermissionMode } from "../../types";
import { api } from "../../services/ipc";
import { Markdown } from "../common/Markdown";
import { Approval } from "./Approval";
import { ChangesBar } from "./ChangesBar";
import { ProcessesBar } from "./ProcessesBar";
import { MessageView, Reasoning } from "./MessageView";
import { PATH_DRAG, TAB_DRAG, insertAt, mention } from "../../services/pathDrag";
import { useEditor } from "../../stores/editor";

export function Chat() {
  const { messages, operations, content, reasoning, activity, running, startedAt, approvals, loaded } = useAgent();
  const scroller = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const [pinned, setPinned] = useState(true);
  const following = useRef(true);
  const lastTop = useRef(0);
  const follow = (on: boolean) => {
    following.current = on;
    setPinned(on);
  };
  const byMessage = useMemo(() => Map.groupBy(operations, (o) => o.message_id), [operations]);
  const visible = messages.filter((m) => m.role !== "tool");

  // Suit la conversation, sauf si l'utilisateur est remonté lire plus haut.
  const toEnd = () => {
    const el = scroller.current;
    if (el && following.current) el.scrollTop = el.scrollHeight;
  };
  useLayoutEffect(toEnd);
  useEffect(() => {
    // Ouvrir un fichier rétrécit le chat : sa hauteur change sans nouveau rendu.
    const observer = new ResizeObserver(toEnd);
    observer.observe(scroller.current!);
    observer.observe(inner.current!);
    return () => observer.disconnect();
  }, []);
  // Une demande d'autorisation ou un message envoyé doit toujours être visible.
  const lastUser = visible.findLast((m) => m.role === "user")?.id;
  useLayoutEffect(() => {
    follow(true);
    toEnd();
  }, [approvals.length, lastUser]);

  return (
    <div className="chat">
      <div
        className="messages" ref={scroller}
        onScroll={(e) => {
          const el = e.currentTarget;
          const up = el.scrollTop < lastTop.current - 1;
          lastTop.current = el.scrollTop;
          if (el.scrollHeight - el.scrollTop - el.clientHeight < 60) follow(true);
          // Un simple redimensionnement ne doit pas interrompre le suivi.
          else if (up) follow(false);
        }}
      >
        <div className="messages-inner" ref={inner}>
          {loaded && !visible.length && !running && (
            <div className="chat-empty">
              <h2>Que voulez-vous faire sur ce projet ?</h2>
              <p>L'agent lit, modifie, compile et teste le code de ce dossier. Vous gardez la main sur chaque action sensible.</p>
            </div>
          )}
          {visible.map((m) => <MessageView key={m.id} message={m} operations={byMessage.get(m.id)} />)}
          {(content || reasoning) && (
            <div className="message assistant">
              {reasoning && <Reasoning text={reasoning} live={!content} />}
              {content && <Markdown text={content} />}
            </div>
          )}
          {approvals.map((a) => <Approval key={a.id} request={a} />)}
          {running && !approvals.length && <ActivityTimer activity={activity} startedAt={startedAt} />}
        </div>
        {!pinned && (
          <button className="to-bottom icon" title="Aller en bas" onClick={() => follow(true)}><ArrowDown size={16} /></button>
        )}
      </div>
      <ProcessesBar />
      <ChangesBar />
      <Composer />
    </div>
  );
}

/** Libellé d'activité suivi du temps écoulé depuis le début du tour, rafraîchi chaque seconde. */
function ActivityTimer({ activity, startedAt }: { activity: string; startedAt: number | null }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    setNow(Date.now());
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [startedAt]);
  const secs = startedAt === null ? 0 : Math.max(0, Math.floor((now - startedAt) / 1000));
  return (
    <div className="activity">
      <i className="pulse" /> {activity || "Au travail…"}
      {startedAt !== null && <span className="elapsed">{formatElapsed(secs)}</span>}
    </div>
  );
}

function formatElapsed(secs: number): string {
  if (secs < 60) return `${secs}s`;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  if (m < 60) return `${m}min ${s}s`;
  return `${Math.floor(m / 60)}h ${m % 60}min`;
}

function Composer() {
  const { input, setInput, send, compact, stop, running, usage } = useAgent();
  const app = useApp();
  const ai = effectiveAi(app);
  const [preview, setPreview] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 260)}px`;
  }, [input, preview]);
  const submit = () => {
    setPreview(false);
    void send(input);
  };
  const percent = usage ? Math.min(100, Math.round((usage.used / usage.size) * 100)) : 0;
  // Dépôt d'un fichier ou d'un dossier de l'explorateur, ou d'un onglet de l'éditeur.
  const [over, setOver] = useState(false);
  const accepts = (e: React.DragEvent) =>
    app.available && (e.dataTransfer.types.includes(PATH_DRAG) || e.dataTransfer.types.includes(TAB_DRAG));
  const dropped = (e: React.DragEvent): string | null => {
    const raw = e.dataTransfer.getData(PATH_DRAG);
    if (raw) {
      const { path, isDir } = JSON.parse(raw) as { path: string; isDir: boolean };
      return mention(path, isDir);
    }
    const tab = useEditor.getState().tabs.find((t) => t.id === e.dataTransfer.getData(TAB_DRAG));
    return tab?.kind === "file" ? mention(tab.path, false) : null;
  };
  const onDrop = (e: React.DragEvent) => {
    setOver(false);
    if (!accepts(e)) return;
    e.preventDefault();
    e.stopPropagation();
    const text = dropped(e);
    if (!text) return;
    setPreview(false);
    const el = area.current;
    const current = useAgent.getState().input;
    const start = el && document.activeElement === el ? el.selectionStart : current.length;
    const end = el && document.activeElement === el ? el.selectionEnd : current.length;
    const next = insertAt(current, start, end, text);
    setInput(next.value);
    requestAnimationFrame(() => {
      area.current?.focus();
      area.current?.setSelectionRange(next.caret, next.caret);
    });
  };
  return (
    <div
      className={`composer ${over ? "drop-target" : ""}`}
      onDragOver={(e) => {
        if (!accepts(e)) return;
        e.preventDefault();
        e.dataTransfer.dropEffect = "copy";
        setOver(true);
      }}
      onDragLeave={(e) => !e.currentTarget.contains(e.relatedTarget as Node | null) && setOver(false)}
      onDrop={onDrop}
    >
      {preview ? (
        <div className="composer-preview"><Markdown text={input || "*Rien à afficher*"} /></div>
      ) : (
        <textarea
          ref={area} rows={2} value={input} disabled={!app.available} aria-label="Message à l'agent"
          placeholder={app.available ? "Décrire une tâche (Markdown accepté). Maj+Entrée : nouvelle ligne · /web pour chercher sur le web" : "Dossier du projet introuvable"}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              submit();
            }
          }}
        />
      )}
      <div className="composer-bar">
        <select
          title="Autorisations de l'agent pour cette session" value={ai?.permission_mode} disabled={running}
          onChange={(e) => void app.saveSessionSettings({ ...app.session!.settings, permission_mode: e.target.value as PermissionMode })}
        >
          <option value="ask">Tout valider</option>
          <option value="auto_edit">Modifications automatiques</option>
          <option value="auto">Automatique (sauf risques)</option>
        </select>
        <button className="icon" title={preview ? "Modifier" : "Aperçu Markdown"} aria-pressed={preview} onClick={() => setPreview(!preview)}>
          {preview ? <Pencil size={14} /> : <Eye size={15} />}
        </button>
        <span className="grow" />
        <ModelPicker model={ai?.model ?? ""} disabled={running} />
        {usage && (
          <button
            type="button"
            className={`usage ${percent > 80 ? "high" : ""}`}
            disabled={running}
            title={`Contexte : ${usage.used.toLocaleString("fr-FR")} jetons sur ${usage.size.toLocaleString("fr-FR")}. Cliquer pour compacter la conversation (/compact).`}
            onClick={() => void compact()}
          >
            {percent} %
          </button>
        )}
        {running && (
          <button className="send stop" title="Arrêter" onClick={() => void stop()}><Square size={13} fill="currentColor" /></button>
        )}
        {(!running || input.trim()) && (
          <button
            className="send"
            title={running ? "Envoyer : pris en compte à la prochaine étape (Entrée)" : "Envoyer (Entrée)"}
            disabled={!input.trim() || !app.available}
            onClick={submit}
          >
            <ArrowUp size={16} />
          </button>
        )}
      </div>
    </div>
  );
}

/** Modèle de cette conversation : un autre modèle du catalogue est chargé au prochain message. */
function ModelPicker({ model, disabled }: { model: string; disabled: boolean }) {
  const [catalog, setCatalog] = useState<CatalogModel[]>([]);
  const modal = useApp((s) => s.modal);
  useEffect(() => {
    if (modal) return;
    void api.modelCatalog().then(setCatalog).catch(() => setCatalog([]));
  }, [modal]);
  const known = catalog.some((m) => m.id.toLowerCase() === model.toLowerCase());
  const choose = (id: string) => {
    const app = useApp.getState();
    const m = catalog.find((c) => c.id === id);
    if (!m || !app.session) return;
    // Réglages recommandés pour ce modèle, propres à cette conversation.
    void app.saveSessionSettings({
      ...app.session.settings, model: m.id, temperature: m.temperature, top_p: m.top_p, context_size: m.context_size,
    });
  };
  const ai = effectiveAi(useApp.getState());
  return (
    <select
      className="model-picker" value={known ? catalog.find((m) => m.id.toLowerCase() === model.toLowerCase())!.id : model}
      disabled={disabled} title={`Modèle de cette conversation\n${ai?.base_url ?? ""}`}
      onChange={(e) => choose(e.target.value)}
    >
      {!known && <option value={model}>{model}</option>}
      {catalog.map((m) => (
        <option key={m.id} value={m.id} disabled={!m.path}>
          {m.label}{m.path ? "" : " (à télécharger)"}
        </option>
      ))}
    </select>
  );
}

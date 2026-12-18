import { ArrowDown, ArrowUp, Eye, Pencil, Square } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useAgent } from "../../stores/agent";
import { effectiveAi, useApp } from "../../stores/app";
import type { PermissionMode } from "../../types";
import { Markdown } from "../common/Markdown";
import { Approval } from "./Approval";
import { ChangesBar } from "./ChangesBar";
import { ProcessesBar } from "./ProcessesBar";
import { MessageView, Reasoning } from "./MessageView";

export function Chat() {
  const { messages, operations, content, reasoning, activity, running, approvals, loaded } = useAgent();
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
          {running && !approvals.length && <div className="activity"><i className="pulse" /> {activity || "Au travail…"}</div>}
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

function Composer() {
  const { input, setInput, send, stop, running, usage } = useAgent();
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
  return (
    <div className="composer">
      {preview ? (
        <div className="composer-preview"><Markdown text={input || "*Rien à afficher*"} /></div>
      ) : (
        <textarea
          ref={area} rows={2} value={input} disabled={!app.available} aria-label="Message à l'agent"
          placeholder={app.available ? "Décrire une tâche (Markdown accepté). Maj+Entrée : nouvelle ligne" : "Dossier du projet introuvable"}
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
        <span className="grow model ellipsis" title={`${ai?.model}\n${ai?.base_url}`}>{ai?.model}</span>
        {usage && (
          <span className={`usage ${percent > 80 ? "high" : ""}`} title={`Contexte : ${usage.used.toLocaleString("fr-FR")} jetons sur ${usage.size.toLocaleString("fr-FR")}`}>
            {percent} %
          </span>
        )}
        {running ? (
          <button className="send stop" title="Arrêter" onClick={() => void stop()}><Square size={13} fill="currentColor" /></button>
        ) : (
          <button className="send" title="Envoyer (Entrée)" disabled={!input.trim() || !app.available} onClick={submit}><ArrowUp size={16} /></button>
        )}
      </div>
    </div>
  );
}

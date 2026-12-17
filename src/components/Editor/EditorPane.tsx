import { AlertTriangle, Check, Save, WandSparkles, X } from "lucide-react";
import { useEffect, useState } from "react";
import { monaco } from "../../services/monaco";
import { useAgent } from "../../stores/agent";
import { report, useApp } from "../../stores/app";
import { type DiffTab, type FileTab, useEditor } from "../../stores/editor";
import { CodeEditor } from "./CodeEditor";
import { DiffView } from "./DiffView";
import { TabBar } from "./TabBar";

export function EditorPane() {
  const tab = useEditor((s) => s.tabs.find((t) => t.id === s.active));
  return (
    <div className="editor-pane">
      <TabBar />
      {tab?.kind === "file" && <FileBar key={tab.id} tab={tab} />}
      {tab?.kind === "diff" && <DiffBar tab={tab} />}
      <div className="editor-body">
        <CodeEditor />
        {tab?.kind === "diff" && <DiffView key={tab.id} before={tab.before} after={tab.after} path={tab.path} />}
        {tab?.kind === "text" && <TextView key={tab.id} text={tab.text} language={tab.language} />}
      </div>
    </div>
  );
}

function FileBar({ tab }: { tab: FileTab }) {
  const { save, format, reload, compareWithDisk } = useEditor();
  const formatNow = () => format(tab.path).catch(report);
  return (
    <>
      <div className="crumbs">
        <span className="path" title={tab.path}>{tab.path.split("/").join(" › ")}</span>
        <button className="icon" title="Mettre en forme" onClick={() => void formatNow()}><WandSparkles size={14} /></button>
        <button className="icon" title="Enregistrer (Ctrl+S)" disabled={!tab.dirty} onClick={() => void save(tab.path)}>
          <Save size={14} />
        </button>
      </div>
      {tab.conflict && (
        <div className="conflict">
          <AlertTriangle size={14} />
          <span>
            {tab.conflict === "deleted"
              ? "Ce fichier a été supprimé du disque."
              : "Ce fichier a changé sur le disque alors que vous l'avez modifié ici."}
          </span>
          {tab.conflict === "changed" && (
            <>
              <button className="btn small" onClick={() => void compareWithDisk(tab.path)}>Comparer</button>
              <button className="btn small" onClick={() => void reload(tab.path)}>Recharger</button>
            </>
          )}
          <button className="btn small" onClick={() => void save(tab.path, { force: true })}>
            {tab.conflict === "deleted" ? "Recréer" : "Garder ma version"}
          </button>
        </div>
      )}
    </>
  );
}

const SOURCE = {
  approval: "Modification proposée par l'agent, pas encore écrite",
  review: "Modifications de l'agent à réviser",
  git: "Dernier commit ↔ version actuelle",
  conflict: "Disque ↔ éditeur",
};

function DiffBar({ tab }: { tab: DiffTab }) {
  const { decide, review, changes, running } = useAgent();
  const openFile = useEditor((s) => s.openFile);
  const ids = changes.filter((c) => c.path === tab.path && c.status === "applied").map((c) => c.id);
  const answer = (ok: boolean) =>
    tab.approval
      ? decide(tab.approval, ok ? { decision: "approve" } : { decision: "reject", reason: "" })
      : review(ids, ok);
  const reviewing = tab.source === "approval" || (tab.source === "review" && ids.length > 0);
  return (
    <div className="crumbs">
      <span className="path" title={tab.path}>{tab.path} — {SOURCE[tab.source]}</span>
      {tab.source !== "approval" && (
        <button className="btn small" onClick={() => void openFile(tab.path)}>Ouvrir le fichier</button>
      )}
      {reviewing && (
        <>
          <button className="btn small" disabled={tab.source === "review" && running} onClick={() => void answer(false)}>
            <X size={13} /> Refuser
          </button>
          <button className="btn small primary" onClick={() => void answer(true)}><Check size={13} /> Accepter</button>
        </>
      )}
    </div>
  );
}

function TextView({ text, language }: { text: string; language: string }) {
  const [el, setEl] = useState<HTMLDivElement | null>(null);
  const fontSize = useApp((s) => s.settings?.font_size ?? 13);
  useEffect(() => {
    if (!el) return;
    const model = monaco.editor.createModel(text, language);
    const ed = monaco.editor.create(el, {
      model, readOnly: true, automaticLayout: true, minimap: { enabled: false }, fontSize, scrollBeyondLastLine: false,
    });
    return () => {
      ed.dispose();
      model.dispose();
    };
  }, [el, text, language, fontSize]);
  return <div className="editor-layer" ref={setEl} />;
}

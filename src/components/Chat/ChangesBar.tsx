import { Check, ChevronRight, FilePen, FileSearch, Undo2 } from "lucide-react";
import { useState } from "react";
import { useAgent } from "../../stores/agent";
import { useApp } from "../../stores/app";
import { useEditor } from "../../stores/editor";
import type { Change } from "../../types";

const KIND: Record<Change["kind"], string> = { create: "créé", modify: "modifié", delete: "supprimé", rename: "renommé" };
const READERS = new Set(["read_file", "analyze_code"]);

/** Bilan de la session : fichiers analysés et modifications à réviser. */
export function ChangesBar() {
  const { changes, operations, review, running } = useAgent();
  const ask = useApp((s) => s.ask);
  const { openReview, openFile } = useEditor();
  const [panel, setPanel] = useState<"changes" | "read" | null>(null);

  const pending = changes.filter((c) => c.status === "applied");
  const files = [...Map.groupBy(pending, (c) => c.path)];
  const read = [...new Set(
    operations
      .filter((o) => READERS.has(o.tool) && o.status === "done" && typeof o.args.path === "string")
      .map((o) => (o.args.path as string).replaceAll("\\", "/").replace(/^\.\//, "")),
  )];
  if (!files.length && !read.length) return null;

  const revert = async (ids: string[], what: string) => {
    const ok = await ask({
      title: `Annuler ${what} ?`, body: "Les fichiers retrouveront leur état d'avant l'intervention de l'agent.",
      confirm: "Annuler les modifications", danger: true,
    });
    if (ok) await review(ids, false);
  };
  const toggle = (p: typeof panel) => setPanel(panel === p ? null : p);
  const all = pending.map((c) => c.id);
  return (
    <div className="changes">
      <div className="changes-head">
        {files.length > 0 && (
          <button className="link" aria-expanded={panel === "changes"} onClick={() => toggle("changes")}>
            <ChevronRight size={13} /> <FilePen size={13} /> {files.length} modifié{files.length > 1 ? "s" : ""}
          </button>
        )}
        {read.length > 0 && (
          <button className="link" aria-expanded={panel === "read"} onClick={() => toggle("read")}>
            <ChevronRight size={13} /> <FileSearch size={13} /> {read.length} lu{read.length > 1 ? "s" : ""}
          </button>
        )}
        <span className="grow" />
        {files.length > 0 && (
          <>
            <button className="btn small" disabled={running} onClick={() => void revert(all, "toutes les modifications")}>Tout refuser</button>
            <button className="btn small primary" onClick={() => void review(all, true)}>Tout accepter</button>
          </>
        )}
      </div>
      {panel === "changes" && files.map(([path, list]) => {
        const ids = list.map((c) => c.id);
        const last = list[list.length - 1];
        const rename = last.kind === "rename";
        const kind = list[0].kind === "create" && last.kind === "modify" ? "create" : last.kind;
        const open = () => !rename && void openReview(path);
        return (
          <div key={path} className="list-row" role="button" tabIndex={0} onClick={open} onKeyDown={(e) => e.key === "Enter" && e.target === e.currentTarget && open()}>
            <span className="grow ellipsis" title={path}>{path}{rename && ` → ${last.new_path}`} <small>{KIND[kind]}</small></span>
            <span className="row" onClick={(e) => e.stopPropagation()}>
              <button className="icon" title="Refuser : rétablir l'original" disabled={running} onClick={() => void revert(ids, `les modifications de ${path}`)}><Undo2 size={14} /></button>
              <button className="icon" title="Accepter" onClick={() => void review(ids, true)}><Check size={14} /></button>
            </span>
          </div>
        );
      })}
      {panel === "read" && read.map((p) => <button key={p} className="list-row" onClick={() => void openFile(p)}><span className="ellipsis">{p}</span></button>)}
    </div>
  );
}

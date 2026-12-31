import {
  AlertTriangle, Ban, Blocks, Check, ChevronRight, CircleX, FilePen, FileSearch, GitBranch, Hourglass, Layers, LoaderCircle, SquareTerminal,
} from "lucide-react";
import { memo, useState } from "react";
import { useAgent } from "../../stores/agent";
import { useEditor } from "../../stores/editor";
import type { Message, Operation } from "../../types";
import { Markdown } from "../common/Markdown";

export const MessageView = memo(({ message: m, operations }: { message: Message; operations?: Operation[] }) => {
  // Message envoyé pendant que l'agent travaillait, pas encore intégré au fil du modèle.
  const pending = useAgent((s) => m.role === "user" && s.pending.includes(m.id));
  if (m.role === "notice") {
    return <div className="notice selectable"><AlertTriangle size={14} /> {m.content}</div>;
  }
  if (m.role === "summary") {
    return (
      <details className="summary-block selectable">
        <summary><Layers size={14} /> Conversation compactée — résumé</summary>
        <Markdown text={m.content} />
      </details>
    );
  }
  return (
    <div className={`message ${m.role} ${pending ? "pending" : ""}`}>
      {m.reasoning && <Reasoning text={m.reasoning} />}
      {m.content && <Markdown text={m.content} />}
      {pending && (
        <div className="pending-tag"><Hourglass size={12} /> En attente — pris en compte à la prochaine étape</div>
      )}
      {operations && <div className="operations">{operations.map((o) => <OperationView key={o.id} op={o} />)}</div>}
    </div>
  );
});

export function Reasoning({ text, live }: { text: string; live?: boolean }) {
  return (
    <details className="reasoning" open={live || undefined}>
      <summary><ChevronRight size={13} /> Réflexion</summary>
      <div className="selectable">{text}</div>
    </details>
  );
}

const STATUS = {
  waiting: [Hourglass, "En attente d'autorisation"],
  running: [LoaderCircle, "En cours"],
  done: [Check, "Terminé"],
  error: [CircleX, "Échec"],
  rejected: [Ban, "Refusé"],
  cancelled: [Ban, "Annulé"],
} as const;

const COMMANDS = ["run_command", "build_project", "run_tests"];
const WRITERS = ["write_file", "create_file", "apply_patch", "delete_file", "rename_file"];

function iconFor(tool: string) {
  if (tool.startsWith("git")) return GitBranch;
  if (tool.startsWith("mcp_")) return Blocks;
  if (COMMANDS.includes(tool)) return SquareTerminal;
  return WRITERS.includes(tool) ? FilePen : FileSearch;
}

const OperationView = memo(({ op }: { op: Operation }) => {
  const output = useAgent((s) => s.outputs[op.id]);
  const [open, setOpen] = useState(false);
  const openFile = useEditor((s) => s.openFile);
  const Tool = iconFor(op.tool);
  const [Status, label] = STATUS[op.status];
  const path = typeof op.args?.path === "string" ? op.args.path.replaceAll("\\", "/").replace(/^\.\//, "") : null;
  const seconds = op.finished_at ? (op.finished_at - op.started_at) / 1000 : 0;
  const args = Object.entries(op.args ?? {});
  return (
    <div className={`op ${op.status}`}>
      <button className="op-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Tool size={14} />
        <span className="grow ellipsis" title={op.summary}>{op.summary}</span>
        {seconds >= 1 && <small>{seconds.toFixed(1)} s</small>}
        <span title={label} className="op-status"><Status size={13} className={op.status === "running" ? "spin" : ""} /></span>
        <ChevronRight size={13} className="op-chevron" />
      </button>
      {output && !open && <pre className="op-live">{output.split("\n").slice(-8).join("\n")}</pre>}
      {open && (
        <div className="op-detail selectable">
          <div className="op-meta">
            <code>{op.tool}</code> {new Date(op.started_at).toLocaleTimeString("fr-FR")} · {label}
            {path && op.status === "done" && !["list_directory", "delete_file", "rename_file", "git_diff"].includes(op.tool) && (
              <button className="link" onClick={() => void openFile(path)}>Ouvrir {path}</button>
            )}
          </div>
          {args.length > 0 && <pre>{args.map(([k, v]) => `${k}: ${typeof v === "string" ? v : JSON.stringify(v)}`).join("\n")}</pre>}
          {(op.result || output) && <pre>{op.result || output}</pre>}
        </div>
      )}
    </div>
  );
});

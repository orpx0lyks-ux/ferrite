import { Files, FolderTree, GitBranch, Globe, SquareTerminal } from "lucide-react";
import { useApp } from "../stores/app";
import { useEditor } from "../stores/editor";
import type { RightTab } from "../types";
import { Browser } from "./Browser/Browser";
import { Explorer } from "./Explorer/Explorer";
import { OpenFiles } from "./Explorer/OpenFiles";
import { Git } from "./Git/Git";
import { Terminals } from "./Terminal/Terminals";

const TABS: [RightTab, string, typeof Files][] = [
  ["explorer", "Explorateur", FolderTree],
  ["open", "Fichiers ouverts", Files],
  ["terminal", "Terminal", SquareTerminal],
  ["browser", "Navigateur", Globe],
  ["git", "Git", GitBranch],
];

export function RightPanel() {
  const { rightTab, setRightTab, available, session } = useApp();
  const dirty = useEditor((s) => s.tabs.filter((t) => t.kind === "file" && t.dirty).length);
  return (
    <aside className="right">
      <div className="right-tabs" role="tablist">
        {TABS.map(([id, label, Icon]) => (
          <button key={id} role="tab" aria-selected={rightTab === id} title={label} onClick={() => setRightTab(id)}>
            <Icon size={16} />
            <span>{label}</span>
            {id === "open" && dirty > 0 && <b className="badge">{dirty}</b>}
          </button>
        ))}
      </div>
      <div className="right-body">
        {!available && rightTab !== "browser" ? (
          <p className="empty">Le dossier « {session?.workspace} » est introuvable. Le rétablir, puis rouvrir la session.</p>
        ) : (
          <>
            {rightTab === "explorer" && <Explorer />}
            {rightTab === "open" && <OpenFiles />}
            {rightTab === "terminal" && <Terminals />}
            {rightTab === "browser" && <Browser />}
            {rightTab === "git" && <Git />}
          </>
        )}
      </div>
    </aside>
  );
}

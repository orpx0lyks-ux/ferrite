import { FileDiff, FileText, Save, X } from "lucide-react";
import { dirName } from "../../services/paths";
import { useEditor } from "../../stores/editor";
import { tabTitle, useTabDrag } from "../Editor/TabBar";

export function OpenFiles() {
  const { tabs, active, activate, requestClose, saveAll } = useEditor();
  const drag = useTabDrag();
  const dirty = tabs.some((t) => t.kind === "file" && t.dirty);
  return (
    <div className="pane">
      <div className="toolbar">
        <span className="grow">{tabs.length} onglet{tabs.length > 1 ? "s" : ""}</span>
        <button className="icon" title="Tout enregistrer (Ctrl+Maj+S)" disabled={!dirty} onClick={() => void saveAll()}>
          <Save size={15} />
        </button>
        <button
          className="icon" title="Tout fermer" disabled={!tabs.length}
          onClick={async () => {
            for (const t of tabs) if (!(await requestClose(t.id))) break;
          }}
        >
          <X size={15} />
        </button>
      </div>
      <div className="scroll">
        {tabs.map((t) => (
          <div
            key={t.id} className={`list-row ${t.id === active ? "active" : ""}`} role="button" tabIndex={0} {...drag(t.id)}
            onClick={() => activate(t.id)} onKeyDown={(e) => {
              if (e.key !== "Enter" || e.target !== e.currentTarget) return;
              e.preventDefault();
              activate(t.id);
            }}
          >
            {t.kind === "diff" ? <FileDiff size={14} /> : <FileText size={14} />}
            <span className="grow ellipsis">
              {tabTitle(t)} <small>{t.kind === "file" ? dirName(t.path) : ""}</small>
            </span>
            {t.kind === "file" && t.dirty && <i className="dot waiting" title="Non enregistré" />}
            <button
              className="icon" title="Fermer"
              onClick={(e) => {
                e.stopPropagation();
                void requestClose(t.id);
              }}
            >
              <X size={13} />
            </button>
          </div>
        ))}
        {!tabs.length && <p className="empty">Aucun fichier ouvert. Choisir un fichier dans l'explorateur ou appuyer sur Ctrl+P.</p>}
      </div>
    </div>
  );
}

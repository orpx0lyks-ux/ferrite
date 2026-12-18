import { FileDiff, FileText, X } from "lucide-react";
import { TAB_DRAG } from "../../services/pathDrag";
import { useEffect, useRef, useState } from "react";
import { baseName } from "../../services/paths";
import { type Tab, useEditor } from "../../stores/editor";

const DRAG = TAB_DRAG;

export const tabTitle = (t: Tab) => (t.kind === "file" ? baseName(t.path) : t.title);

/** Réorganisation par glisser-déposer, partagée avec l'onglet « Fichiers ouverts ». */
export function useTabDrag() {
  const move = useEditor((s) => s.move);
  const [over, setOver] = useState<string | null>(null);
  return (id: string) => ({
    draggable: true,
    "data-over": over === id || undefined,
    onDragStart: (e: React.DragEvent) => {
      e.dataTransfer.setData(DRAG, id);
      e.dataTransfer.effectAllowed = "move";
    },
    onDragOver: (e: React.DragEvent) => {
      if (!e.dataTransfer.types.includes(DRAG)) return;
      e.preventDefault();
      setOver(id);
    },
    onDragLeave: () => setOver(null),
    onDragEnd: () => setOver(null),
    onDrop: (e: React.DragEvent) => {
      const from = e.dataTransfer.getData(DRAG);
      setOver(null);
      const tabs = useEditor.getState().tabs;
      const a = tabs.findIndex((t) => t.id === from);
      const b = tabs.findIndex((t) => t.id === id);
      // Vers la droite : se place après la cible ; vers la gauche : avant.
      if (a >= 0 && a !== b) move(from, a < b ? (tabs[b + 1]?.id ?? null) : id);
    },
  });
}

export function TabBar() {
  const { tabs, active, activate, requestClose } = useEditor();
  const drag = useTabDrag();
  const bar = useRef<HTMLDivElement>(null);
  useEffect(() => {
    bar.current?.querySelector("[aria-selected=true]")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [active]);
  return (
    <div
      className="tabbar" role="tablist" ref={bar}
      onWheel={(e) => {
        if (bar.current) bar.current.scrollLeft += e.deltaY;
      }}
    >
      {tabs.map((t) => {
        const dirty = t.kind === "file" && t.dirty;
        return (
          <div
            key={t.id} role="tab" aria-selected={t.id === active} className={`tab ${dirty ? "dirty" : ""}`}
            title={t.kind === "file" ? t.path : t.title} {...drag(t.id)}
            onMouseDown={(e) => e.button === 0 && activate(t.id)}
            onAuxClick={(e) => e.button === 1 && void requestClose(t.id)}
          >
            {t.kind === "diff" ? <FileDiff size={13} /> : <FileText size={13} />}
            <span>{tabTitle(t)}</span>
            <button
              className="icon" title={dirty ? "Fermer (non enregistré)" : "Fermer (Ctrl+W)"}
              onMouseDown={(e) => e.stopPropagation()} onClick={() => void requestClose(t.id)}
            >
              <X size={13} />
            </button>
          </div>
        );
      })}
    </div>
  );
}

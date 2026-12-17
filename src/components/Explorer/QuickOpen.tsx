import { useCallback, useEffect, useState } from "react";
import { api } from "../../services/ipc";
import { baseName, dirName } from "../../services/paths";
import { report, useApp } from "../../stores/app";
import { useEditor } from "../../stores/editor";
import { Modal } from "../common/Modal";

/** Ctrl+P : ouvrir un fichier par son nom. */
export function QuickOpen() {
  const session = useApp((s) => s.session!.id);
  const [query, setQuery] = useState("");
  const [files, setFiles] = useState<string[]>([]);
  const [index, setIndex] = useState(0);
  const close = useCallback(() => useApp.setState({ modal: null }), []);
  useEffect(() => {
    let live = true;
    const t = setTimeout(() => {
      api.find(session, query).then((f) => {
        if (!live) return;
        setFiles(f.slice(0, 40));
        setIndex(0);
      }, report);
    }, 80);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [query, session]);
  const open = (p?: string) => {
    if (!p) return;
    close();
    void useEditor.getState().openFile(p);
  };
  return (
    <Modal title="Ouvrir un fichier" onClose={close} width={560}>
      <input
        autoFocus placeholder="Nom du fichier" value={query} onChange={(e) => setQuery(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault(); // sinon la touche atteint l'éditeur qui vient de prendre le focus
            open(files[index]);
          }
          const d = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
          if (!d || !files.length) return;
          e.preventDefault();
          setIndex((index + d + files.length) % files.length);
        }}
      />
      <div className="quick-list">
        {files.map((f, i) => (
          <button
            key={f} className={`list-row ${i === index ? "active" : ""}`} onClick={() => open(f)}
            ref={(el) => void (i === index && el?.scrollIntoView({ block: "nearest" }))}
          >
            <span>{baseName(f)}</span> <small className="ellipsis">{dirName(f)}</small>
          </button>
        ))}
        {!files.length && <p className="empty">Aucun fichier</p>}
      </div>
    </Modal>
  );
}

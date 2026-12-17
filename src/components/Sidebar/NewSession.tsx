import { open } from "@tauri-apps/plugin-dialog";
import { FolderOpen } from "lucide-react";
import { useCallback, useState } from "react";
import { report, useApp } from "../../stores/app";
import { Modal } from "../common/Modal";

export function NewSession() {
  const { sessions, createSession } = useApp();
  const [name, setName] = useState("");
  const [folder, setFolder] = useState("");
  const [busy, setBusy] = useState(false);
  const close = useCallback(() => useApp.setState({ modal: null }), []);
  const recent = [...new Set(sessions.map((s) => s.workspace))].slice(0, 5);

  const browse = async () => {
    try {
      const dir = await open({ directory: true, title: "Choisir le dossier du projet", defaultPath: folder || recent[0] });
      if (dir) setFolder(dir);
    } catch (e) {
      report(e);
    }
  };
  return (
    <Modal title="Nouvelle session" onClose={close} width={520}>
      <form
        className="form"
        onSubmit={async (e) => {
          e.preventDefault();
          setBusy(true);
          if (!(await createSession(name, folder))) setBusy(false);
        }}
      >
        <label>
          Dossier du projet
          <span className="row">
            <input autoFocus value={folder} placeholder="C:\Projets\mon-projet" onChange={(e) => setFolder(e.target.value)} />
            <button type="button" className="btn" onClick={() => void browse()}><FolderOpen size={14} /> Parcourir</button>
          </span>
        </label>
        {recent.length > 0 && (
          <div className="recent">
            {recent.map((r) => (
              <button type="button" key={r} title={r} onClick={() => setFolder(r)}>{r}</button>
            ))}
          </div>
        )}
        <label>
          Nom (facultatif)
          <input value={name} placeholder="Nom du dossier par défaut" onChange={(e) => setName(e.target.value)} />
        </label>
        <div className="dialog-actions">
          <button type="button" className="btn" onClick={close}>Annuler</button>
          <button className="btn primary" disabled={!folder.trim() || busy}>Créer la session</button>
        </div>
      </form>
    </Modal>
  );
}

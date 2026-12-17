import { FolderOpen } from "lucide-react";
import { useApp } from "../../stores/app";
import { Logo } from "./Logo";

export function Welcome() {
  if (useApp((s) => s.opening)) return null;
  return (
    <div className="welcome">
      <Logo size={56} />
      <h1>Ouvrir un projet</h1>
      <p>Une session associe un dossier de travail, une conversation avec l'agent et vos fichiers ouverts.</p>
      <button className="btn primary" onClick={() => useApp.setState({ modal: "new-session" })}>
        <FolderOpen size={15} /> Nouvelle session
      </button>
    </div>
  );
}

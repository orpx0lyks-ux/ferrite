import { Check, FileDiff, ShieldAlert, ShieldQuestion, X } from "lucide-react";
import { useEffect, useState } from "react";
import { useAgent } from "../../stores/agent";
import { useApp } from "../../stores/app";
import { useEditor } from "../../stores/editor";
import type { ApprovalRequest, Decision } from "../../types";

export function Approval({ request: r }: { request: ApprovalRequest }) {
  const decide = useAgent((s) => s.decide);
  const openApproval = useEditor((s) => s.openApproval);
  const [reason, setReason] = useState("");
  // Brièvement inactive : une carte qui surgit sous le curseur ne doit pas recevoir un clic destiné à autre chose.
  const [busy, setBusy] = useState(true);
  useEffect(() => {
    const t = setTimeout(() => setBusy(false), 500);
    return () => clearTimeout(t);
  }, []);
  const answer = (d: Decision) => {
    setBusy(true);
    void decide(r, d).finally(() => setBusy(false));
  };
  // Passe la session en mode Automatique (relu par l'agent à chaque commande), puis autorise celle-ci.
  const autoMode = async () => {
    setBusy(true);
    const app = useApp.getState();
    const ok = app.session && (await app.saveSessionSettings({ ...app.session.settings, permission_mode: "auto" }));
    if (ok) await decide(r, { decision: "approve" });
    setBusy(false);
  };
  const dangerous = r.risk === "dangerous";
  const Icon = dangerous ? ShieldAlert : ShieldQuestion;
  return (
    <div className={`approval ${dangerous ? "dangerous" : ""}`} role="alert">
      <div className="approval-title"><Icon size={16} /> {r.title}</div>
      {r.reason && <p>{r.reason}</p>}
      {r.kind === "edit" ? (
        <button className="btn small" onClick={() => openApproval(r)}><FileDiff size={13} /> Voir les différences</button>
      ) : (
        <pre className="selectable">{r.detail}</pre>
      )}
      <input placeholder="Motif du refus ou consigne pour l'agent (facultatif)" value={reason} onChange={(e) => setReason(e.target.value)} />
      <div className="approval-actions">
        <button className="btn small" disabled={busy} onClick={() => answer({ decision: "reject", reason })}><X size={13} /> Refuser</button>
        {r.kind === "command" && !!r.folders?.length && (
          <button
            className="btn small" disabled={busy} onClick={() => answer({ decision: "approve_always" })}
            title={`Les commandes qui visent ${r.folders.join(", ")} s'exécuteront sans confirmation, sauf suppression, réseau ou système. Modifiable dans Paramètres › Dossiers autorisés.`}
          >
            {r.folders.length > 1 ? "Toujours autoriser ces dossiers" : "Toujours autoriser ce dossier"}
          </button>
        )}
        {r.kind === "external" && !dangerous && (
          <button
            className="btn small" disabled={busy} onClick={() => answer({ decision: "approve_always" })}
            title="Ne plus demander pour cet outil dans cette session, jusqu'à la fermeture de l'application"
          >
            Toujours autoriser
          </button>
        )}
        {r.kind === "command" && !dangerous && (
          <button
            className="btn small" disabled={busy} onClick={() => void autoMode()}
            title="Passe cette session en mode « Automatique (sauf risques) » : les commandes ordinaires s'exécuteront sans confirmation. Suppressions, commits, réseau, système et emplacements hors du projet restent à valider."
          >
            Ne plus demander
          </button>
        )}
        <button className={`btn small ${dangerous ? "danger" : "primary"}`} disabled={busy} onClick={() => answer({ decision: "approve" })}>
          <Check size={13} /> {r.kind === "edit" ? "Accepter" : "Autoriser"}
        </button>
      </div>
    </div>
  );
}

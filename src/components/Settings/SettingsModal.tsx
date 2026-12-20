import { getVersion } from "@tauri-apps/api/app";
import { Plus, Trash2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { api, errorOf } from "../../services/ipc";
import { useApp } from "../../stores/app";
import { useUpdates } from "../../stores/updates";
import type { AiSettings, AppSettings, CatalogModel, McpServer, ModelServerInfo } from "../../types";
import { Modal } from "../common/Modal";

type Page = "ai" | "model" | "session" | "editor" | "trusted" | "mcp" | "about";
type Numeric = { [K in keyof AiSettings]: AiSettings[K] extends number ? K : never }[keyof AiSettings];

const NUMBERS: [Numeric, string, number, string][] = [
  ["temperature", "Température", 0.05, "Plus bas : réponses plus stables"],
  ["top_p", "Top-p", 0.05, ""],
  ["context_size", "Taille du contexte", 1024, "Jetons ; identique à l'option -c de llama-server"],
  ["max_tokens", "Réponse maximale", 256, "Jetons par réponse"],
  ["max_steps", "Étapes maximales", 1, "Appels au modèle par demande"],
  ["command_timeout_s", "Délai des commandes", 10, "Secondes"],
];

export function SettingsModal() {
  const { settings, session, saveSettings, saveSessionSettings } = useApp();
  const [page, setPage] = useState<Page>("ai");
  const [app, setApp] = useState<AppSettings>(settings!);
  const [over, setOver] = useState<Partial<AiSettings>>(session?.settings ?? {});
  const close = useCallback(() => useApp.setState({ modal: null }), []);
  const save = async () => {
    if (JSON.stringify(app) !== JSON.stringify(settings) && !(await saveSettings(app))) return;
    if (session && JSON.stringify(over) !== JSON.stringify(session.settings) && !(await saveSessionSettings(over))) return;
    close();
  };
  return (
    <Modal title="Paramètres" onClose={close} width={640}>
      <div className="settings-tabs" role="tablist">
        <button role="tab" aria-selected={page === "ai"} onClick={() => setPage("ai")}>Modèle et agent</button>
        <button role="tab" aria-selected={page === "model"} onClick={() => setPage("model")}>Modèles</button>
        {session && <button role="tab" aria-selected={page === "session"} onClick={() => setPage("session")}>Cette session</button>}
        <button role="tab" aria-selected={page === "editor"} onClick={() => setPage("editor")}>Éditeur et terminal</button>
        <button role="tab" aria-selected={page === "trusted"} onClick={() => setPage("trusted")}>Dossiers autorisés</button>
        <button role="tab" aria-selected={page === "mcp"} onClick={() => setPage("mcp")}>Outils externes</button>
        <button role="tab" aria-selected={page === "about"} onClick={() => setPage("about")}>À propos</button>
      </div>
      <div className="settings-body">
        {page === "ai" && <AiForm key="ai" value={app.ai} onChange={(p) => setApp({ ...app, ai: { ...app.ai, ...p } as AiSettings })} />}
        {page === "session" && (
          <>
            <p className="hint">Une valeur laissée vide reprend le réglage général.</p>
            <AiForm
              key="session" value={over} defaults={app.ai}
              onChange={(p) => setOver(Object.fromEntries(Object.entries({ ...over, ...p }).filter(([, v]) => v !== undefined)))}
            />
          </>
        )}
        {page === "editor" && <EditorForm app={app} setApp={setApp} />}
        {page === "model" && <ModelForm app={app} setApp={setApp} />}
        {page === "trusted" && <TrustedForm dirs={app.trusted_dirs} onChange={(trusted_dirs) => setApp({ ...app, trusted_dirs })} />}
        {page === "mcp" && <McpForm servers={app.mcp_servers} onChange={(mcp_servers) => setApp({ ...app, mcp_servers })} />}
        {page === "about" && <About />}
      </div>
      <div className="dialog-actions">
        <button className="btn" onClick={close}>Annuler</button>
        <button className="btn primary" onClick={() => void save()}>Enregistrer</button>
      </div>
    </Modal>
  );
}

/** Formulaire commun ; avec `defaults`, chaque champ devient une surcharge facultative. */
function AiForm(p: { value: Partial<AiSettings>; defaults?: AiSettings; onChange: (v: Partial<AiSettings>) => void }) {
  const { value, defaults, onChange } = p;
  const [models, setModels] = useState<string[]>([]);
  const [test, setTest] = useState<{ ok: boolean; text: string } | null>(null);
  const check = async () => {
    setTest({ ok: true, text: "Connexion…" });
    try {
      const m = await api.models(value.base_url ?? defaults!.base_url);
      setModels(m);
      setTest({ ok: true, text: m.length ? `Connecté. Modèles : ${m.join(", ")}` : "Connecté, aucun modèle annoncé" });
    } catch (e) {
      setTest({ ok: false, text: errorOf(e).message });
    }
  };
  const text = (k: "base_url" | "model") => ({
    value: value[k] ?? "", placeholder: defaults?.[k],
    onChange: (e: { target: { value: string } }) => onChange({ [k]: e.target.value || (defaults ? undefined : "") }),
  });
  const select = <K extends "permission_mode" | "tool_mode">(k: K, options: [AiSettings[K], string][]) => (
    <select value={value[k] ?? ""} onChange={(e) => onChange({ [k]: e.target.value || undefined })}>
      {defaults && <option value="">Réglage général ({options.find((o) => o[0] === defaults[k])?.[1]})</option>}
      {options.map(([v, l]) => <option key={v} value={v}>{l}</option>)}
    </select>
  );
  return (
    <div className="form">
      <label>
        Adresse du serveur
        <span className="row">
          <input {...text("base_url")} />
          <button type="button" className="btn" onClick={() => void check()}>Tester</button>
        </span>
        {test && <small className={test.ok ? "ok-text" : "error-text"}>{test.text}</small>}
      </label>
      <label>
        Modèle
        <input {...text("model")} list="models" />
        <datalist id="models">{models.map((m) => <option key={m} value={m} />)}</datalist>
      </label>
      <label>
        Autorisations de l'agent
        {select("permission_mode", [["ask", "Tout valider"], ["auto_edit", "Modifications automatiques"], ["auto", "Automatique (sauf risques)"]])}
        <small>
          « Modifications automatiques » applique les écritures et lance seules les commandes de compilation et de test
          reconnues. « Automatique » lance en plus toute commande ordinaire sans demander. Dans les deux cas, suppressions,
          commits et commandes sensibles (réseau, système, hors du projet et des dossiers autorisés) restent soumis à validation.
        </small>
      </label>
      <label>
        Appels d'outils
        {select("tool_mode", [["auto", "Automatique"], ["native", "API native"], ["prompt", "Décrits dans le prompt"]])}
      </label>
      <div className="grid">
        {NUMBERS.map(([k, label, step, help]) => (
          <label key={k}>
            {label}
            <input
              type="number" step={step} min={0} value={value[k] ?? ""} placeholder={defaults ? String(defaults[k]) : undefined}
              onChange={(e) => onChange({ [k]: e.target.value === "" ? (defaults ? undefined : 0) : Number(e.target.value) })}
            />
            <small>{help}</small>
          </label>
        ))}
      </div>
      {!defaults && (
        <>
        <label className="check">
          <input type="checkbox" checked={value.streaming} onChange={(e) => onChange({ streaming: e.target.checked })} />
          Afficher les réponses au fil de leur rédaction
        </label>
        <label className="check">
          <input type="checkbox" checked={value.test_browser_visible} onChange={(e) => onChange({ test_browser_visible: e.target.checked })} />
          Afficher la fenêtre du navigateur de test
        </label>
        <label className="check" title="Le navigateur de test et les applications que l'agent lance s'ouvrent sur le bureau virtuel « Ferrite — agent ». Win+Tab pour le voir.">
          <input type="checkbox" checked={value.agent_desktop} onChange={(e) => onChange({ agent_desktop: e.target.checked })} />
          Ouvrir les fenêtres de l'agent sur son propre bureau virtuel (Win+Tab)
        </label>
        </>
      )}
      <label>
        Instructions permanentes
        <textarea
          rows={4} value={value.instructions ?? ""} placeholder={defaults?.instructions || "Conventions, préférences, contraintes du projet…"}
          onChange={(e) => onChange({ instructions: e.target.value || (defaults ? undefined : "") })}
        />
      </label>
    </div>
  );
}

function EditorForm({ app, setApp }: { app: AppSettings; setApp: (a: AppSettings) => void }) {
  return (
    <div className="form">
      <label className="check">
        <input type="checkbox" checked={app.auto_save} onChange={(e) => setApp({ ...app, auto_save: e.target.checked })} />
        Enregistrer automatiquement
      </label>
      <label>
        Délai de sauvegarde automatique (ms)
        <input
          type="number" min={200} step={100} disabled={!app.auto_save} value={app.auto_save_delay_ms}
          onChange={(e) => setApp({ ...app, auto_save_delay_ms: Number(e.target.value) })}
        />
      </label>
      <label className="check">
        <input type="checkbox" checked={app.format_on_save} onChange={(e) => setApp({ ...app, format_on_save: e.target.checked })} />
        Mettre en forme lors d'un enregistrement manuel
      </label>
      <label>
        Taille de police
        <input type="number" min={8} max={40} value={app.font_size} onChange={(e) => setApp({ ...app, font_size: Number(e.target.value) })} />
      </label>
      <label>
        Terminal par défaut
        <select value={app.default_shell} onChange={(e) => setApp({ ...app, default_shell: e.target.value as AppSettings["default_shell"] })}>
          <option value="powershell">PowerShell</option>
          <option value="cmd">CMD</option>
        </select>
      </label>
    </div>
  );
}

function describe(s: ModelServerInfo | null): { ok: boolean; text: string } {
  if (!s) return { ok: true, text: "" };
  switch (s.state) {
    case "off": return { ok: true, text: "Non démarré par Ferrite." };
    case "external": return { ok: true, text: "Un serveur répondait déjà à cette adresse : Ferrite le laisse tel quel." };
    case "starting": return { ok: true, text: `Chargement de ${s.model}…` };
    case "ready": return { ok: true, text: `Prêt : ${s.model}. Il s'arrêtera avec Ferrite.` };
    case "failed": return { ok: false, text: s.message };
  }
}

/** llama-server lancé avec Ferrite, sur l'adresse locale du modèle. */
function ModelForm({ app, setApp }: { app: AppSettings; setApp: (a: AppSettings) => void }) {
  const [status, setStatus] = useState<ModelServerInfo | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    const read = () => void api.modelServerStatus().then(setStatus);
    read();
    const t = setInterval(read, 1500);
    return () => clearInterval(t);
  }, []);
  const run = async (f: () => Promise<ModelServerInfo>) => {
    setBusy(true);
    try {
      setStatus(await f());
    } catch (e) {
      useApp.getState().toast(errorOf(e).message, "error");
    } finally {
      setBusy(false);
    }
  };
  const start = async () => {
    // Le démarrage lit les réglages enregistrés : enregistrer d'abord ceux de ce formulaire.
    if (!(await useApp.getState().saveSettings(app))) return;
    await run(api.modelServerStart);
  };
  const d = describe(status);
  return (
    <div className="form">
      <ModelCatalog />
      <label>
        Dossier des modèles téléchargés
        <input
          value={app.models_dir} placeholder="Vide : dossier du fichier du modèle ci-dessous, sinon ~\models"
          onChange={(e) => setApp({ ...app, models_dir: e.target.value })}
        />
      </label>
      <h4 className="section-title">Serveur du modèle</h4>
      <p className="hint">
        Au lancement, si l'adresse du modèle est locale ({app.ai.base_url}) et que rien n'y répond, Ferrite démarre
        llama-server avec le modèle, sans fenêtre. Il s'arrête avec Ferrite, ce qui libère la mémoire vidéo.
      </p>
      <label className="check">
        <input type="checkbox" checked={app.model_autostart} onChange={(e) => setApp({ ...app, model_autostart: e.target.checked })} />
        Démarrer le serveur du modèle avec Ferrite
      </label>
      <label>
        Fichier du modèle (.gguf)
        <input
          value={app.model_file} placeholder="Vide : recherche dans ~/models, LM Studio, Hugging Face…"
          onChange={(e) => setApp({ ...app, model_file: e.target.value })}
        />
      </label>
      <label>
        llama-server.exe
        <input
          value={app.model_server} placeholder="Vide : PATH, puis ~\llama.cpp, puis celui d'Ollama"
          onChange={(e) => setApp({ ...app, model_server: e.target.value })}
        />
      </label>
      <span className="row">
        <button type="button" className="btn" disabled={busy || status?.state === "starting" || status?.state === "ready"} onClick={() => void start()}>
          Démarrer maintenant
        </button>
        <button type="button" className="btn" disabled={busy || (status?.state !== "starting" && status?.state !== "ready")} onClick={() => void run(api.modelServerStop)}>
          Arrêter
        </button>
      </span>
      {d.text && <small className={d.ok ? "ok-text" : "error-text"} style={{ whiteSpace: "pre-wrap" }}>{d.text}</small>}
      {status && <small>Journal : {status.log}</small>}
    </div>
  );
}

const gb = (n: number) => `${(n / 1e9).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Go`;

/** Modèles proposés par Ferrite : présence, téléchargement et avancement. */
function ModelCatalog() {
  const [models, setModels] = useState<CatalogModel[]>([]);
  useEffect(() => {
    const read = () => void api.modelCatalog().then(setModels).catch(() => {});
    read();
    const t = setInterval(read, 1000);
    return () => clearInterval(t);
  }, []);
  const act = (f: Promise<unknown>) =>
    void f.then(() => api.modelCatalog().then(setModels)).catch((e) => useApp.getState().toast(errorOf(e).message, "error"));
  return (
    <div className="catalog">
      <p className="hint">
        Le modèle se choisit pour chaque conversation, sous la zone de saisie. Un seul modèle tient en mémoire vidéo :
        changer de modèle relance le serveur (une quinzaine de secondes).
      </p>
      {models.map((m) => {
        const d = m.download;
        const active = d && (d.phase === "download" || d.phase === "verify");
        const percent = d && d.total ? Math.floor((d.done / d.total) * 100) : 0;
        return (
          <div key={m.id} className="catalog-row">
            <div className="catalog-text">
              <strong>{m.label}</strong> <small>{gb(m.size)} · {m.repo}</small>
              <small className="hint">{m.description}</small>
              {m.path && !active && <small className="ok-text ellipsis" title={m.path}>Installé : {m.path}</small>}
              {active && (
                <>
                  <progress max={100} value={percent} />
                  <small>
                    {d.phase === "verify"
                      ? `Vérification de ${d.file}…`
                      : `${percent} % · ${gb(d.done)} sur ${gb(d.total)}${d.speed ? ` · ${(d.speed / 1e6).toFixed(0)} Mo/s` : ""}`}
                  </small>
                </>
              )}
              {d?.phase === "failed" && <small className="error-text">{d.message}</small>}
              {d?.phase === "cancelled" && <small>{d.message}</small>}
            </div>
            {active ? (
              <button type="button" className="btn" onClick={() => act(api.modelDownloadCancel(m.id))}>Interrompre</button>
            ) : (
              !m.path && <button type="button" className="btn" onClick={() => act(api.modelDownload(m.id))}>Télécharger</button>
            )}
          </div>
        );
      })}
    </div>
  );
}

/** Dossiers hors du projet où les commandes de l'agent s'exécutent sans confirmation. */
function TrustedForm({ dirs, onChange }: { dirs: string[]; onChange: (d: string[]) => void }) {
  const [draft, setDraft] = useState("");
  const add = () => {
    const d = draft.trim().replace(/[\\/]+$/, "");
    if (d && !dirs.some((x) => x.toLowerCase() === d.toLowerCase())) onChange([...dirs, d]);
    setDraft("");
  };
  return (
    <div className="form">
      <p className="hint">
        Une commande de l'agent qui vise un emplacement hors du projet demande normalement votre accord. Pour les
        dossiers listés ici, elle s'exécute directement. Les suppressions, accès réseau et commandes système restent
        toujours soumis à confirmation. Le bouton « Toujours autoriser ce dossier » d'une demande ajoute aussi un dossier.
      </p>
      {dirs.map((d, i) => (
        <div key={d} className="mcp-row">
          <input value={d} readOnly aria-label="Dossier" />
          <button type="button" className="icon" title="Retirer" onClick={() => onChange(dirs.filter((_, j) => j !== i))}><Trash2 size={14} /></button>
        </div>
      ))}
      {!dirs.length && <small>Aucun dossier.</small>}
      <div className="mcp-row">
        <input
          value={draft} placeholder="D:\Projets\Données" aria-label="Nouveau dossier"
          onChange={(e) => setDraft(e.target.value)} onKeyDown={(e) => e.key === "Enter" && (e.preventDefault(), add())}
        />
        <button type="button" className="btn" disabled={!draft.trim()} onClick={add}><Plus size={14} /> Ajouter</button>
      </div>
    </div>
  );
}

const REA: McpServer = { name: "rea", command: "npx -y rea-agents@7.2.0 mcp", enabled: true };

/** Serveurs MCP : leurs outils deviennent accessibles à l'agent, toujours sous autorisation. */
function McpForm({ servers, onChange }: { servers: McpServer[]; onChange: (s: McpServer[]) => void }) {
  const [tests, setTests] = useState<Record<string, { ok: boolean; text: string }>>({});
  const set = (i: number, p: Partial<McpServer>) => onChange(servers.map((s, j) => (j === i ? { ...s, ...p } : s)));
  const test = async (command: string) => {
    const i = command;
    setTests((t) => ({ ...t, [i]: { ok: true, text: "Démarrage… (le premier lancement peut télécharger le paquet)" } }));
    try {
      const r = await api.mcpTest(command);
      const names = r.tools.slice(0, 6).join(", ");
      setTests((t) => ({ ...t, [i]: { ok: true, text: `${r.server || "Serveur"} : ${r.tools.length} outils (${names}${r.tools.length > 6 ? "…" : ""})` } }));
    } catch (e) {
      setTests((t) => ({ ...t, [i]: { ok: false, text: errorOf(e).message } }));
    }
  };
  return (
    <div className="form">
      <p className="hint">
        Un serveur MCP est un programme local qui ajoute des outils à l'agent, par exemple REA pour l'ingénierie
        inverse d'exécutables et d'applications. Il s'exécute avec vos droits Windows : n'ajouter que des programmes
        de confiance. Chaque appel demande votre accord, sauf les outils déclarés en lecture seule en mode
        « Modifications automatiques ».
      </p>
      {servers.map((s, i) => (
        <div key={i}>
          <div className="mcp-row">
            <input type="checkbox" checked={s.enabled} title="Activé" onChange={(e) => set(i, { enabled: e.target.checked })} />
            <input value={s.name} placeholder="nom" aria-label="Nom" onChange={(e) => set(i, { name: e.target.value })} />
            <input value={s.command} placeholder="commande" aria-label="Commande" onChange={(e) => set(i, { command: e.target.value })} />
            <button type="button" className="btn" onClick={() => void test(s.command)}>Tester</button>
            <button type="button" className="icon" title="Retirer" onClick={() => onChange(servers.filter((_, j) => j !== i))}><Trash2 size={14} /></button>
          </div>
          {tests[s.command] && <small className={tests[s.command].ok ? "ok-text" : "error-text"}>{tests[s.command].text}</small>}
        </div>
      ))}
      <span className="row">
        <button type="button" className="btn" onClick={() => onChange([...servers, { name: "", command: "", enabled: true }])}>
          <Plus size={14} /> Ajouter un serveur
        </button>
        {!servers.some((s) => s.name === "rea") && (
          <button type="button" className="btn" onClick={() => onChange([...servers, REA])}>Ajouter REA</button>
        )}
      </span>
      <small>REA nécessite Node.js 22 ou plus récent. Projet : github.com/morluto/rea (licence MIT).</small>
    </div>
  );
}

function About() {
  const { available, checking, error, lastCheck, check, install, progress } = useUpdates();
  const [version, setVersion] = useState("");
  useEffect(() => void getVersion().then(setVersion), []);
  return (
    <div className="about">
      <span className="version">Ferrite {version}</span>
      <span>IDE agentique local. Le code et les modèles restent sur cette machine.</span>
      <span className="row">
        <button type="button" className="btn" disabled={checking || progress !== null} onClick={() => void check(true)}>
          {checking ? "Vérification…" : "Rechercher les mises à jour"}
        </button>
        {available && (
          <button type="button" className="btn primary" disabled={progress !== null} onClick={() => void install()}>
            Installer la version {available.version}
          </button>
        )}
      </span>
      {error && <small className="error-text">{error}</small>}
      {!error && lastCheck > 0 && !available && <small>À jour (vérifié à {new Date(lastCheck).toLocaleTimeString("fr-FR")}).</small>}
      <small>Les mises à jour viennent des versions publiées sur GitHub et sont vérifiées par signature avant installation.</small>
    </div>
  );
}

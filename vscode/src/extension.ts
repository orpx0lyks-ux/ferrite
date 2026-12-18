// Extension Ferrite Agent : la vue de discussion de l'agent Ferrite dans VS Code.

import * as path from "node:path";
import * as vscode from "vscode";
import { AgentProcess } from "./agent";
import { applyEvent } from "./state";
import type { AgentEvent, Change, FromView, Hello, ProcessInfo, Session, SessionData, ToView, ViewState } from "./types";

const SCHEME = "ferrite-diff";

/** Contenus « avant / après » affichés par l'éditeur de différences. */
class DiffContents implements vscode.TextDocumentContentProvider {
  private docs = new Map<string, string>();
  private n = 0;
  put(text: string, name: string): vscode.Uri {
    const key = `${++this.n}`;
    this.docs.set(key, text);
    // Garder l'extension du fichier pour la coloration syntaxique.
    return vscode.Uri.from({ scheme: SCHEME, path: `/${key}/${name}` });
  }
  provideTextDocumentContent(uri: vscode.Uri): string {
    return this.docs.get(uri.path.split("/")[1]) ?? "";
  }
}

class Controller implements vscode.WebviewViewProvider, vscode.Disposable {
  private view: vscode.WebviewView | null = null;
  private agent: AgentProcess | null = null;
  private state: ViewState = { hello: null, error: "", sessions: [], data: null, usage: null };
  private subs: vscode.Disposable[] = [];
  private readonly status = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 50);
  private starting: Promise<void> | null = null;

  constructor(
    private readonly ctx: vscode.ExtensionContext,
    private readonly log: vscode.OutputChannel,
    private readonly diffs: DiffContents,
  ) {
    this.status.command = "ferrite.chat.focus";
  }

  private get workspace(): string | null {
    return vscode.workspace.workspaceFolders?.[0]?.uri.fsPath ?? null;
  }

  resolveWebviewView(view: vscode.WebviewView): void {
    this.view = view;
    const media = vscode.Uri.joinPath(this.ctx.extensionUri, "dist");
    view.webview.options = { enableScripts: true, localResourceRoots: [media] };
    view.webview.html = this.html(view.webview, media);
    view.webview.onDidReceiveMessage((m: FromView) => void this.onMessage(m).catch((e) => this.fail(e)));
    view.onDidDispose(() => (this.view = null));
  }

  private html(w: vscode.Webview, media: vscode.Uri): string {
    const nonce = Array.from({ length: 24 }, () => Math.random().toString(36)[2]).join("");
    const js = w.asWebviewUri(vscode.Uri.joinPath(media, "view.js"));
    const css = w.asWebviewUri(vscode.Uri.joinPath(media, "view.css"));
    // Aucune ressource distante : une réponse du modèle ne peut pas faire sortir de données.
    const csp = `default-src 'none'; style-src ${w.cspSource}; script-src 'nonce-${nonce}'; font-src ${w.cspSource};`;
    return `<!DOCTYPE html><html lang="fr"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<meta name="viewport" content="width=device-width, initial-scale=1"><link rel="stylesheet" href="${css}"></head>
<body><div id="app"></div><script nonce="${nonce}" src="${js}"></script></body></html>`;
  }

  private post(m: ToView): void {
    void this.view?.webview.postMessage(m);
  }

  /** Un programme peut s'arrêter seul : la liste est relue tant qu'il en tourne. */
  private poll: NodeJS.Timeout | null = null;
  private watchProcesses(): void {
    const running = this.state.data?.processes?.some((p) => p.running) ?? false;
    if (running && !this.poll) {
      this.poll = setInterval(() => {
        const d = this.state.data;
        if (!d || !this.agent) return;
        void this.agent.call<ProcessInfo[]>("processes", { session: d.session.id }).then((processes) => {
          const cur = this.state.data;
          if (cur?.session.id !== d.session.id) return;
          if (JSON.stringify(processes) === JSON.stringify(cur.processes)) return;
          this.state = { ...this.state, data: { ...cur, processes } };
          this.push();
        });
      }, 3000);
    } else if (!running && this.poll) {
      clearInterval(this.poll);
      this.poll = null;
    }
  }

  private push(): void {
    this.watchProcesses();
    this.post({ type: "state", state: this.state });
    const d = this.state.data;
    const waiting = d?.agent.approvals.length ?? 0;
    if (d?.agent.running) {
      this.status.text = waiting ? `$(bell-dot) Ferrite : accord demandé` : `$(loading~spin) Ferrite`;
      this.status.tooltip = d.agent.activity || "L'agent travaille";
      this.status.show();
    } else this.status.hide();
  }

  private fail(e: unknown): void {
    const msg = e instanceof Error ? e.message : String(e);
    this.log.appendLine(`Erreur : ${msg}`);
    void vscode.window.showErrorMessage(`Ferrite : ${msg}`);
  }

  /** Démarre l'agent et charge la dernière session de ce dossier. */
  ensureStarted(): Promise<void> {
    if (this.agent && this.state.hello) return Promise.resolve();
    this.starting ??= this.startAgent().finally(() => (this.starting = null));
    return this.starting;
  }

  private async startAgent(): Promise<void> {
    const ws = this.workspace;
    if (!ws) {
      this.state = { ...this.state, error: "Ouvrir un dossier pour utiliser l'agent : il ne travaille que dans le dossier ouvert." };
      this.push();
      return;
    }
    if (!this.agent) {
      this.agent = new AgentProcess(this.ctx.extensionPath, ws, this.log);
      this.subs.push(
        this.agent.onEvent(({ session, event }) => this.onAgentEvent(session, event)),
        this.agent.onExit((why) => {
          const d = this.state.data;
          this.state = {
            ...this.state,
            hello: null,
            error: why,
            data: d && { ...d, agent: { running: false, content: "", reasoning: "", activity: "", approvals: [] } },
          };
          this.push();
        }),
      );
    }
    try {
      const hello = await this.agent.call<Hello>("hello");
      const sessions = await this.agent.call<Session[]>("sessions");
      this.state = { ...this.state, hello, sessions, error: "" };
      const last = this.ctx.workspaceState.get<string>("ferrite.session");
      const pick = sessions.find((s) => s.id === last) ?? sessions[0];
      if (pick) await this.open(pick.id);
      else this.push();
    } catch (e) {
      this.state = { ...this.state, hello: null, error: e instanceof Error ? e.message : String(e) };
      this.push();
    }
  }

  private onAgentEvent(session: string, event: AgentEvent): void {
    const d = this.state.data;
    if (!d || d.session.id !== session) {
      if (event.type === "finished") void this.refreshSessions();
      return;
    }
    this.state = { ...this.state, data: applyEvent(d, event) };
    if (event.type === "usage") this.state.usage = { prompt: event.prompt_tokens, context: event.context_size };
    // Les fragments de texte vont seuls à la vue ; le reste renvoie tout l'état.
    if (event.type === "delta" || event.type === "operation_output") this.post({ type: "event", event });
    else this.push();
    if (event.type === "approval" && !this.view?.visible) {
      void vscode.window
        .showInformationMessage(`Ferrite attend votre accord : ${event.request.title}`, "Afficher")
        .then((r) => r && vscode.commands.executeCommand("ferrite.chat.focus"));
    }
    if (event.type === "finished") void this.refreshSessions();
  }

  private async refreshSessions(): Promise<void> {
    if (!this.agent) return;
    this.state = { ...this.state, sessions: await this.agent.call<Session[]>("sessions") };
    this.push();
  }

  async open(id: string): Promise<void> {
    if (!this.agent) return;
    const data = await this.agent.call<SessionData>("session_open", { id });
    await this.ctx.workspaceState.update("ferrite.session", id);
    this.state = { ...this.state, data, usage: null };
    this.push();
  }

  async newSession(): Promise<void> {
    await this.ensureStarted();
    if (!this.agent) return;
    if (this.state.data?.agent.running) {
      const r = await vscode.window.showWarningMessage("L'agent travaille encore dans la session actuelle. Il continuera en arrière-plan.", "Nouvelle session");
      if (!r) return;
    }
    const s = await this.agent.call<Session>("session_new", { name: `Session du ${new Date().toLocaleString("fr-FR")}` });
    await this.refreshSessions();
    await this.open(s.id);
  }

  async chooseSession(): Promise<void> {
    await this.ensureStarted();
    const items = this.state.sessions.map((s) => ({
      label: s.name,
      description: new Date(s.last_activity).toLocaleString("fr-FR"),
      detail: s.status === "running" ? "en cours" : undefined,
      id: s.id,
      buttons: [{ iconPath: new vscode.ThemeIcon("trash"), tooltip: "Supprimer" }],
    }));
    const qp = vscode.window.createQuickPick<(typeof items)[number]>();
    qp.items = items;
    qp.placeholder = items.length ? "Session à ouvrir" : "Aucune session pour ce dossier";
    qp.onDidTriggerItemButton(async ({ item }) => {
      const ok = await vscode.window.showWarningMessage(`Supprimer la session « ${item.label} » et son historique ?`, { modal: true }, "Supprimer");
      if (ok !== "Supprimer" || !this.agent) return;
      await this.agent.call("session_delete", { id: item.id });
      if (this.state.data?.session.id === item.id) this.state = { ...this.state, data: null };
      await this.refreshSessions();
      qp.items = qp.items.filter((i) => i.id !== item.id);
    });
    qp.onDidAccept(() => {
      const it = qp.selectedItems[0];
      qp.hide();
      if (it) void this.open(it.id).catch((e) => this.fail(e));
    });
    qp.onDidHide(() => qp.dispose());
    qp.show();
  }

  stop(): void {
    const d = this.state.data;
    if (d && this.agent) void this.agent.call("stop", { session: d.session.id });
  }

  /** Propose d'enregistrer les fichiers modifiés : l'agent lit le disque, pas l'éditeur. */
  private async saveDirty(): Promise<boolean> {
    const ws = this.workspace;
    const dirty = vscode.workspace.textDocuments.filter((d) => d.isDirty && !d.isUntitled && ws && d.uri.fsPath.startsWith(ws));
    if (!dirty.length) return true;
    const names = dirty.map((d) => path.basename(d.uri.fsPath)).join(", ");
    const r = await vscode.window.showWarningMessage(
      `Fichiers non enregistrés : ${names}. L'agent travaille sur les fichiers enregistrés.`,
      { modal: true },
      "Enregistrer et envoyer",
      "Envoyer sans enregistrer",
    );
    if (r === "Enregistrer et envoyer") {
      for (const d of dirty) if (!(await d.save())) throw new Error(`${path.basename(d.uri.fsPath)} n'a pas pu être enregistré`);
      return true;
    }
    return r === "Envoyer sans enregistrer";
  }

  async send(text: string): Promise<boolean> {
    await this.ensureStarted();
    if (!this.agent || !this.state.hello) throw new Error(this.state.error || "L'agent n'est pas démarré");
    if (!this.state.data) await this.newSession();
    const d = this.state.data;
    if (!d) return false;
    if (d.agent.running) throw new Error("L'agent travaille déjà : l'arrêter ou attendre la fin");
    if (!(await this.saveDirty())) return false;
    await this.agent.call("send", { session: d.session.id, text });
    const cur = this.state.data;
    if (cur?.session.id === d.session.id) {
      this.state = { ...this.state, data: { ...cur, agent: { ...cur.agent, running: true, activity: "Envoi…" } } };
      this.push();
    }
    return true;
  }

  private async showDiff(before: string, after: string, file: string, title: string): Promise<void> {
    const name = path.basename(file);
    const left = this.diffs.put(before, name);
    const right = this.diffs.put(after, name);
    await vscode.commands.executeCommand("vscode.diff", left, right, title, { preview: true, preserveFocus: true });
  }

  private async onMessage(m: FromView): Promise<void> {
    const d = this.state.data;
    switch (m.type) {
      case "ready":
        this.push();
        await this.ensureStarted();
        return;
      case "retry":
        this.state = { ...this.state, error: "" };
        this.push();
        await this.ensureStarted();
        return;
      case "send": {
        const ok = await this.send(m.text).catch((e) => {
          this.fail(e);
          return false;
        });
        // La vue vide la zone de saisie seulement si le message est parti.
        if (!ok) this.post({ type: "prefill", text: m.text });
        return;
      }
      case "stop":
        return this.stop();
      case "decide":
        if (this.agent) await this.agent.call("decide", { id: m.id, decision: m.decision });
        return;
      case "showApprovalDiff": {
        const a = d?.agent.approvals.find((x) => x.id === m.id);
        if (a?.path) await this.showDiff(a.before ?? "", a.after ?? "", a.path, `${a.path} : modification proposée`);
        return;
      }
      case "showChangeDiff": {
        if (!d || !this.agent) return;
        const r = await this.agent.call<{ before: string; after: string }>("diff", { session: d.session.id, path: m.path });
        await this.showDiff(r.before, r.after, m.path, `${m.path} : modifications de l'agent`);
        return;
      }
      case "review": {
        if (!d || !this.agent) return;
        if (!m.accept) {
          const ok = await vscode.window.showWarningMessage(
            m.ids.length > 1 ? `Annuler ${m.ids.length} modifications de l'agent ?` : "Annuler cette modification de l'agent ?",
            { modal: true, detail: "Les fichiers reprennent leur contenu d'avant l'agent." },
            "Annuler les modifications",
          );
          if (!ok) return;
        }
        const changes = await this.agent.call<Change[]>("review", { session: d.session.id, ids: m.ids, accept: m.accept });
        const cur = this.state.data;
        if (cur) this.state = { ...this.state, data: { ...cur, changes } };
        this.push();
        return;
      }
      case "stopProcess": {
        if (!d || !this.agent) return;
        const processes = await this.agent.call<ProcessInfo[]>("process_stop", { session: d.session.id, name: m.name });
        const cur = this.state.data;
        if (cur) this.state = { ...this.state, data: { ...cur, processes } };
        this.push();
        return;
      }
      case "openSession":
        return this.open(m.id);
      case "newSession":
        return this.newSession();
      case "chooseSession":
        return this.chooseSession();
      case "setMode": {
        if (!d || !this.agent) return;
        await this.agent.call("session_settings", { id: d.session.id, settings: { ...d.session.settings, permission_mode: m.mode } });
        const cur = this.state.data;
        if (cur) this.state = { ...this.state, data: { ...cur, session: { ...cur.session, settings: { ...cur.session.settings, permission_mode: m.mode } } } };
        this.push();
        return;
      }
      case "openFile": {
        const ws = this.workspace;
        if (!ws) return;
        const full = path.resolve(ws, m.path);
        // Seulement les fichiers du dossier ouvert.
        if (!full.toLowerCase().startsWith(ws.toLowerCase())) return;
        await vscode.window.showTextDocument(vscode.Uri.file(full), { preview: true });
        return;
      }
    }
  }

  /** Pré-remplit la zone de saisie avec la sélection de l'éditeur. */
  async askAboutSelection(): Promise<void> {
    const ed = vscode.window.activeTextEditor;
    if (!ed || ed.selection.isEmpty) return;
    const ws = this.workspace;
    const rel = ws ? path.relative(ws, ed.document.uri.fsPath).replaceAll("\\", "/") : ed.document.fileName;
    const s = ed.selection;
    const text = ed.document.getText(s);
    const fence = text.includes("```") ? "````" : "```";
    const prompt = `Dans ${rel}, lignes ${s.start.line + 1} à ${s.end.line + 1} :\n${fence}${ed.document.languageId}\n${text}\n${fence}\n\n`;
    await vscode.commands.executeCommand("ferrite.chat.focus");
    this.post({ type: "prefill", text: prompt });
  }

  restart(): void {
    this.agent?.dispose();
    this.agent = null;
    for (const s of this.subs) s.dispose();
    this.subs = [];
    this.state = { hello: null, error: "", sessions: [], data: null, usage: null };
    this.push();
    void this.ensureStarted();
  }

  /** Pour les tests : état courant. */
  snapshot(): ViewState {
    return this.state;
  }

  dispose(): void {
    this.agent?.dispose();
    for (const s of this.subs) s.dispose();
    this.status.dispose();
  }
}

export function activate(ctx: vscode.ExtensionContext) {
  const log = vscode.window.createOutputChannel("Ferrite");
  const diffs = new DiffContents();
  const c = new Controller(ctx, log, diffs);
  const wrap = (f: () => unknown) => async () => {
    try {
      await f();
    } catch (e) {
      void vscode.window.showErrorMessage(`Ferrite : ${e instanceof Error ? e.message : e}`);
    }
  };
  ctx.subscriptions.push(
    log,
    c,
    vscode.workspace.registerTextDocumentContentProvider(SCHEME, diffs),
    vscode.window.registerWebviewViewProvider("ferrite.chat", c, { webviewOptions: { retainContextWhenHidden: true } }),
    vscode.commands.registerCommand("ferrite.newSession", wrap(() => c.newSession())),
    vscode.commands.registerCommand("ferrite.chooseSession", wrap(() => c.chooseSession())),
    vscode.commands.registerCommand("ferrite.stop", () => c.stop()),
    vscode.commands.registerCommand("ferrite.askAboutSelection", wrap(() => c.askAboutSelection())),
    vscode.commands.registerCommand("ferrite.restart", () => c.restart()),
    vscode.commands.registerCommand("ferrite.showLog", () => log.show()),
    // Réservées aux tests automatisés.
    vscode.commands.registerCommand("ferrite._state", () => c.snapshot()),
    vscode.commands.registerCommand("ferrite._send", (t: string) => c.send(t)),
  );
  return c;
}

export function deactivate() {}

// Vue de discussion (webview). Elle affiche l'état reçu de l'extension et lui renvoie les actions.

import MarkdownIt from "markdown-it";
import { applyEvent, pendingChanges } from "../src/state";
import type { ApprovalRequest, FromView, Message, Operation, SessionData, ToView, ViewState } from "../src/types";

declare function acquireVsCodeApi(): { postMessage(m: FromView): void; getState(): any; setState(s: any): void };
const vscode = acquireVsCodeApi();
const send = (m: FromView) => vscode.postMessage(m);

// Sans HTML brut ni images : le texte du modèle ne peut ni injecter de code ni charger de ressource.
const md = new MarkdownIt({ html: false, linkify: true, breaks: false });
md.disable("image");

let state: ViewState = { hello: null, error: "", sessions: [], data: null, usage: null };
/** Opérations dont le résultat est déplié. */
const open = new Set<string>();
/** Cartes d'accord gardées d'un rendu à l'autre : leurs boutons ne se rebloquent pas. */
const approvalEls = new Map<string, HTMLElement>();

function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Record<string, any> = {},
  ...children: (Node | string | null | false | undefined)[]
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith("on")) el.addEventListener(k.slice(2).toLowerCase(), v);
    else if (k === "className") el.className = v;
    else if (k === "html") el.innerHTML = v;
    else el.setAttribute(k, v === true ? "" : String(v));
  }
  for (const c of children) if (c !== null && c !== undefined && c !== false) el.append(c);
  return el;
}

const app = document.getElementById("app")!;
const scroller = h("div", { className: "messages" });
const live = h("div", { className: "live" });
const input = h("textarea", {
  placeholder: "Demander à l'agent… (Entrée pour envoyer, Maj+Entrée pour aller à la ligne)",
  rows: 3,
  "aria-label": "Message pour l'agent",
});
const draft = vscode.getState()?.draft;
if (typeof draft === "string") input.value = draft;
input.addEventListener("input", () => vscode.setState({ draft: input.value }));

let follow = true;
scroller.addEventListener("scroll", () => {
  follow = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 40;
});
const toBottom = () => {
  if (follow) scroller.scrollTop = scroller.scrollHeight;
};

function submit() {
  const text = input.value.trim();
  if (!text || state.data?.agent.running) return;
  send({ type: "send", text });
  input.value = "";
  vscode.setState({ draft: "" });
  follow = true;
}
input.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    submit();
  }
});

/** Liens du texte : les chemins relatifs ouvrent le fichier dans l'éditeur. */
function markdown(text: string): HTMLElement {
  const el = h("div", { className: "md", html: md.render(text) });
  el.querySelectorAll("a").forEach((a) => {
    const href = a.getAttribute("href") ?? "";
    if (!/^[a-z]+:/i.test(href) && href && !href.startsWith("#")) {
      a.addEventListener("click", (e) => {
        e.preventDefault();
        send({ type: "openFile", path: decodeURI(href.split("#")[0]) });
      });
    }
  });
  return el;
}

const ICON: Record<Operation["status"], string> = {
  waiting: "…",
  running: "◌",
  done: "✓",
  error: "✗",
  rejected: "⊘",
  cancelled: "⊘",
};

function operationView(o: Operation): HTMLElement {
  const duration = o.finished_at ? ((o.finished_at - o.started_at) / 1000).toFixed(1) + " s" : "";
  const isOpen = open.has(o.id);
  const head = h(
    "button",
    {
      className: "op-head",
      "aria-expanded": isOpen,
      onClick: () => {
        isOpen ? open.delete(o.id) : open.add(o.id);
        render();
      },
    },
    h("span", { className: `op-icon ${o.status}` }, ICON[o.status]),
    h("span", { className: "op-summary" }, o.summary || o.tool),
    duration && h("span", { className: "op-time" }, duration),
  );
  return h("div", { className: `op ${o.status}` }, head, isOpen && o.result ? h("pre", { className: "op-result" }, o.result) : null);
}

function messageView(m: Message, ops: Operation[]): HTMLElement | null {
  if (m.role === "tool") return null;
  if (m.role === "notice") return h("div", { className: "notice" }, m.content);
  if (m.role === "user") return h("div", { className: "msg user" }, h("div", { className: "bubble" }, m.content));
  return h(
    "div",
    { className: "msg assistant" },
    m.reasoning ? h("details", { className: "reasoning" }, h("summary", {}, "Réflexion"), h("pre", {}, m.reasoning)) : null,
    m.content ? markdown(m.content) : null,
    ops.length ? h("div", { className: "ops" }, ...ops.map(operationView)) : null,
  );
}

const RISK: Record<ApprovalRequest["risk"], string> = { safe: "", normal: "", dangerous: "Commande sensible" };

function approvalView(a: ApprovalRequest): HTMLElement {
  const buttons = h("div", { className: "actions" });
  // Pas de clic par mégarde : les boutons ne répondent qu'après un court instant.
  const decide = (decision: any) => send({ type: "decide", id: a.id, decision });
  const reject = h("button", { className: "secondary", onClick: () => decide({ decision: "reject", reason: "" }) }, "Refuser");
  const always =
    a.kind === "external" && a.risk !== "dangerous"
      ? h(
          "button",
          {
            className: "secondary",
            title: "Ne plus demander pour cet outil dans cette session",
            onClick: () => decide({ decision: "approve_always" }),
          },
          "Toujours autoriser",
        )
      : a.kind === "command" && a.risk !== "dangerous"
        ? h(
            "button",
            {
              className: "secondary",
              title:
                "Passe cette session en mode « Automatique (sauf risques) » : les commandes ordinaires s'exécuteront sans confirmation. Suppressions, commits, réseau, système et emplacements hors du projet restent à valider.",
              onClick: () => {
                send({ type: "setMode", mode: "auto" });
                decide({ decision: "approve" });
              },
            },
            "Ne plus demander",
          )
        : null;
  const folder = a.folders?.length
    ? h(
        "button",
        {
          className: "secondary",
          title: `Les commandes qui visent ${a.folders.join(", ")} s'exécuteront sans confirmation, sauf suppression, réseau ou système`,
          onClick: () => decide({ decision: "approve_always" }),
        },
        a.folders.length > 1 ? "Toujours autoriser ces dossiers" : "Toujours autoriser ce dossier",
      )
    : null;
  const ok = h("button", { onClick: () => decide({ decision: "approve" }) }, a.kind === "edit" ? "Accepter" : "Autoriser");
  const all = [reject, folder, always, ok].filter(Boolean) as HTMLButtonElement[];
  all.forEach((b) => (b.disabled = true));
  setTimeout(() => all.forEach((b) => (b.disabled = false)), 500);
  if (a.kind === "edit") buttons.append(h("button", { className: "secondary", onClick: () => send({ type: "showApprovalDiff", id: a.id }) }, "Voir le diff"));
  buttons.append(...all);
  return h(
    "div",
    { className: `approval ${a.risk}`, role: "alertdialog", "aria-label": a.title },
    h("div", { className: "approval-title" }, a.title, RISK[a.risk] && h("span", { className: "badge" }, RISK[a.risk])),
    a.reason ? h("div", { className: "approval-reason" }, a.reason) : null,
    a.kind === "edit" ? diffPreview(a) : h("pre", { className: "approval-detail" }, a.detail),
    buttons,
  );
}

/** Aperçu compact des lignes changées ; le diff complet s'ouvre dans l'éditeur. */
function diffPreview(a: ApprovalRequest): HTMLElement {
  const before = (a.before ?? "").split("\n");
  const after = (a.after ?? "").split("\n");
  let s = 0;
  while (s < before.length && s < after.length && before[s] === after[s]) s++;
  let eb = before.length - 1,
    ea = after.length - 1;
  while (eb >= s && ea >= s && before[eb] === after[ea]) eb--, ea--;
  const lines = [
    ...before.slice(s, eb + 1).map((l) => ["del", "- " + l]),
    ...after.slice(s, ea + 1).map((l) => ["add", "+ " + l]),
  ];
  const shown = lines.slice(0, 40);
  return h(
    "pre",
    { className: "approval-diff" },
    h("div", { className: "path" }, `${a.path ?? ""}${a.before === null ? " (nouveau fichier)" : `, ligne ${s + 1}`}`),
    ...shown.map(([k, l]) => h("div", { className: k }, l)),
    lines.length > shown.length ? h("div", { className: "more" }, `… ${lines.length - shown.length} lignes de plus : « Voir le diff »`) : null,
  );
}

function changesBar(d: SessionData): HTMLElement | null {
  const pending = pendingChanges(d);
  if (!pending.length) return null;
  const ids = pending.flatMap((p) => p.ids);
  const running = d.agent.running;
  return h(
    "div",
    { className: "changes" },
    h(
      "div",
      { className: "changes-head" },
      h("span", {}, `${pending.length} fichier${pending.length > 1 ? "s" : ""} modifié${pending.length > 1 ? "s" : ""} par l'agent`),
      h("button", { className: "secondary small", disabled: running, title: running ? "Arrêter l'agent d'abord" : undefined, onClick: () => send({ type: "review", ids, accept: false }) }, "Tout annuler"),
      h("button", { className: "small", onClick: () => send({ type: "review", ids, accept: true }) }, "Tout accepter"),
    ),
    ...pending.map((p) =>
      h(
        "div",
        { className: "change" },
        h("button", { className: "link", title: "Voir les modifications", onClick: () => send({ type: "showChangeDiff", path: p.path }) }, p.path),
        h("span", { className: "kind" }, { create: "créé", modify: "modifié", delete: "supprimé", rename: "renommé" }[p.kind] ?? p.kind),
      ),
    ),
  );
}

function processesBar(d: SessionData): HTMLElement | null {
  if (!d.processes?.length) return null;
  return h(
    "div",
    { className: "processes" },
    ...d.processes.map((p) =>
      h(
        "span",
        { className: `process ${p.running ? "on" : "off"}`, title: `${p.command}\nPID ${p.pid}` },
        h("b", {}, p.name),
        h("span", { className: "state" }, p.running ? (p.inspect_port ? "en cours, pilotable" : "en cours") : `arrêté (${p.exit_code ?? "?"})`),
        h("button", { className: "secondary small", title: p.running ? `Arrêter ${p.name}` : "Retirer", onClick: () => send({ type: "stopProcess", name: p.name }) }, p.running ? "Arrêter" : "Retirer"),
      ),
    ),
  );
}

function renderLive(d: SessionData) {
  live.replaceChildren();
  const a = d.agent;
  if (!a.running) return;
  if (a.reasoning) live.append(h("details", { className: "reasoning", open: !a.content }, h("summary", {}, "Réflexion…"), h("pre", {}, a.reasoning)));
  if (a.content) live.append(markdown(a.content));
  if (!a.approvals.length) live.append(h("div", { className: "activity" }, h("span", { className: "spinner" }), a.activity || "L'agent travaille…"));
}

function header(): HTMLElement {
  const d = state.data;
  const mode = (d?.session.settings.permission_mode ?? state.hello?.settings.permission_mode ?? "ask") as string;
  return h(
    "div",
    { className: "header" },
    h("button", { className: "session-name", title: "Changer de session", onClick: () => send({ type: "chooseSession" }) }, d ? d.session.name : "Aucune session", " ▾"),
    d
      ? h(
          "select",
          {
            title: "Autorisations de cette session",
            "aria-label": "Autorisations",
            onChange: (e: Event) => send({ type: "setMode", mode: (e.target as HTMLSelectElement).value as any }),
          },
          h("option", { value: "ask", selected: mode === "ask" }, "Tout valider"),
          h("option", { value: "auto_edit", selected: mode === "auto_edit" }, "Modifications automatiques"),
          h("option", { value: "auto", selected: mode === "auto" }, "Automatique (sauf risques)"),
        )
      : null,
  );
}

function welcome(): HTMLElement {
  const s = state.hello?.settings;
  return h(
    "div",
    { className: "welcome" },
    h("p", {}, "L'agent de Ferrite travaille dans le dossier ouvert, avec votre modèle local."),
    s ? h("p", { className: "dim" }, `Modèle : ${s.model} sur ${s.base_url}`) : null,
    state.hello?.mcp.length ? h("p", { className: "dim" }, `Outils externes : ${state.hello.mcp.join(", ")}`) : null,
    h(
      "p",
      { className: "dim" },
      state.hello?.ferrite_settings
        ? "Réglages repris de l'application Ferrite (Paramètres)."
        : "Réglages par défaut : installer l'application Ferrite pour les modifier.",
    ),
  );
}

function render() {
  const d = state.data;
  const atBottom = follow;
  const body: (HTMLElement | null)[] = [];
  if (state.error) {
    body.push(
      h(
        "div",
        { className: "error" },
        h("div", {}, state.error),
        h("button", { className: "small", onClick: () => send({ type: "retry" }) }, "Réessayer"),
      ),
    );
  }
  if (!d || !d.messages.length) body.push(state.hello ? welcome() : null);
  if (d) {
    const byMessage = new Map<number, Operation[]>();
    for (const o of d.operations) byMessage.set(o.message_id, [...(byMessage.get(o.message_id) ?? []), o]);
    for (const m of d.messages) body.push(messageView(m, byMessage.get(m.id) ?? []));
    renderLive(d);
    body.push(live);
    for (const a of d.agent.approvals) {
      let el = approvalEls.get(a.id);
      if (!el) approvalEls.set(a.id, (el = approvalView(a)));
      body.push(el);
    }
    for (const id of approvalEls.keys()) if (!d.agent.approvals.some((a) => a.id === id)) approvalEls.delete(id);
  }
  scroller.replaceChildren(...(body.filter(Boolean) as HTMLElement[]));

  const running = !!d?.agent.running;
  const usage = state.usage
    ? h("span", { className: "usage", title: "Contexte utilisé par la dernière requête" }, `${Math.round((state.usage.prompt / state.usage.context) * 100)} % du contexte`)
    : null;
  const button = running
    ? h("button", { className: "stop", onClick: () => send({ type: "stop" }) }, "Arrêter")
    : h("button", { onClick: submit, disabled: !state.hello }, "Envoyer");
  input.disabled = !state.hello;
  app.replaceChildren(
    header(),
    scroller,
    ...(d ? [processesBar(d), changesBar(d)].filter(Boolean) as HTMLElement[] : []),
    h("div", { className: "composer" }, input, h("div", { className: "composer-foot" }, usage ?? h("span"), button)),
  );
  follow = atBottom || running;
  toBottom();
}

window.addEventListener("message", (e: MessageEvent<ToView>) => {
  const m = e.data;
  if (m.type === "state") {
    const hadApprovals = state.data?.agent.approvals.length ?? 0;
    state = m.state;
    if ((state.data?.agent.approvals.length ?? 0) > hadApprovals) follow = true;
    render();
  } else if (m.type === "event" && state.data) {
    state = { ...state, data: applyEvent(state.data, m.event) };
    renderLive(state.data!);
    toBottom();
  } else if (m.type === "prefill") {
    input.value = m.text + (input.value && !m.text.includes(input.value) ? input.value : "");
    vscode.setState({ draft: input.value });
    input.focus();
    input.setSelectionRange(input.value.length, input.value.length);
  }
});

render();
send({ type: "ready" });

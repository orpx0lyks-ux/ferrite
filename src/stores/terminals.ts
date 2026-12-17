// Terminaux : les instances xterm vivent hors de React et survivent aux changements d'onglet.

import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import { create } from "zustand";
import { api } from "../services/ipc";
import type { Shell } from "../types";
import { report, useApp } from "./app";

interface Instance {
  term: Terminal;
  fit: FitAddon;
  element: HTMLDivElement;
}

export interface TerminalTab {
  /** Clé locale ; l'identifiant Rust n'est connu qu'après le démarrage. */
  key: string;
  id: string | null;
  session: string;
  shell: Shell;
  title: string;
  exit: number | null;
}

interface TerminalStore {
  tabs: TerminalTab[];
  active: Record<string, string>;
  create: (shell: Shell) => Promise<void>;
  close: (key: string) => void;
  closeSession: (session: string) => void;
  activate: (session: string, key: string) => void;
}

export const instances = new Map<string, Instance>();
let seq = 0;

const theme = {
  background: "#1b1c1f", foreground: "#d4d6da", cursor: "#e0975f", selectionBackground: "#4a3a2d",
  black: "#2b2d31", red: "#d9776c", green: "#8fb573", yellow: "#d6b47c", blue: "#7ba3c9", magenta: "#b893c4",
  cyan: "#7fb8b5", white: "#d4d6da", brightBlack: "#6b7079", brightRed: "#e8958b", brightGreen: "#a9cc8f",
  brightYellow: "#e6ca98", brightBlue: "#9abbd9", brightMagenta: "#ccaed6", brightCyan: "#9ccfcc", brightWhite: "#f0f1f3",
};

export const useTerminals = create<TerminalStore>()((set, get) => {
  const patch = (key: string, p: Partial<TerminalTab>) =>
    set((s) => ({ tabs: s.tabs.map((t) => (t.key === key ? { ...t, ...p } : t)) }));
  const idOf = (key: string) => get().tabs.find((t) => t.key === key)?.id;

  return {
    tabs: [],
    active: {},

    create: async (shell) => {
      const session = useApp.getState().session?.id;
      if (!session) return;
      const key = `t${++seq}`;
      const term = new Terminal({
        theme, fontFamily: "'Cascadia Code', 'Cascadia Mono', Consolas, monospace",
        fontSize: useApp.getState().settings?.font_size ?? 13, cursorBlink: true, scrollback: 10000,
        windowsPty: { backend: "conpty", buildNumber: 26100 },
      });
      const fit = new FitAddon();
      term.loadAddon(fit);
      const element = document.createElement("div");
      element.className = "xterm-host";
      instances.set(key, { term, fit, element });

      // Ctrl+C copie s'il y a une sélection, sinon interrompt ; Ctrl+V colle.
      term.attachCustomKeyEventHandler((e) => {
        if (e.type !== "keydown" || !e.ctrlKey || e.altKey) return true;
        const k = e.key.toLowerCase();
        if (k === "c" && (e.shiftKey || term.hasSelection())) {
          void navigator.clipboard.writeText(term.getSelection());
          term.clearSelection();
          e.preventDefault();
          return false;
        }
        // Laisse le navigateur produire l'événement « paste » que xterm gère lui-même.
        return k !== "v";
      });

      const name = shell === "cmd" ? "CMD" : "PowerShell";
      const n = get().tabs.filter((t) => t.session === session && t.shell === shell).length;
      set((s) => ({
        tabs: [...s.tabs, { key, id: null, session, shell, title: n ? `${name} ${n + 1}` : name, exit: null }],
        active: { ...s.active, [session]: key },
      }));
      // Laisse React insérer l'élément pour mesurer la taille réelle.
      await new Promise((r) => requestAnimationFrame(() => setTimeout(r, 30)));
      try {
        const t = await api.terminalCreate(session, shell, term.cols, term.rows, (d) => {
          if (d instanceof ArrayBuffer) term.write(new Uint8Array(d));
          else {
            patch(key, { exit: d.exit });
            term.write(`\r\n\x1b[90m[Processus terminé, code ${d.exit}]\x1b[0m\r\n`);
          }
        });
        if (!get().tabs.some((x) => x.key === key)) return void api.terminalClose(t.id);
        patch(key, { id: t.id });
        term.onData((data) => {
          if (get().tabs.find((x) => x.key === key)?.exit === null) void api.terminalWrite(t.id, data).catch(() => {});
        });
        term.onResize(({ cols, rows }) => void api.terminalResize(t.id, cols, rows).catch(() => {}));
        void api.terminalResize(t.id, term.cols, term.rows).catch(() => {});
        term.focus();
      } catch (e) {
        report(e);
        get().close(key);
      }
    },

    close: (key) => {
      const id = idOf(key);
      if (id) void api.terminalClose(id).catch(() => {});
      instances.get(key)?.term.dispose();
      instances.get(key)?.element.remove();
      instances.delete(key);
      set((s) => {
        const tab = s.tabs.find((t) => t.key === key);
        const tabs = s.tabs.filter((t) => t.key !== key);
        const active = { ...s.active };
        if (tab && active[tab.session] === key) {
          const next = tabs.findLast((t) => t.session === tab.session);
          if (next) active[tab.session] = next.key;
          else delete active[tab.session];
        }
        return { tabs, active };
      });
    },

    closeSession: (session) => get().tabs.filter((t) => t.session === session).forEach((t) => get().close(t.key)),
    activate: (session, key) => set((s) => ({ active: { ...s.active, [session]: key } })),
  };
});

import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect } from "react";
import { installNavigation } from "../services/monaco";
import { useAgent } from "../stores/agent";
import { flushUiState, useApp } from "../stores/app";
import { useEditor } from "../stores/editor";
import { useBrowser } from "../stores/browser";
import type { AgentEvent, BrowserEvent } from "../types";

let installed = false;

/** Abonnements valables pour toute la durée de vie de la fenêtre. */
export function useAppEvents() {
  useEffect(() => {
    if (!installed) {
      installed = true;
      installNavigation({
        sessionId: () => useApp.getState().session?.id ?? null,
        open: (path, at) => useEditor.getState().openFile(path, at),
      });
    }
    const agent = listen<{ session_id: string; event: AgentEvent }>("agent", (e) =>
      useAgent.getState().receive(e.payload.session_id, e.payload.event),
    );
    const browser = listen<BrowserEvent>("browser", (e) => useBrowser.getState().receive(e.payload));
    // Les brouillons sont conservés : fermer ne demande donc jamais d'enregistrer.
    const win = getCurrentWindow();
    const close = win.onCloseRequested(async (e) => {
      e.preventDefault();
      await Promise.race([flushUiState(), new Promise((r) => setTimeout(r, 2000))]);
      await win.destroy();
    });
    const onKey = (e: KeyboardEvent) => {
      if (!e.ctrlKey || e.altKey) return;
      const app = useApp.getState();
      const ed = useEditor.getState();
      const k = e.key.toLowerCase();
      const inTerminal = (e.target as HTMLElement).closest?.(".xterm");
      const run = (f: () => void) => {
        e.preventDefault();
        e.stopPropagation();
        f();
      };
      // Le terminal garde ses propres raccourcis (Ctrl+W, Ctrl+P, Ctrl+S…).
      if (inTerminal || app.dialog) return;
      if (k === "s" && e.shiftKey) run(() => void ed.saveAll());
      else if (k === "s") run(() => ed.active && void ed.save(ed.active));
      else if (k === "w") run(() => ed.active && void ed.requestClose(ed.active));
      else if (k === "p" && app.session) run(() => useApp.setState({ modal: "quick-open" }));
      else if (k === "f" && e.shiftKey && app.session) run(app.openSearch);
      else if (k === "n" && !e.shiftKey) run(() => useApp.setState({ modal: "new-session" }));
      else if (k === "r" || k === "j") e.preventDefault(); // rechargement et téléchargements de WebView2
    };
    const onMenu = (e: MouseEvent) => {
      if (!(e.target as HTMLElement).closest("input, textarea, .monaco-editor, .selectable")) e.preventDefault();
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("contextmenu", onMenu);
    return () => {
      void agent.then((f) => f());
      void browser.then((f) => f());
      void close.then((f) => f());
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("contextmenu", onMenu);
    };
  }, []);
}

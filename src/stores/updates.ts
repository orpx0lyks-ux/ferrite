// Mises à jour de l'application : vérification au démarrage et installation à la demande.

import { Channel, invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import { errorOf } from "../services/ipc";
import { useApp } from "./app";

export interface UpdateInfo {
  current: string;
  version: string;
  notes: string;
  date: string | null;
}

type Progress = { type: "started"; total: number | null } | { type: "chunk"; received: number } | { type: "installing" };

interface UpdateStore {
  available: UpdateInfo | null;
  checking: boolean;
  /** Avancement de l'installation, de 0 à 1 ; `null` hors installation. */
  progress: number | null;
  error: string;
  lastCheck: number;
  check: (manual?: boolean) => Promise<void>;
  install: () => Promise<void>;
}

export const useUpdates = create<UpdateStore>()((set, get) => ({
  available: null,
  checking: false,
  progress: null,
  error: "",
  lastCheck: 0,

  check: async (manual = false) => {
    if (get().checking || get().progress !== null) return;
    set({ checking: true, error: "" });
    try {
      const available = await invoke<UpdateInfo | null>("update_check");
      set({ available, lastCheck: Date.now() });
      if (manual && !available) useApp.getState().toast("Ferrite est à jour");
    } catch (e) {
      // Hors ligne au démarrage : rien à signaler. Sur demande, l'erreur est montrée.
      set({ error: errorOf(e).message, lastCheck: Date.now() });
    } finally {
      set({ checking: false });
    }
  },

  install: async () => {
    const { available } = get();
    if (!available) return;
    const ok = await useApp.getState().ask({
      title: `Installer Ferrite ${available.version} ?`,
      body: `${available.notes ? available.notes + "\n\n" : ""}Ferrite va se fermer pendant l'installation, puis redémarrer. Les sessions et brouillons sont conservés.`,
      confirm: "Installer et redémarrer",
    });
    if (!ok) return;
    let total: number | null = null;
    const channel = new Channel<Progress>((p) => {
      if (p.type === "started") total = p.total;
      else if (p.type === "chunk") set({ progress: total ? Math.min(0.99, p.received / total) : 0 });
      else set({ progress: 1 });
    });
    set({ progress: 0, error: "" });
    try {
      const { flushUiState } = await import("./app");
      await flushUiState();
      await invoke("update_install", { onProgress: channel });
    } catch (e) {
      set({ progress: null, error: errorOf(e).message });
      useApp.getState().toast(errorOf(e).message, "error");
    }
  },
}));

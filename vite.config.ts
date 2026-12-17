import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
  worker: { format: "es" },
  build: {
    // WebView2 est toujours à jour : inutile de transpiler pour d'anciens navigateurs.
    target: "chrome120",
    // Monaco est embarqué en entier et chargé depuis le disque local.
    chunkSizeWarningLimit: 8000,
  },
});

// Accès typé aux commandes Rust. Aucun autre fichier n'appelle `invoke` directement.

import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  AppError, AppSettings, Bounds, Change, Commit, Decision, Entry, FsChange, GitStatus, SearchMatch, SearchOptions,
  Session, SessionData, Shell, TextFile, ProcessInfo, ModelServerInfo, CatalogModel } from "../types";

export const api = {
  settingsGet: () => invoke<AppSettings>("settings_get"),
  settingsSave: (settings: AppSettings) => invoke<void>("settings_save", { settings }),
  models: (baseUrl: string) => invoke<string[]>("ai_models", { baseUrl }),
  modelServerStatus: () => invoke<ModelServerInfo>("model_server_status"),
  modelServerStart: () => invoke<ModelServerInfo>("model_server_start"),
  modelServerStop: () => invoke<ModelServerInfo>("model_server_stop"),
  modelCatalog: () => invoke<CatalogModel[]>("model_catalog"),
  modelDownload: (id: string) => invoke<string>("model_download", { id }),
  modelDownloadCancel: (id: string) => invoke<void>("model_download_cancel", { id }),
  mcpTest: (command: string) => invoke<{ server: string; tools: string[] }>("mcp_test", { command }),

  sessionList: (query: string) => invoke<Session[]>("session_list", { query }),
  sessionCreate: (name: string, workspace: string) => invoke<Session>("session_create", { name, workspace }),
  sessionOpen: (id: string, onChange: (c: FsChange) => void) =>
    invoke<SessionData>("session_open", { id, onChange: new Channel<FsChange>(onChange) }),
  sessionRename: (id: string, name: string) => invoke<void>("session_rename", { id, name }),
  sessionDelete: (id: string) => invoke<void>("session_delete", { id }),
  sessionSaveUi: (id: string, state: unknown) => invoke<void>("session_save_ui", { id, state }),
  sessionSaveSettings: (id: string, settings: unknown) => invoke<void>("session_save_settings", { id, settings }),

  list: (session: string, path: string) => invoke<Entry[]>("fs_list", { session, path }),
  read: (session: string, path: string) => invoke<TextFile>("fs_read", { session, path }),
  save: (session: string, path: string, content: string, encoding: string, expected: string | null) =>
    invoke<string>("fs_save", { session, path, content, encoding, expected }),
  create: (session: string, path: string, isDir: boolean) => invoke<void>("fs_create", { session, path, isDir }),
  rename: (session: string, from: string, to: string) => invoke<void>("fs_rename", { session, from, to }),
  remove: (session: string, path: string) => invoke<void>("fs_delete", { session, path }),
  search: (session: string, query: string, options: SearchOptions) =>
    invoke<{ matches: SearchMatch[]; truncated: boolean }>("fs_search", { session, query, options }),
  find: (session: string, pattern: string) => invoke<string[]>("fs_find", { session, pattern }),

  format: (session: string, path: string, content: string) =>
    invoke<string>("code_format", { session, path, content }),
  definitions: (session: string, path: string, symbol: string) =>
    invoke<SearchMatch[]>("code_definitions", { session, path, symbol }),
  references: (session: string, symbol: string) => invoke<SearchMatch[]>("code_references", { session, symbol }),

  send: (session: string, text: string) => invoke<void>("agent_send", { session, text }),
  compact: (session: string) => invoke<void>("agent_compact", { session }),
  webSearch: (session: string, query: string) => invoke<void>("agent_web_search", { session, query }),
  stop: (session: string) => invoke<void>("agent_stop", { session }),
  decide: (id: string, decision: Decision) => invoke<void>("agent_decide", { id, decision }),
  processes: (session: string) => invoke<ProcessInfo[]>("agent_processes", { session }),
  processStop: (session: string, name: string) => invoke<ProcessInfo[]>("agent_process_stop", { session, name }),
  changeDiff: (session: string, path: string) =>
    invoke<{ before: string; after: string }>("change_diff", { session, path }),
  changeReview: (session: string, ids: string[], accept: boolean) =>
    invoke<Change[]>("change_review", { session, ids, accept }),

  terminalCreate: (
    session: string, shell: Shell, cols: number, rows: number, onOutput: (d: ArrayBuffer | { exit: number }) => void,
  ) =>
    invoke<{ id: string }>("terminal_create", {
      session, shell, cols, rows, onOutput: new Channel<ArrayBuffer | { exit: number }>(onOutput),
    }),
  terminalWrite: (id: string, data: string) => invoke<void>("terminal_write", { id, data }),
  terminalResize: (id: string, cols: number, rows: number) => invoke<void>("terminal_resize", { id, cols, rows }),
  terminalClose: (id: string) => invoke<void>("terminal_close", { id }),

  browserOpen: (tab: string, url: string, bounds: Bounds) => invoke<void>("browser_open", { tab, url, bounds }),
  browserAction: (tab: string, action: "back" | "forward" | "reload" | "close") =>
    invoke<void>("browser_action", { tab, action }),
  browserLayout: (tab: string | null, bounds: Bounds | null) => invoke<void>("browser_layout", { tab, bounds }),

  gitStatus: (session: string) => invoke<GitStatus>("git_status", { session }),
  gitInit: (session: string) => invoke<void>("git_init", { session }),
  gitFileDiff: (session: string, path: string, oldPath: string | null) =>
    invoke<{ before: string; after: string }>("git_file_diff", { session, path, oldPath }),
  gitLog: (session: string) => invoke<Commit[]>("git_log", { session }),
  gitShow: (session: string, hash: string) => invoke<string>("git_show", { session, hash }),
  gitStage: (session: string, paths: string[], stage: boolean) =>
    invoke<void>("git_stage", { session, paths, stage }),
  gitCommit: (session: string, message: string) => invoke<string>("git_commit", { session, message }),
  gitIdentity: (session: string, name: string, email: string) =>
    invoke<void>("git_identity", { session, name, email }),
};

export function errorOf(e: unknown): AppError {
  if (e && typeof e === "object" && "message" in e) {
    return { kind: "error", ...(e as Partial<AppError>), message: String((e as AppError).message) };
  }
  return { kind: "error", message: String(e) };
}

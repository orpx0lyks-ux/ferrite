// Miroir des structures Rust sérialisées (voir src-tauri/src).

export type PermissionMode = "ask" | "auto_edit" | "auto";
export type ToolMode = "auto" | "native" | "prompt";

export interface AiSettings {
  base_url: string;
  model: string;
  temperature: number;
  top_p: number;
  context_size: number;
  max_tokens: number;
  streaming: boolean;
  tool_mode: ToolMode;
  permission_mode: PermissionMode;
  max_steps: number;
  command_timeout_s: number;
  instructions: string;
  test_browser_visible: boolean;
  agent_desktop: boolean;
}

export interface McpServer {
  name: string;
  command: string;
  enabled: boolean;
}

export interface AppSettings {
  ai: AiSettings;
  mcp_servers: McpServer[];
  auto_save: boolean;
  auto_save_delay_ms: number;
  format_on_save: boolean;
  font_size: number;
  default_shell: Shell;
  trusted_dirs: string[];
  model_autostart: boolean;
  model_file: string;
  model_server: string;
  models_dir: string;
}

/** Modèle du catalogue de Ferrite. */
export interface CatalogModel {
  id: string;
  label: string;
  description: string;
  repo: string;
  size: number;
  /** Fichier principal s'il est présent. */
  path: string | null;
  temperature: number;
  top_p: number;
  context_size: number;
  download: {
    phase: "download" | "verify" | "done" | "failed" | "cancelled";
    file: string;
    done: number;
    total: number;
    speed: number;
    message: string;
  } | null;
}

/** Serveur du modèle démarré par Ferrite. */
export type ModelServerInfo = { log: string } & (
  | { state: "off" | "external" }
  | { state: "starting" | "ready"; model: string }
  | { state: "failed"; message: string }
);

export type Shell = "powershell" | "cmd";

export interface Session {
  id: string;
  name: string;
  workspace: string;
  created_at: number;
  last_activity: number;
  status: "idle" | "running" | "interrupted" | "done" | "error";
  settings: Partial<AiSettings>;
  ui_state: Partial<UiState>;
}

/** État d'interface restauré à la reprise d'une session. */
export interface UiState {
  open: string[];
  active: string | null;
  views: Record<string, { line: number; column: number }>;
  drafts: Record<string, Draft>;
  right_tab: RightTab;
  expanded: string[];
  browser: { urls: string[]; active: number };
  input: string;
}

export interface Draft {
  content: string;
  hash: string;
  encoding: string;
}

export type RightTab = "explorer" | "open" | "terminal" | "browser" | "git";

export interface ToolCall {
  id: string;
  name: string;
  arguments: Record<string, unknown>;
}

export interface Message {
  id: number;
  role: "user" | "assistant" | "tool" | "notice" | "summary";
  content: string;
  reasoning: string;
  tool_calls: ToolCall[];
  tool_call_id: string | null;
  created_at: number;
}

export interface Operation {
  id: string;
  message_id: number;
  call_id: string;
  tool: string;
  args: Record<string, unknown>;
  status: "waiting" | "running" | "done" | "error" | "rejected" | "cancelled";
  summary: string;
  result: string;
  started_at: number;
  finished_at: number | null;
}

export interface Change {
  id: string;
  operation_id: string;
  kind: "create" | "modify" | "delete" | "rename";
  path: string;
  new_path: string | null;
  status: "applied" | "accepted" | "reverted";
  created_at: number;
}

export interface ApprovalRequest {
  id: string;
  operation_id: string;
  kind: "edit" | "rename" | "delete" | "command" | "commit" | "external";
  title: string;
  detail: string;
  risk: "safe" | "normal" | "dangerous";
  reason: string | null;
  path: string | null;
  before: string | null;
  after: string | null;
  folders?: string[];
}

export type Decision = { decision: "approve" | "approve_always" } | { decision: "reject"; reason: string };

export interface Snapshot {
  running: boolean;
  content: string;
  reasoning: string;
  activity: string;
  approvals: ApprovalRequest[];
  /** Messages envoyés pendant le travail de l'agent, pas encore intégrés. */
  pending: number[];
}

/** Programme lancé en arrière-plan par l'agent. */
export interface ProcessInfo {
  name: string;
  command: string;
  pid: number;
  running: boolean;
  exit_code: number | null;
  inspect_port: number | null;
  started_at: number;
}

export interface SessionData {
  session: Session;
  messages: Message[];
  operations: Operation[];
  changes: Change[];
  agent: Snapshot;
  processes: ProcessInfo[];
  available: boolean;
}

export type AgentEvent =
  | { type: "message"; message: Message }
  | { type: "delta"; content: string; reasoning: string }
  | { type: "activity"; label: string }
  | { type: "operation"; operation: Operation }
  | { type: "operation_output"; id: string; chunk: string }
  | { type: "approval"; request: ApprovalRequest }
  | { type: "approval_resolved"; id: string }
  | { type: "change"; change: Change }
  | { type: "usage"; prompt_tokens: number; completion_tokens: number; context_size: number }
  | { type: "pending"; ids: number[] }
  | { type: "processes"; list: ProcessInfo[] }
  | { type: "finished"; status: Session["status"] };

export interface FsChange {
  paths: string[];
  git: boolean;
}

export interface Entry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
}

export interface TextFile {
  content: string;
  encoding: string;
  hash: string;
}

export interface SearchMatch {
  path: string;
  line: number;
  column: number;
  length: number;
  text: string;
}

export interface SearchOptions {
  regex: boolean;
  case_sensitive: boolean;
  whole_word: boolean;
  glob: string | null;
}

export interface GitFile {
  path: string;
  old_path: string | null;
  index: string;
  worktree: string;
}

export interface GitStatus {
  is_repo: boolean;
  branch: string;
  files: GitFile[];
}

export interface Commit {
  hash: string;
  author: string;
  date: number;
  subject: string;
}

export interface Bounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

export type BrowserEvent =
  | { type: "navigated"; tab: string; url: string; loading: boolean }
  | { type: "title"; tab: string; title: string }
  | { type: "new_tab"; url: string }
  | { type: "download_blocked"; url: string };

export interface AppError {
  kind: "denied" | "conflict" | "cancelled" | "error";
  message: string;
}

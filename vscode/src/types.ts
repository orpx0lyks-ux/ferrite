// Données échangées avec ferrite-agent (mêmes formes que l'application Ferrite).

export interface AiSettings {
  base_url: string;
  model: string;
  context_size: number;
  permission_mode: "ask" | "auto_edit" | "auto";
  [k: string]: unknown;
}

export interface Session {
  id: string;
  name: string;
  workspace: string;
  created_at: number;
  last_activity: number;
  status: "idle" | "running" | "interrupted" | "done" | "error";
  settings: Partial<AiSettings>;
}

export interface ToolCall {
  id: string;
  name: string;
  arguments: Record<string, unknown>;
}

export interface Message {
  id: number;
  role: "user" | "assistant" | "tool" | "notice";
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
}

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
  | { type: "processes"; list: ProcessInfo[] }
  | { type: "finished"; status: string };

export interface Hello {
  version: string;
  workspace: string;
  settings: AiSettings;
  mcp: string[];
  ferrite_settings: boolean;
}

/** État complet envoyé à la vue. */
export interface ViewState {
  hello: Hello | null;
  error: string;
  sessions: Session[];
  data: SessionData | null;
  usage: { prompt: number; context: number } | null;
}

/** Messages de la vue vers l'extension. */
export type FromView =
  | { type: "ready" }
  | { type: "send"; text: string }
  | { type: "stop" }
  | { type: "decide"; id: string; decision: Decision }
  | { type: "showApprovalDiff"; id: string }
  | { type: "showChangeDiff"; path: string }
  | { type: "review"; ids: string[]; accept: boolean }
  | { type: "openSession"; id: string }
  | { type: "newSession" }
  | { type: "chooseSession" }
  | { type: "setMode"; mode: "ask" | "auto_edit" | "auto" }
  | { type: "openFile"; path: string }
  | { type: "stopProcess"; name: string }
  | { type: "retry" };

/** Messages de l'extension vers la vue. */
export type ToView =
  | { type: "state"; state: ViewState }
  | { type: "event"; event: AgentEvent }
  | { type: "prefill"; text: string };

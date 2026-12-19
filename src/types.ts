// Mirrors the Rust model (src-tauri/src/model.rs). Keep in sync.

export type ProjectState = "idle" | "running" | "paused" | "blocked" | "finished" | "interrupted";
export type TaskStatus =
  | "draft" | "queued" | "building" | "awaiting_testing" | "testing"
  | "needs_fixes" | "passed" | "blocked" | "paused" | "cancelled";
export type RunStatus = "starting" | "running" | "succeeded" | "failed" | "cancelled" | "interrupted" | "usage_limited";
export type Role = "orchestrator" | "builder" | "tester";

export interface Project {
  id: string; slot: number; name: string; path: string; state: ProjectState;
  blocked_reason: string | null; instructions: string; progress_summary: string;
  builder_session_id: string | null; tester_session_id: string | null;
  allowed_commands: string[]; iteration_count: number; last_dispatch_at: string | null;
  current_activity: string | null; created_at: string;
}

export interface Task {
  id: string; project_id: string; key: string; title: string; description: string;
  acceptance_criteria: string[]; status: TaskStatus; resume_status: TaskStatus | null;
  priority: number; depends_on: string[]; test_first: boolean; test_phase: "test_first" | "validate";
  prd_version: number; attempts: number; identical_failures: number; last_failure_sig: string | null;
  notes: string; feedback: string; blocked_reason: string | null; validation_stale: boolean;
  pending_revision: unknown; interrupted: boolean; created_at: string; updated_at: string;
}

export interface Run {
  id: string; project_id: string; task_id: string | null; role: Role; phase: string | null;
  status: RunStatus; session_id: string | null; pid: number | null; started_at: string;
  ended_at: string | null; exit_code: number | null; error: string | null; summary: string | null;
  handoff: any; prd_version: number; changed_files: string[]; fingerprint_before: string | null;
  fingerprint_after: string | null; activity: string | null;
}

export interface Message {
  id: string; project_id: string; role: "user" | "assistant" | "event" | "error";
  content: string; actions: MessageAction[] | null;
  metrics: Metrics | null; created_at: string;
}

export interface MessageAction {
  name: string; ok: boolean; result: string;
  /** Arguments the model sent (newer replies only). */
  args?: Record<string, unknown> | null;
  /** e.g. `A1 "spec.pdf" lines 201-400, pages 13-25` (newer replies only). */
  detail?: string | null;
  /** True when Bench refused an identical repeat. */
  repeat?: boolean;
}

/** Why a lead reply stopped short of a normal finish. */
export type StopReason = "action_limit" | "repeat_reads" | "continuation_limit" | "output_limit" | "context_limit" | "unfinished_read";

export interface Metrics {
  total_ms?: number | null; load_ms?: number | null; prompt_tokens?: number | null; prompt_ms?: number | null;
  output_tokens?: number | null; output_ms?: number | null; tokens_per_sec?: number | null; model?: string | null;
  stop_reason?: StopReason | null;
}

export interface PrdVersion { project_id: string; version: number; content: string; author: string; change_note: string; created_at: string }

export interface Evidence {
  id: string; project_id: string; task_id: string | null; run_id: string; command: string; cwd: string;
  exit_code: number | null; passed: boolean; kind: string; output: string; artifacts: string[];
  observed: boolean; prd_version: number; fingerprint: string | null; stale: boolean; created_at: string;
}

export interface Activity { id: number; project_id: string | null; ts: string; level: string; text: string }
export interface RunEvent { id: number; run_id: string; ts: string; kind: string; text: string; raw: string | null }
export interface Question { id: string; project_id: string; question: string; status: string; created_at: string }
export interface Decision { id: string; project_id: string; kind: string; text: string; created_at: string }

export type Waiting =
  | { kind: "working" | "claude_slot" | "tester_slot" | "claude_usage" | "dependencies" | "clarification" | "iteration_limit" | "paused" | "nothing_queued" }
  | { kind: "workspace_overlap"; detail: string };

export interface SlotSummary {
  project: Project;
  counts: Partial<Record<TaskStatus, number>>;
  total_tasks: number;
  passed_tasks: number;
  current_task: { key: string; title: string; status: TaskStatus } | null;
  active_run: { role: Role; activity: string | null; started_at: string; task_id: string | null } | null;
  orchestrator_busy: boolean;
  orchestrator_queued: boolean;
  open_questions: number;
  prd_version: number;
  waiting: Waiting | null;
  recent: Activity[];
}

export interface QueueStatus {
  inference_active: string | null;
  inference_waiting: number;
  claude_active: number;
  tester_active: number;
  limits: { max_inference: number; max_claude_workers: number; max_testers: number; playwright_workers: number };
  paused_all: boolean;
  claude_hold: { message: string; resets_at: number | null; since: string } | null;
  rate: { status: string; limit_type: string | null; utilization: number | null; resets_at: number | null; observed_at: string } | null;
  waiting: { project_id: string; waiting: Waiting }[];
}

export interface Dashboard {
  app_name: string;
  slots: (SlotSummary | null)[];
  queue: QueueStatus;
  activity: Activity[];
}

export interface WorkspaceInfo {
  path: string; exists: boolean; is_empty: boolean; is_git: boolean; git_branch: string | null;
  uncommitted_changes: number | null; instruction_files: string[]; instructions_excerpt: string;
  package_manager: string | null; scripts: Record<string, string>; detected_stack: string[];
  has_playwright: boolean; test_hints: string[];
}

export interface ProjectDetail {
  project: Project; workspace: WorkspaceInfo; messages: Message[]; prd: PrdVersion | null;
  prd_versions: PrdVersion[]; tasks: Task[]; runs: Run[]; evidence: Evidence[];
  questions: Question[]; decisions: Decision[]; activity: Activity[];
  orchestrator_busy: boolean; orchestrator_pending: number; waiting: Waiting | null;
  /** The reply streaming right now, if any (so a reopened workspace shows it). */
  streaming?: { id: string; text: string } | null;
  attachments?: Attachment[];
  /** [task_id, attachment_id] links set by the lead. */
  task_attachments?: [string, string][];
  /** [message_id, attachment_id]: files sent with each message. */
  message_attachments?: [string, string][];
  /** Whether the selected lead model can view images (null = not checked yet). */
  lead_vision?: boolean | null;
}

export type AttachmentStatus = "processing" | "ready" | "needs_ocr" | "unsupported" | "error";

export interface Attachment {
  id: string; project_id: string; ref_no: number; name: string; kind: string; mime: string;
  size_bytes: number; sha256: string; version: number; supersedes: string | null; superseded_by: string | null;
  status: AttachmentStatus; status_detail: string | null; source_path: string; stored_path: string;
  text_path: string | null; pages: number | null; lines: number | null; chars: number | null; truncated: boolean;
  outline: string; page_starts: number[]; in_context: boolean; message_id: string | null;
  lead_read: "none" | "overview" | "partial" | "full"; lead_read_detail: string | null;
  created_at: string; updated_at: string;
}

export interface AddAttachmentsResult {
  attachments: Attachment[];
  skipped: { path: string; reason: string }[];
}

export interface Settings {
  ollama_url: string; model: string | null; num_ctx: number; keep_alive: string; think: boolean;
  max_output_tokens: number; history_messages: number; max_inference: number; max_claude_workers: number;
  max_testers: number; playwright_workers: number; max_task_attempts: number; max_identical_failures: number;
  max_runs_per_project: number; claude_path: string | null; claude_model: string | null;
  orchestrator_review: boolean; worker_timeout_minutes: number;
}

export interface Diagnostics {
  ollama: {
    url: string; ok: boolean; version: string | null; error: string | null;
    models: { info: { name: string; size_bytes: number; parameter_size: string | null; family: string | null; quantization: string | null }; capabilities: string[]; context_length: number | null }[];
    loaded: { name: string; size_vram: number; context_length: number | null }[];
  };
  selected_model: string | null;
  claude: {
    found: boolean; path: string | null; version: string | null; logged_in: boolean | null; auth_method: string | null;
    subscription_type: string | null; api_provider: string | null; uses_subscription: boolean; api_key_in_env: boolean; problems: string[];
  };
  tools: { node: string | null; npx: string | null };
  data_dir: string;
  tool_path: string;
}

export interface TaskSpec {
  key?: string; title: string; description: string; acceptance_criteria: string[];
  depends_on: string[]; priority?: number; test_first?: boolean;
}

export interface BenchEvent { kind: string; project_id: string | null; payload: any }

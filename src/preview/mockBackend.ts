// DEVELOPMENT PREVIEW ONLY. Used when the UI is opened in a plain browser
// with ?preview (UI work and Playwright UI tests). It holds static sample
// data, never simulates agent progress over time, and the app shows a banner
// saying no models or agents are running.

import type { Attachment, BenchEvent, Dashboard, Message, Project, ProjectDetail, Settings, Task } from "../types";

const now = () => new Date().toISOString();
let listeners: ((e: BenchEvent) => void)[] = [];
const emit = (kind: string, project_id: string | null) => listeners.forEach((l) => l({ kind, project_id, payload: null }));

const baseProject = (slot: number, name: string, state: Project["state"]): Project => ({
  id: `preview-${slot}`, slot, name, path: `/Users/you/Projects/${name.toLowerCase().replace(/\s+/g, "-")}`, state,
  blocked_reason: null, instructions: "", progress_summary: "", builder_session_id: null, tester_session_id: null,
  allowed_commands: ["npm", "npx", "node"], iteration_count: 0, last_dispatch_at: null, current_activity: null, created_at: now(),
});

const task = (pid: string, key: string, title: string, status: Task["status"], deps: string[] = []): Task => ({
  id: `${pid}-${key}`, project_id: pid, key, title, description: "", acceptance_criteria: [`${title} works as described`],
  status, resume_status: null, priority: 2, depends_on: deps, test_first: false, test_phase: "validate", prd_version: 1,
  attempts: status === "needs_fixes" ? 1 : 0, identical_failures: 0, last_failure_sig: null, notes: "", feedback: status === "needs_fixes" ? "Failures:\n- Empty titles are accepted" : "",
  blocked_reason: null, validation_stale: false, pending_revision: null, interrupted: false, created_at: now(), updated_at: now(),
});

const state = {
  settings: {
    ollama_url: "http://127.0.0.1:11434", model: "qwen3:8b", num_ctx: 8192, keep_alive: "15m", think: false, max_output_tokens: 1536,
    history_messages: 16, max_inference: 1, max_claude_workers: 2, max_testers: 1, playwright_workers: 1, max_task_attempts: 3,
    max_identical_failures: 2, max_runs_per_project: 40, claude_path: null, claude_model: null, orchestrator_review: true, worker_timeout_minutes: 45,
  } as Settings,
  projects: [baseProject(0, "Reading List", "running"), baseProject(1, "Recipe Box", "idle")] as Project[],
  tasks: {} as Record<string, Task[]>,
  messages: {} as Record<string, Message[]>,
  prd: {} as Record<string, string>,
};
state.tasks["preview-0"] = [
  task("preview-0", "T1", "Book list page", "passed"),
  task("preview-0", "T2", "Add book form", "building", ["preview-0-T1"]),
  task("preview-0", "T3", "Mark as read", "queued", ["preview-0-T2"]),
];
state.tasks["preview-1"] = [];
state.prd["preview-0"] = "# Product Requirements\n\n## Product goal\nTrack books I want to read.\n\n## Acceptance criteria\n- I can add a book\n- I can mark it read\n";
state.messages["preview-0"] = [
  { id: "m1", project_id: "preview-0", role: "user", content: "A tiny reading list app for me.", actions: null, metrics: null, created_at: now() },
  { id: "m2", project_id: "preview-0", role: "assistant", content: "Sample reply: I drafted a PRD with three tasks.", actions: [{ name: "update_prd", ok: true, result: "PRD saved as v1." }], metrics: null, created_at: now() },
];
state.messages["preview-1"] = [];

// Static sample attachment rows (preview only: no file is read in the browser).
const sampleAtt = (ref: number, name: string, kind: string, status: Attachment["status"], extra: Partial<Attachment> = {}): Attachment => ({
  id: `att-${ref}`, project_id: "preview-0", ref_no: ref, name, kind, mime: "", size_bytes: 48_213, sha256: "", version: 1,
  supersedes: null, superseded_by: null, status, status_detail: null, source_path: `/Users/you/Downloads/${name}`, stored_path: "",
  text_path: null, pages: null, lines: null, chars: null, truncated: false, outline: "", page_starts: [], in_context: true,
  message_id: null, lead_read: "none", lead_read_detail: null, created_at: now(), updated_at: now(), ...extra,
});
const attachments: Record<string, Attachment[]> = {
  "preview-0": [
    sampleAtt(1, "reading-list-spec.docx", "docx", "ready", { lines: 42, message_id: "m1", lead_read: "full" }),
    sampleAtt(2, "old-scan.pdf", "pdf", "needs_ocr", { pages: 3, message_id: "m1", status_detail: "No text layer found (0 characters from 3 pages). This looks like a scanned or image-only PDF. Bench has no built-in OCR, so the lead can't read it." }),
  ],
};

function slot(p: Project) {
  const tasks = state.tasks[p.id] ?? [];
  const counts: Record<string, number> = {};
  tasks.forEach((t) => (counts[t.status] = (counts[t.status] ?? 0) + 1));
  const building = tasks.find((t) => t.status === "building");
  return {
    project: p, counts, total_tasks: tasks.length, passed_tasks: counts.passed ?? 0,
    current_task: building ? { key: building.key, title: building.title, status: building.status } : null,
    active_run: building && p.state === "running" ? { role: "builder" as const, activity: "Builder: Editing src/AddBook.tsx (sample)", started_at: now(), task_id: building.id } : null,
    orchestrator_busy: false, orchestrator_queued: false, open_questions: 0, prd_version: state.prd[p.id] ? 1 : 0, waiting: null, recent: [],
  };
}

function dashboard(): Dashboard {
  const slots: Dashboard["slots"] = [null, null, null];
  state.projects.forEach((p) => (slots[p.slot] = slot(p)));
  return {
    app_name: "Bench", slots,
    queue: { inference_active: null, inference_waiting: 0, claude_active: slots.filter((s) => s?.active_run).length, tester_active: 0, limits: { max_inference: 1, max_claude_workers: 2, max_testers: 1, playwright_workers: 1 }, paused_all: false, claude_hold: null, rate: null, waiting: [] },
    activity: [{ id: 1, project_id: "preview-0", ts: now(), level: "info", text: "Sample activity entry (preview)" }],
  };
}

function detail(id: string): ProjectDetail {
  const p = state.projects.find((x) => x.id === id);
  if (!p) throw new Error("project not found");
  return {
    project: p,
    workspace: { path: p.path, exists: true, is_empty: false, is_git: true, git_branch: "main", uncommitted_changes: 0, instruction_files: [], instructions_excerpt: "", package_manager: "npm", scripts: { test: "vitest run" }, detected_stack: ["node", "react"], has_playwright: true, test_hints: ["npm test"] },
    messages: state.messages[id] ?? [],
    prd: state.prd[id] ? { project_id: id, version: 1, content: state.prd[id], author: "orchestrator", change_note: "Initial draft", created_at: now() } : null,
    prd_versions: state.prd[id] ? [{ project_id: id, version: 1, content: "", author: "orchestrator", change_note: "Initial draft", created_at: now() }] : [],
    tasks: state.tasks[id] ?? [], runs: [], evidence: [], questions: [], decisions: [], activity: [],
    orchestrator_busy: false, orchestrator_pending: 0, waiting: null,
    attachments: attachments[id] ?? [], task_attachments: id === "preview-0" ? [["preview-0-T2", "att-1"]] : [],
    message_attachments: (attachments[id] ?? []).filter((a) => a.message_id).map((a) => [a.message_id!, a.id] as [string, string]), lead_vision: false,
  };
}

export async function invoke(cmd: string, args: Record<string, any> = {}): Promise<any> {
  switch (cmd) {
    case "get_dashboard": return dashboard();
    case "get_project": return detail(args.projectId);
    case "get_settings": return state.settings;
    case "save_settings": state.settings = args.settings; return state.settings;
    case "diagnostics": return {
      ollama: { url: state.settings.ollama_url, ok: true, version: "preview", error: null, models: [{ info: { name: "qwen3:8b", size_bytes: 5.2e9, parameter_size: "8.2B", family: "qwen3", quantization: "Q4_K_M" }, capabilities: ["completion", "tools"], context_length: 40960 }], loaded: [] },
      selected_model: state.settings.model,
      claude: { found: false, path: null, version: null, logged_in: null, auth_method: null, subscription_type: null, api_provider: null, uses_subscription: false, api_key_in_env: false, problems: ["Preview mode: Claude Code is not checked."] },
      tools: { node: null, npx: null }, data_dir: "(preview)", tool_path: "",
    };
    case "inspect_folder": return detail("preview-0").workspace;
    case "configure_project": {
      if (state.projects.some((p) => p.slot === args.slot)) throw new Error("that slot is already configured");
      const p = { ...baseProject(args.slot, args.name, "idle"), path: args.path };
      state.projects.push(p);
      state.tasks[p.id] = [];
      state.messages[p.id] = [];
      emit("dashboard_changed", null);
      return { project: p, warning: null };
    }
    case "send_message": {
      const list = (state.messages[args.projectId] ??= []);
      list.push({ id: `u${list.length}`, project_id: args.projectId, role: "user", content: args.text, actions: null, metrics: null, created_at: now() });
      list.push({ id: `a${list.length}`, project_id: args.projectId, role: "error", content: "Preview mode: no local model is connected, so the lead cannot reply.", actions: null, metrics: null, created_at: now() });
      emit("chat_message", args.projectId);
      return list[list.length - 2];
    }
    case "save_prd": state.prd[args.projectId] = args.content; emit("project_changed", args.projectId); return 1;
    case "pause_project": case "resume_project": case "start_building": case "stop_run": {
      const p = state.projects.find((x) => x.id === args.projectId)!;
      p.state = cmd === "pause_project" || cmd === "stop_run" ? "paused" : "running";
      emit("project_changed", args.projectId);
      return null;
    }
    case "retry_reply": throw new Error("Preview mode: no local model is connected.");
    case "pick_attachment_files": return ["/Users/you/Downloads/requirements.pdf"];
    case "add_attachments": throw new Error("Preview mode: files can't be read in the browser preview. Use the desktop app to attach files.");
    case "list_attachments": return attachments[args.projectId] ?? [];
    case "remove_attachment": case "restore_attachment": {
      const a = (attachments[args.projectId] ?? []).find((x) => x.id === args.attachmentId);
      if (a) a.in_context = cmd === "restore_attachment";
      emit("project_changed", args.projectId);
      return null;
    }
    case "get_run_events": return [];
    case "get_prd_version": return null;
    default: return null;
  }
}

export async function listen(cb: (e: BenchEvent) => void) {
  listeners.push(cb);
  return () => {
    listeners = listeners.filter((l) => l !== cb);
  };
}

export async function onDrop(_cb: (e: { type: "enter" | "over" | "drop" | "leave"; paths?: string[] }) => void) {
  return () => {};
}

export async function pickFolder() {
  return "/Users/you/Projects/new-idea";
}

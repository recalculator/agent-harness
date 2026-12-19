// User-facing words for roles and states. Theme-specific names live here.
import type { ProjectState, Role, RunStatus, TaskStatus, Waiting } from "../types";

export const ROLE_LABEL: Record<Role, string> = {
  orchestrator: "Lead",
  builder: "Builder",
  tester: "Tester",
};

export const ROLE_DESCRIPTION: Record<Role, string> = {
  orchestrator: "Local Qwen orchestrator: talks with you, keeps the PRD and tasks, routes work. Runs on this Mac.",
  builder: "Claude Code builder: implements tasks in the project folder. Uses your Claude subscription (cloud).",
  tester: "Claude Code tester: writes and runs tests, reports evidence. Uses your Claude subscription (cloud).",
};

export const PROJECT_STATE_LABEL: Record<ProjectState, string> = {
  idle: "Planning",
  running: "Working",
  paused: "Paused",
  blocked: "Blocked",
  finished: "Finished",
  interrupted: "Interrupted",
};

export const TASK_STATUS_LABEL: Record<TaskStatus, string> = {
  draft: "Draft",
  queued: "Queued",
  building: "Building",
  awaiting_testing: "Awaiting test",
  testing: "Testing",
  needs_fixes: "Needs fixes",
  passed: "Passed",
  blocked: "Blocked",
  paused: "Paused",
  cancelled: "Cancelled",
};

export const RUN_STATUS_LABEL: Record<RunStatus, string> = {
  starting: "Starting",
  running: "Running",
  succeeded: "Finished",
  failed: "Failed",
  cancelled: "Stopped",
  interrupted: "Interrupted",
  usage_limited: "Usage limit",
};

export function waitingLabel(w: Waiting | null | undefined, names: Record<string, string> = {}): string | null {
  if (!w) return null;
  switch (w.kind) {
    case "working": return null;
    case "claude_slot": return "Waiting for a free Claude worker";
    case "tester_slot": return "Waiting for the tester (one at a time)";
    case "claude_usage": return "Waiting for Claude usage to reset";
    case "dependencies": return "Waiting on blocked or unfinished prerequisite tasks";
    case "clarification": return "Waiting for your answer";
    case "iteration_limit": return "Run limit reached for this session";
    case "paused": return "Paused";
    case "nothing_queued": return null;
    case "workspace_overlap": return `Waiting: folder overlaps with ${names[w.detail] ?? "another project"}`;
  }
}

export function taskTone(s: TaskStatus): "good" | "active" | "bad" | "muted" | "warn" {
  if (s === "passed") return "good";
  if (s === "building" || s === "testing") return "active";
  if (s === "needs_fixes" || s === "blocked") return "bad";
  if (s === "paused" || s === "awaiting_testing") return "warn";
  return "muted";
}

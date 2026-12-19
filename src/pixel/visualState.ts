// Maps real backend state to what the pixel world shows. Pure and tested:
// animation is only ever derived from actual state, never invented.
import type { Role, SlotSummary, TaskStatus } from "../types";

export type AgentMode = "idle" | "working" | "queued" | "question" | "blocked" | "done" | "paused";

export interface AgentVisual {
  mode: AgentMode;
  tooltip: string;
}

export interface RoomVisual {
  configured: boolean;
  agents: Record<Role, AgentVisual>;
  notes: string[];
  animated: boolean;
}

export function noteKey(s: TaskStatus): string | null {
  switch (s) {
    case "passed": return "passed";
    case "building": case "testing": return "active";
    case "needs_fixes": return "failing";
    case "blocked": return "blocked";
    case "queued": case "awaiting_testing": case "paused": return "queued";
    case "draft": return "draft";
    case "cancelled": return null;
  }
}

const ORDER: TaskStatus[] = ["passed", "building", "testing", "needs_fixes", "awaiting_testing", "queued", "paused", "blocked", "draft"];

export function deriveRoom(slot: SlotSummary | null): RoomVisual {
  const idle = (t: string): AgentVisual => ({ mode: "idle", tooltip: t });
  if (!slot) {
    return { configured: false, agents: { orchestrator: idle(""), builder: idle(""), tester: idle("") }, notes: [], animated: false };
  }
  const p = slot.project;
  const run = slot.active_run;
  const activity = run?.activity ?? null;

  const lead: AgentVisual = slot.orchestrator_busy
    ? { mode: "working", tooltip: "Lead is writing a reply (local model)" }
    : slot.orchestrator_queued
      ? { mode: "queued", tooltip: "Lead is waiting for the local model" }
      : slot.open_questions > 0
        ? { mode: "question", tooltip: `Lead is waiting for your answer (${slot.open_questions} open question${slot.open_questions > 1 ? "s" : ""})` }
        : p.state === "blocked"
          ? { mode: "blocked", tooltip: `Blocked: ${p.blocked_reason ?? "needs your input"}` }
          : p.state === "finished"
            ? { mode: "done", tooltip: "Scope complete" }
            : idle("Lead is available to chat");

  const worker = (role: "builder" | "tester"): AgentVisual => {
    const label = role === "builder" ? "Builder" : "Tester";
    if (run && run.role === role) return { mode: "working", tooltip: activity ?? `${label} is working` };
    if (p.state === "finished") return { mode: "done", tooltip: `${label}: all tasks passed` };
    if (p.state === "paused" || p.state === "interrupted") return { mode: "paused", tooltip: `${label}: ${p.state === "paused" ? "paused" : "interrupted, waiting for Resume"}` };
    if (slot.waiting?.kind === "claude_usage") return { mode: "paused", tooltip: `${label}: waiting for Claude usage to reset` };
    if (role === "tester" && slot.waiting?.kind === "tester_slot") return { mode: "queued", tooltip: "Tester: waiting for the shared tester slot" };
    if (slot.waiting?.kind === "claude_slot") return { mode: "queued", tooltip: `${label}: waiting for a free Claude worker` };
    return idle(`${label} is idle`);
  };

  const counts = slot.counts;
  const notes: string[] = [];
  for (const s of ORDER) {
    const n = counts[s] ?? 0;
    const k = noteKey(s);
    for (let i = 0; i < n && k; i++) notes.push(k);
  }
  const agents = { orchestrator: lead, builder: worker("builder"), tester: worker("tester") };
  const animated = Object.values(agents).some((a) => a.mode === "working" || a.mode === "queued");
  return { configured: true, agents, notes: notes.slice(0, 16), animated };
}

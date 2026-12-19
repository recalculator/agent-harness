import { describe, expect, it } from "vitest";
import { deriveRoom } from "./visualState";
import { agentFrames, AGENT_W, AGENT_H, ICONS } from "../theme/sprites";
import type { SlotSummary } from "../types";

function slot(over: Partial<SlotSummary> = {}, state: SlotSummary["project"]["state"] = "running"): SlotSummary {
  return {
    project: {
      id: "p", slot: 0, name: "P", path: "/p", state, blocked_reason: null, instructions: "", progress_summary: "",
      builder_session_id: null, tester_session_id: null, allowed_commands: [], iteration_count: 0, last_dispatch_at: null,
      current_activity: null, created_at: "",
    },
    counts: {}, total_tasks: 0, passed_tasks: 0, current_task: null, active_run: null, orchestrator_busy: false,
    orchestrator_queued: false, open_questions: 0, prd_version: 1, waiting: null, recent: [], ...over,
  };
}

describe("deriveRoom: animation reflects real state only", () => {
  it("is static when nothing is running", () => {
    const r = deriveRoom(slot({}, "idle"));
    expect(r.animated).toBe(false);
    expect(Object.values(r.agents).every((a) => a.mode === "idle")).toBe(true);
  });

  it("animates only the agent with an active run", () => {
    const r = deriveRoom(slot({ active_run: { role: "tester", activity: "Tester: Running `npm test`", started_at: "", task_id: "t" } }));
    expect(r.agents.tester.mode).toBe("working");
    expect(r.agents.tester.tooltip).toContain("npm test");
    expect(r.agents.builder.mode).toBe("idle");
    expect(r.animated).toBe(true);
  });

  it("lead works only while the local model is generating for this project", () => {
    expect(deriveRoom(slot({ orchestrator_busy: true })).agents.orchestrator.mode).toBe("working");
    expect(deriveRoom(slot({ orchestrator_queued: true })).agents.orchestrator.mode).toBe("queued");
    expect(deriveRoom(slot({ open_questions: 2 })).agents.orchestrator.mode).toBe("question");
  });

  it("shows blocked, paused, usage wait and finished states", () => {
    expect(deriveRoom(slot({}, "blocked")).agents.orchestrator.mode).toBe("blocked");
    expect(deriveRoom(slot({}, "paused")).agents.builder.mode).toBe("paused");
    expect(deriveRoom(slot({ waiting: { kind: "claude_usage" } })).agents.builder.mode).toBe("paused");
    expect(deriveRoom(slot({}, "finished")).agents.tester.mode).toBe("done");
  });

  it("one sticky note per real task, cancelled excluded", () => {
    const r = deriveRoom(slot({ counts: { passed: 2, building: 1, needs_fixes: 1, cancelled: 3 } }));
    expect(r.notes).toEqual(["passed", "passed", "active", "failing"]);
  });

  it("empty slot is unconfigured", () => {
    expect(deriveRoom(null).configured).toBe(false);
  });
});

describe("sprites", () => {
  it("agent frames have consistent dimensions for every role", () => {
    for (const role of ["orchestrator", "builder", "tester"]) {
      for (const f of agentFrames(role)) {
        expect(f.length).toBe(AGENT_H);
        f.forEach((row) => expect(row.length).toBe(AGENT_W));
      }
    }
    Object.values(ICONS).forEach((icon) => icon.forEach((row) => expect(row.length).toBe(5)));
  });
});

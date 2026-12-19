import { useCallback, useEffect, useRef, useState } from "react";
import { api, errText } from "../../api";
import type { BenchEvent, ProjectDetail, Role } from "../../types";
import { PROJECT_STATE_LABEL, ROLE_DESCRIPTION, ROLE_LABEL, waitingLabel } from "../../theme/labels";
import { drawAgentBadge } from "../../pixel/renderer";
import type { AgentMode } from "../../pixel/visualState";
import { useDebouncedCallback } from "../common";
import { Chat } from "./Chat";
import { PrdPanel } from "./PrdPanel";
import { TasksPanel } from "./TasksPanel";
import { FilesPanel } from "./Attachments";
import { RunsPanel } from "./RunsPanel";
import { TestsPanel } from "./TestsPanel";
import { ProjectSettings } from "./ProjectSettings";

type Tab = "prd" | "tasks" | "files" | "runs" | "tests" | "settings";

export function Workspace({ projectId, onBack, onError, onToast, subscribe }: {
  projectId: string;
  onBack: () => void;
  onError: (s: string) => void;
  onToast: (s: string) => void;
  subscribe: (cb: (e: BenchEvent) => void) => () => void;
}) {
  const [d, setD] = useState<ProjectDetail | null>(null);
  const [tab, setTab] = useState<Tab>("tasks");
  const [stream, setStream] = useState<{ id: string; text: string } | null>(null);
  const [live, setLive] = useState<{ runId: string; lines: string[] } | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const detail = await api.project(projectId);
      setD(detail);
      // Opened mid-reply: show what was already written (the longer copy wins).
      const snap = detail.streaming;
      if (snap) setStream((s) => (s && s.id === snap.id && s.text.length >= snap.text.length ? s : { id: snap.id, text: snap.text }));
    } catch (e) {
      onError(errText(e));
    }
  }, [projectId, onError]);
  const refresh = useDebouncedCallback(load, 120);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    return subscribe((e) => {
      if (e.project_id && e.project_id !== projectId) return;
      if (e.kind === "chat_stream") {
        const p = e.payload;
        if (p.phase === "start") setStream({ id: p.id, text: "" });
        else if (p.phase === "end") setStream(null);
        else if (p.delta) setStream((s) => (s && s.id === p.id ? { ...s, text: s.text + p.delta } : { id: p.id, text: p.delta }));
        return;
      }
      if (e.kind === "run_event") {
        const p = e.payload;
        if (p.kind === "tool" || p.kind === "message" || p.kind === "tool_result") {
          setLive((l) => (l && l.runId === p.run_id ? { runId: p.run_id, lines: [...l.lines.slice(-40), p.text] } : { runId: p.run_id, lines: [p.text] }));
        }
        if (p.kind === "result" || p.kind === "start") refresh();
        return;
      }
      if (e.kind === "queue" && !e.project_id) {
        refresh();
        return;
      }
      refresh();
    });
  }, [subscribe, projectId, refresh]);

  // Default to the PRD tab for a brand-new project.
  const initial = useRef(true);
  useEffect(() => {
    if (d && initial.current) {
      initial.current = false;
      if (d.tasks.length === 0) setTab("prd");
    }
  }, [d]);

  if (!d) return <div className="workspace loading">Loading project…</div>;
  const p = d.project;
  const activeRun = d.runs.find((r) => r.status === "running" || r.status === "starting");
  const ctl = async (f: () => Promise<void>, ok?: string) => {
    setBusy(true);
    try {
      await f();
      if (ok) onToast(ok);
      await load();
    } catch (e) {
      onError(errText(e));
    } finally {
      setBusy(false);
    }
  };
  const drafts = d.tasks.filter((t) => t.status === "draft").length;
  // Drafts to start, or passed tasks whose requirements changed (re-test them).
  const stale = d.tasks.filter((t) => t.status === "passed" && t.validation_stale).length;
  const canStart = (p.state === "idle" || p.state === "finished") && (drafts > 0 || stale > 0);
  const mode = (role: Role): AgentMode => {
    if (role === "orchestrator") return d.orchestrator_busy ? "working" : d.orchestrator_pending > 0 ? "queued" : d.questions.length ? "question" : p.state === "blocked" ? "blocked" : p.state === "finished" ? "done" : "idle";
    if (activeRun?.role === role) return "working";
    if (p.state === "finished") return "done";
    if (p.state === "paused" || p.state === "interrupted") return "paused";
    return "idle";
  };
  const wait = waitingLabel(d.waiting);
  const counts = { tasks: d.tasks.filter((t) => t.status !== "cancelled").length, passed: d.tasks.filter((t) => t.status === "passed").length };

  return (
    <div className="workspace">
      <div className="ws-head">
        <button className="btn btn-ghost" onClick={onBack} data-testid="back">← Rooms</button>
        <div className="ws-title">
          <h1 className="pixel">{p.name}</h1>
          <span className={`state-chip state-${activeRun || d.orchestrator_busy ? "working" : p.state}`}>{activeRun ? "Working" : PROJECT_STATE_LABEL[p.state]}</span>
          <span className="muted path" title={p.path}>{p.path}</span>
        </div>
        <div className="ws-controls">
          {canStart && <button className="btn btn-primary" disabled={busy} onClick={() => ctl(() => api.startBuilding(p.id), "Started building")} data-testid="start-building">Start building</button>}
          {p.state === "running" && <button className="btn" disabled={busy} onClick={() => ctl(() => api.pauseProject(p.id), "Paused: no new work will start")}>Pause</button>}
          {(p.state === "paused" || p.state === "blocked" || p.state === "interrupted") && (
            <button className="btn btn-primary" disabled={busy} onClick={() => ctl(() => api.resumeProject(p.id), "Resumed")} data-testid="resume">Resume</button>
          )}
          {(activeRun || d.orchestrator_busy) && <button className="btn btn-danger" disabled={busy} onClick={() => ctl(() => api.stopRun(p.id), "Stopping: progress is kept")} title="Cancel the running worker or reply now. The project pauses so nothing restarts until you resume.">Stop current run</button>}
        </div>
      </div>
      <div className="agent-strip">
        {(["orchestrator", "builder", "tester"] as Role[]).map((r) => (
          <AgentBadge key={r} role={r} mode={mode(r)} detail={
            r === "orchestrator"
              ? d.orchestrator_busy ? "Writing a reply (local)" : d.orchestrator_pending ? "Waiting for the local model" : d.questions.length ? "Waiting for your answer" : "Ready to chat"
              : activeRun?.role === r ? activeRun.activity ?? "Working" : mode(r) === "paused" ? "Paused" : mode(r) === "done" ? "Done" : "Idle"
          } />
        ))}
        <div className="strip-status">
          {counts.tasks > 0 && <div><b>{counts.passed}/{counts.tasks}</b> tasks passed</div>}
          {d.prd && <div>PRD v{d.prd.version}</div>}
          {wait && <div className="muted">{wait}</div>}
          {p.state === "blocked" && p.blocked_reason && <div className="bad">Blocked: {p.blocked_reason}</div>}
          {p.state === "interrupted" && <div className="warn">{p.blocked_reason}</div>}
        </div>
      </div>
      <div className="ws-body">
        <Chat detail={d} stream={stream} onError={onError} />
        <div className="ws-side">
          <nav className="tabs" role="tablist">
            {([["prd", "PRD"], ["tasks", `Tasks${counts.tasks ? ` (${counts.tasks})` : ""}`], ["files", `Files${(d.attachments ?? []).length ? ` (${(d.attachments ?? []).filter((a) => a.in_context && !a.superseded_by).length})` : ""}`], ["runs", "Activity"], ["tests", `Tests${d.evidence.length ? ` (${d.evidence.length})` : ""}`], ["settings", "Project"]] as [Tab, string][]).map(([k, label]) => (
              <button key={k} role="tab" aria-selected={tab === k} className={tab === k ? "tab active" : "tab"} onClick={() => setTab(k)}>{label}</button>
            ))}
          </nav>
          <div className="tab-body">
            {tab === "prd" && <PrdPanel detail={d} onError={onError} onSaved={load} />}
            {tab === "tasks" && <TasksPanel detail={d} onError={onError} onChanged={load} />}
            {tab === "files" && <FilesPanel detail={d} onError={onError} onChanged={load} />}
            {tab === "runs" && <RunsPanel detail={d} live={live} />}
            {tab === "tests" && <TestsPanel detail={d} />}
            {tab === "settings" && <ProjectSettings detail={d} onError={onError} onChanged={load} onRemoved={onBack} onToast={onToast} />}
          </div>
        </div>
      </div>
    </div>
  );
}

function AgentBadge({ role, mode, detail }: { role: Role; mode: AgentMode; detail: string }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const c = ref.current?.getContext("2d");
    if (!c) return;
    let f = 0;
    drawAgentBadge(c, role, mode, f);
    if (mode !== "working" && mode !== "queued") return;
    const t = setInterval(() => drawAgentBadge(c, role, mode, ++f), 250);
    return () => clearInterval(t);
  }, [role, mode]);
  return (
    <div className={`agent-badge mode-${mode}`} title={ROLE_DESCRIPTION[role]}>
      <canvas ref={ref} width={20} height={24} className="pixel-canvas" style={{ width: 60, height: 72 }} />
      <div>
        <div className="pixel badge-role">{ROLE_LABEL[role]}</div>
        <div className="badge-detail">{detail}</div>
        <div className="badge-where">{role === "orchestrator" ? "Local · Qwen" : "Cloud · Claude Code"}</div>
      </div>
    </div>
  );
}

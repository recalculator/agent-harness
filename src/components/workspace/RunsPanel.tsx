import { useEffect, useState } from "react";
import { api } from "../../api";
import type { ProjectDetail, Run, RunEvent } from "../../types";
import { ROLE_LABEL, RUN_STATUS_LABEL } from "../../theme/labels";
import { Pill, clockTime, duration, useTick } from "../common";

const tone = (r: Run) => (r.status === "succeeded" ? "good" : r.status === "running" || r.status === "starting" ? "active" : r.status === "usage_limited" || r.status === "interrupted" || r.status === "cancelled" ? "warn" : "bad");

export function RunsPanel({ detail, live }: { detail: ProjectDetail; live: { runId: string; lines: string[] } | null }) {
  useTick(1000);
  const keyOf = (id: string | null) => detail.tasks.find((t) => t.id === id)?.key ?? "";
  const [open, setOpen] = useState<string | null>(null);
  const runs = detail.runs;
  return (
    <div className="runs">
      {runs.length === 0 && (
        <div className="empty-panel">
          <div className="pixel">No worker runs yet</div>
          <p>When you start building, builder and tester runs appear here with what they are doing, what changed, and full logs.</p>
        </div>
      )}
      {runs.map((r) => {
        const active = r.status === "running" || r.status === "starting";
        return (
          <div key={r.id} className={`run-card ${active ? "active" : ""}`}>
            <button className="run-head" onClick={() => setOpen(open === r.id ? null : r.id)}>
              <span className={`role-dot role-${r.role}`} />
              <b>{ROLE_LABEL[r.role]}</b>
              <span className="task-key">{keyOf(r.task_id)}</span>
              {r.phase === "test_first" && <span className="muted">test-first</span>}
              <Pill tone={tone(r)}>{RUN_STATUS_LABEL[r.status]}</Pill>
              <span className="muted">{clockTime(r.started_at)} · {duration(r.started_at, r.ended_at)}</span>
              <span className="chev">{open === r.id ? "▾" : "▸"}</span>
            </button>
            {active && <div className="run-activity live">{r.activity ?? "Starting…"}</div>}
            {active && live && live.runId === r.id && (
              <ul className="live-lines">{live.lines.slice(-6).map((l, i) => <li key={i}>{l}</li>)}</ul>
            )}
            {!active && r.summary && <div className="run-summary">{r.summary}</div>}
            {r.error && <div className="run-error">{r.error}</div>}
            {r.changed_files.length > 0 && <div className="muted small">{r.changed_files.length} file(s) changed</div>}
            {open === r.id && <RunDetail run={r} />}
          </div>
        );
      })}
    </div>
  );
}

function RunDetail({ run }: { run: Run }) {
  const [events, setEvents] = useState<RunEvent[] | null>(null);
  const [raw, setRaw] = useState(false);
  const active = run.status === "running" || run.status === "starting";
  useEffect(() => {
    let stop = false;
    const load = () => api.runEvents(run.id, raw).then((e) => !stop && setEvents(e));
    load();
    if (!active) return () => { stop = true; };
    const t = setInterval(load, 2000);
    return () => { stop = true; clearInterval(t); };
  }, [run.id, raw, active]);
  const h = run.handoff;
  return (
    <div className="run-detail">
      {h && (
        <div className="handoff">
          {h.summary && <p>{h.summary}</p>}
          {Array.isArray(h.files_changed) && h.files_changed.length > 0 && <div><b>Files:</b> {h.files_changed.join(", ")}</div>}
          {Array.isArray(h.assumptions) && h.assumptions.length > 0 && <div><b>Assumptions:</b> {h.assumptions.join("; ")}</div>}
          {Array.isArray(h.blockers) && h.blockers.length > 0 && <div className="bad"><b>Blockers:</b> {h.blockers.join("; ")}</div>}
          {Array.isArray(h.checks_run) && h.checks_run.length > 0 && <div><b>Checks the builder ran:</b> {h.checks_run.map((c: any) => `${c.command} (exit ${c.exit_code})`).join(", ")}</div>}
          {Array.isArray(h.unverified) && h.unverified.length > 0 && <div className="warn"><b>Unverified:</b> {h.unverified.join("; ")}</div>}
        </div>
      )}
      {run.changed_files.length > 0 && (
        <details><summary>Changed files ({run.changed_files.length})</summary><pre>{run.changed_files.join("\n")}</pre></details>
      )}
      <div className="row">
        <b>Timeline</b>
        <label className="check"><input type="checkbox" checked={raw} onChange={(e) => setRaw(e.target.checked)} /> show raw output</label>
        {run.session_id && <span className="muted small">session {run.session_id.slice(0, 8)}</span>}
      </div>
      <ul className="timeline">
        {(events ?? []).filter((e) => raw || e.kind !== "other").map((e) => (
          <li key={e.id} className={`ev-${e.kind}`}>
            <span className="feed-time">{clockTime(e.ts)}</span> {e.text}
            {raw && e.raw && <pre className="raw">{e.raw}</pre>}
          </li>
        ))}
        {events && events.length === 0 && <li className="muted">No events recorded.</li>}
      </ul>
    </div>
  );
}

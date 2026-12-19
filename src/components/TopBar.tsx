import type { Dashboard } from "../types";
import { BRAND } from "../theme/brand";
import { api, errText } from "../api";

export function TopBar({ data, onSettings, onHome, onError }: { data: Dashboard | null; onSettings: () => void; onHome: () => void; onError: (s: string) => void }) {
  const q = data?.queue;
  const names = Object.fromEntries((data?.slots ?? []).filter(Boolean).map((s) => [s!.project.id, s!.project.name]));
  const act = async (f: () => Promise<void>) => {
    try {
      await f();
    } catch (e) {
      onError(errText(e));
    }
  };
  const resets = q?.rate?.resets_at ? new Date(q.rate.resets_at * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) : null;
  return (
    <>
      <header className="topbar">
        <button className="brand" onClick={onHome} title={BRAND.tagline}>
          <span className="brand-mark" aria-hidden />
          <span className="pixel brand-name">{BRAND.name}</span>
        </button>
        {q && (
          <div className="queue">
            <span className={`qchip ${q.inference_active ? "on" : ""}`} title="Local Qwen orchestrator via Ollama. Runs on this Mac; one generation at a time by default.">
              <b>Local model</b> {q.inference_active ? `writing for ${names[q.inference_active] ?? "a project"}` : "idle"}
              {q.inference_waiting > 0 && ` · ${q.inference_waiting} waiting`}
            </span>
            <span className={`qchip ${q.claude_active > 0 ? "on" : ""}`} title="Claude Code workers use your Claude subscription (cloud).">
              <b>Claude</b> {q.claude_active}/{q.limits.max_claude_workers} workers
            </span>
            <span className={`qchip ${q.tester_active > 0 ? "on" : ""}`} title="At most this many testers run at once across all projects.">
              <b>Tester</b> {q.tester_active}/{q.limits.max_testers}
            </span>
            {q.rate && q.rate.utilization != null && (
              <span className="qchip" title={`Reported by Claude Code at ${new Date(q.rate.observed_at).toLocaleTimeString()}. Shown only when the CLI reports it.`}>
                <b>Usage</b> {Math.round(q.rate.utilization * 100)}% of {q.rate.limit_type?.replace("_", "-") ?? "window"}
                {resets && ` · resets ${resets}`}
              </span>
            )}
          </div>
        )}
        <div className="top-actions">
          {q?.paused_all ? (
            <button className="btn btn-primary" onClick={() => act(api.resumeAll)}>Resume all</button>
          ) : (
            <button className="btn" onClick={() => act(api.pauseAll)} title="Stop dispatching new work in every project. Running work finishes.">Pause all</button>
          )}
          <button className="btn btn-danger" onClick={() => act(api.stopAll)} title="Pause everything and stop all running workers and replies now. Progress is kept.">Stop all</button>
          <button className="icon-btn gear" onClick={onSettings} aria-label="Settings" title="Setup & settings">
            ⚙
          </button>
        </div>
      </header>
      {q?.claude_hold && (
        <div className="banner banner-warn" role="alert">
          <span>{q.claude_hold.message}</span>
          <span className="muted">Local chat with the lead still works.</span>
          <button className="btn btn-primary" onClick={() => act(api.resumeClaude)}>Resume Claude</button>
        </div>
      )}
      {q?.paused_all && !q.claude_hold && (
        <div className="banner banner-info">All projects are paused globally. No new work will be dispatched until you resume.</div>
      )}
    </>
  );
}

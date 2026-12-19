import type { ProjectDetail } from "../../types";
import { Pill, clockTime } from "../common";

export function TestsPanel({ detail }: { detail: ProjectDetail }) {
  const keyOf = (id: string | null) => detail.tasks.find((t) => t.id === id)?.key ?? "";
  const ev = detail.evidence;
  const testerRuns = detail.runs.filter((r) => r.role === "tester" && r.handoff);
  if (ev.length === 0 && testerRuns.length === 0) {
    return (
      <div className="empty-panel">
        <div className="pixel">No test results yet</div>
        <p>The tester records every check it runs: command, folder, exit status, output, and artifacts such as Playwright traces. A pass only counts when a passing test run was actually observed.</p>
      </div>
    );
  }
  return (
    <div className="tests">
      {testerRuns.slice(0, 6).map((r) => {
        const h = r.handoff;
        return (
          <div key={r.id} className="tester-report">
            <div className="row">
              <b>{keyOf(r.task_id)}</b>
              <Pill tone={h.verdict === "pass" ? "good" : h.verdict === "tests_written" ? "active" : h.verdict === "setup_issue" ? "warn" : "bad"}>{String(h.verdict ?? "?").replace("_", " ")}</Pill>
              <span className="muted">{clockTime(r.started_at)} · PRD v{r.prd_version}</span>
            </div>
            {h.summary && <p>{h.summary}</p>}
            {Array.isArray(h.failures) && h.failures.length > 0 && (
              <ul className="failures">
                {h.failures.map((f: any, i: number) => (
                  <li key={i}><b>{f.criterion}</b><div>{f.evidence}</div>{f.reproduction && <div className="muted">Repro: {f.reproduction}</div>}</li>
                ))}
              </ul>
            )}
            {Array.isArray(h.unverified) && h.unverified.length > 0 && <div className="warn">Not verified: {h.unverified.join("; ")}</div>}
            {Array.isArray(h.credentials_missing) && h.credentials_missing.length > 0 && <div className="warn">Missing credentials (not counted as an implementation failure): {h.credentials_missing.join(", ")}</div>}
            {Array.isArray(h.tests_written) && h.tests_written.length > 0 && <div className="muted">Tests written: {h.tests_written.join(", ")}</div>}
          </div>
        );
      })}
      <h3>Evidence</h3>
      <table className="evidence">
        <thead>
          <tr><th>Task</th><th>Command</th><th>Kind</th><th>Exit</th><th>Result</th><th>When</th></tr>
        </thead>
        <tbody>
          {ev.map((e) => (
            <tr key={e.id} className={e.stale ? "stale" : ""}>
              <td>{keyOf(e.task_id)}</td>
              <td>
                <details>
                  <summary><code>{e.command}</code></summary>
                  <div className="muted small">in {e.cwd} · fingerprint {e.fingerprint ?? "n/a"} · PRD v{e.prd_version}</div>
                  {e.output && <pre>{e.output}</pre>}
                  {e.artifacts.length > 0 && <div className="small">Artifacts: {e.artifacts.join(", ")}</div>}
                </details>
              </td>
              <td>{e.kind}</td>
              <td>{e.exit_code ?? "?"}</td>
              <td>
                <Pill tone={e.passed ? "good" : "bad"}>{e.passed ? "pass" : "fail"}</Pill>
                {!e.observed && <span className="warn small" title="The tester reported this command but it was not seen in the run's tool activity"> unobserved</span>}
                {e.stale && <span className="warn small" title="Code changed after this check"> stale</span>}
              </td>
              <td className="muted">{clockTime(e.created_at)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

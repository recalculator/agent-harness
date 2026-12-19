import { useEffect, useState } from "react";
import { api, errText } from "../api";
import type { Diagnostics, Settings } from "../types";
import { Modal } from "./common";

function gb(bytes: number) {
  return `${(bytes / 1e9).toFixed(1)} GB`;
}

export function SettingsModal({ onClose }: { onClose: () => void }) {
  const [s, setS] = useState<Settings | null>(null);
  const [d, setD] = useState<Diagnostics | null>(null);
  const [checking, setChecking] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  const check = async () => {
    setChecking(true);
    try {
      setD(await api.diagnostics());
    } catch (e) {
      setErr(errText(e));
    } finally {
      setChecking(false);
    }
  };
  useEffect(() => {
    api.settings().then(setS).catch((e) => setErr(errText(e)));
    check();
  }, []);

  if (!s) return <Modal title="Setup" onClose={onClose}><p>Loading…</p></Modal>;
  const set = <K extends keyof Settings>(k: K, v: Settings[K]) => {
    setSaved(false);
    setS({ ...s, [k]: v });
  };
  const num = (k: keyof Settings) => (e: React.ChangeEvent<HTMLInputElement>) => set(k, Number(e.target.value) as any);
  const save = async () => {
    try {
      setS(await api.saveSettings(s));
      setSaved(true);
      setErr(null);
      check();
    } catch (e) {
      setErr(errText(e));
    }
  };
  const selected = d?.ollama.models.find((m) => m.info.name === s.model);

  return (
    <Modal title="Setup & settings" onClose={onClose} wide>
      <div className="settings-grid">
        <section>
          <h3>Local orchestrator (Ollama)</h3>
          <div className="diag">
            {d ? (d.ollama.ok ? <span className="ok">● Connected · Ollama {d.ollama.version}</span> : <span className="bad">● {d.ollama.error}</span>) : <span className="muted">Checking…</span>}
          </div>
          <div className="field">
            <label>Ollama URL</label>
            <input value={s.ollama_url} onChange={(e) => set("ollama_url", e.target.value)} />
          </div>
          <div className="field">
            <label>Installed model (shared by all three leads)</label>
            <select value={s.model ?? ""} onChange={(e) => set("model", e.target.value || null)} data-testid="model-select">
              <option value="">Choose an installed model…</option>
              {d?.ollama.models.map((m) => (
                <option key={m.info.name} value={m.info.name}>
                  {m.info.name} · {m.info.parameter_size ?? "?"} · {gb(m.info.size_bytes)}{m.capabilities.includes("tools") ? "" : " · no tool support"}
                </option>
              ))}
              {s.model && !d?.ollama.models.some((m) => m.info.name === s.model) && <option value={s.model}>{s.model} (not found)</option>}
            </select>
            {d && d.ollama.ok && d.ollama.models.length === 0 && <p className="hint bad">No models installed. Run <code>ollama pull &lt;your qwen tag&gt;</code> in Terminal. {""}This app never downloads models itself.</p>}
            {selected && !selected.capabilities.includes("tools") && <p className="hint bad">This model does not report tool support; the lead needs tool calling to update the PRD and tasks.</p>}
            {selected?.context_length && <p className="hint">Model maximum context: {selected.context_length.toLocaleString()} tokens. The setting below is what is actually used.</p>}
          </div>
          <div className="row2">
            <div className="field">
              <label>Context window (num_ctx)</label>
              <input type="number" min={2048} max={65536} step={1024} value={s.num_ctx} onChange={num("num_ctx")} />
            </div>
            <div className="field">
              <label>Max reply tokens</label>
              <input type="number" min={256} max={8192} value={s.max_output_tokens} onChange={num("max_output_tokens")} />
            </div>
          </div>
          <p className="hint">8K context is a conservative default for a 16 GB Mac. Larger windows use much more memory than the model weights alone.</p>
          <div className="row2">
            <div className="field">
              <label>Keep model loaded</label>
              <input value={s.keep_alive} onChange={(e) => set("keep_alive", e.target.value)} />
            </div>
            <div className="field">
              <label>History messages</label>
              <input type="number" min={2} max={80} value={s.history_messages} onChange={num("history_messages")} />
            </div>
          </div>
          <label className="check"><input type="checkbox" checked={s.think} onChange={(e) => set("think", e.target.checked)} /> Allow model "thinking" (slower; thoughts are never shown)</label>
          <label className="check"><input type="checkbox" checked={s.orchestrator_review} onChange={(e) => set("orchestrator_review", e.target.checked)} /> Lead reviews worker results and routes fixes</label>
          {d && d.ollama.loaded.length > 0 && <p className="hint">Loaded now: {d.ollama.loaded.map((m) => `${m.name} (${gb(m.size_vram)} in memory)`).join(", ")}</p>}
        </section>

        <section>
          <h3>Claude Code workers</h3>
          {d ? (
            <div className="diag">
              {d.claude.found ? <div className="ok">● Found {d.claude.version} at <code>{d.claude.path}</code></div> : <div className="bad">● Claude Code CLI not found</div>}
              {d.claude.logged_in != null && (
                <div className={d.claude.uses_subscription ? "ok" : "bad"}>
                  ● {d.claude.uses_subscription ? `Signed in with a Claude subscription${d.claude.subscription_type ? ` (${d.claude.subscription_type})` : ""}` : `Auth: ${d.claude.auth_method ?? "unknown"}`}
                </div>
              )}
              {d.claude.problems.map((p) => <div key={p} className="hint bad">{p}</div>)}
            </div>
          ) : <div className="muted">Checking…</div>}
          <div className="field">
            <label>Claude Code path (optional)</label>
            <input value={s.claude_path ?? ""} placeholder={d?.claude.path ?? "auto-detect"} onChange={(e) => set("claude_path", e.target.value || null)} />
          </div>
          <div className="field">
            <label>Claude model (optional)</label>
            <input value={s.claude_model ?? ""} placeholder="Your Claude Code default" onChange={(e) => set("claude_model", e.target.value || null)} />
          </div>
          <p className="hint">Workers run your installed <code>claude</code> CLI headlessly with its existing login. API keys are removed from worker environments, and a worker that reports API-key auth is stopped. No tokens are read or copied.</p>

          <h3>Resource limits</h3>
          <div className="row2">
            <div className="field"><label>Claude workers (all projects)</label><input type="number" min={1} max={3} value={s.max_claude_workers} onChange={num("max_claude_workers")} /></div>
            <div className="field"><label>Testers at once</label><input type="number" min={1} max={3} value={s.max_testers} onChange={num("max_testers")} /></div>
          </div>
          <div className="row2">
            <div className="field"><label>Local generations at once</label><input type="number" min={1} max={2} value={s.max_inference} onChange={num("max_inference")} /></div>
            <div className="field"><label>Playwright workers</label><input type="number" min={1} max={2} value={s.playwright_workers} onChange={num("playwright_workers")} /></div>
          </div>
          <div className="row2">
            <div className="field"><label>Fix attempts per task</label><input type="number" min={1} max={10} value={s.max_task_attempts} onChange={num("max_task_attempts")} /></div>
            <div className="field"><label>Identical failures before blocking</label><input type="number" min={1} max={10} value={s.max_identical_failures} onChange={num("max_identical_failures")} /></div>
          </div>
          <div className="row2">
            <div className="field"><label>Runs per project per session</label><input type="number" min={1} max={500} value={s.max_runs_per_project} onChange={num("max_runs_per_project")} /></div>
            <div className="field"><label>Worker timeout (minutes)</label><input type="number" min={5} max={240} value={s.worker_timeout_minutes} onChange={num("worker_timeout_minutes")} /></div>
          </div>
          <p className="hint">Two Claude workers is a starting point, not a promise that every workload fits in 16 GB. Builder and tester never edit the same project at once.</p>
        </section>
      </div>
      <section className="where">
        <h3>What runs where</h3>
        <ul>
          <li><b>Local:</b> the Qwen lead (Ollama on this Mac), the app's database, project dev servers, and test browsers.</li>
          <li><b>Cloud:</b> builder and tester requests go to Claude through your Claude Code subscription, including the task, relevant PRD text, and files they read.</li>
          <li>App data: <code>{d?.data_dir ?? "…"}</code> (not inside your repositories).</li>
        </ul>
      </section>
      {err && <div className="error-box">{err}</div>}
      <div className="modal-actions">
        <button className="btn" onClick={check} disabled={checking}>{checking ? "Checking…" : "Re-check"}</button>
        {saved && <span className="ok">Saved</span>}
        <button className="btn btn-primary" onClick={save}>Save settings</button>
      </div>
    </Modal>
  );
}

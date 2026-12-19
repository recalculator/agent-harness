import { useState } from "react";
import { api, errText } from "../../api";
import type { ProjectDetail } from "../../types";

export function ProjectSettings({ detail, onError, onChanged, onRemoved, onToast }: { detail: ProjectDetail; onError: (s: string) => void; onChanged: () => void; onRemoved: () => void; onToast: (s: string) => void }) {
  const p = detail.project;
  const w = detail.workspace;
  const [name, setName] = useState(p.name);
  const [instr, setInstr] = useState(p.instructions);
  const [cmds, setCmds] = useState(p.allowed_commands.join("\n"));
  const [confirmRemove, setConfirmRemove] = useState(false);

  const save = async () => {
    try {
      await api.updateProject(p.id, { name, instructions: instr, allowedCommands: cmds.split("\n") });
      onToast("Project settings saved");
      onChanged();
    } catch (e) {
      onError(errText(e));
    }
  };

  return (
    <div className="project-settings">
      <div className="field">
        <label>Name</label>
        <input value={name} onChange={(e) => setName(e.target.value)} maxLength={60} />
      </div>
      <div className="field">
        <label>Instructions for this project's lead</label>
        <textarea rows={4} value={instr} onChange={(e) => setInstr(e.target.value)} placeholder="e.g. Keep it a single-page app. Prefer plain CSS. Ask before adding dependencies." />
      </div>
      <div className="field">
        <label>Commands workers may run (one per line)</label>
        <textarea rows={6} value={cmds} onChange={(e) => setCmds(e.target.value)} className="mono" />
        <p className="hint">
          Builder and tester run Claude Code with <code>acceptEdits</code>: they can read and edit files in this folder and run only these command prefixes. Anything else is denied automatically (never silently approved). git push, reset, checkout, clean, rebase, stash, <code>rm -rf</code>, sudo, and sub-agents are always blocked. The folder is a working directory, not a sandbox: allowed commands run with your user's permissions.
        </p>
      </div>
      <button className="btn btn-primary" onClick={save}>Save</button>

      <h3>Workspace</h3>
      <dl className="kv">
        <dt>Folder</dt><dd><code>{p.path}</code></dd>
        <dt>Git</dt><dd>{w.is_git ? `${w.git_branch} · ${w.uncommitted_changes ?? 0} uncommitted change(s)` : "not a git repository"}</dd>
        <dt>Stack</dt><dd>{w.detected_stack.join(", ") || (w.is_empty ? "empty folder" : "unknown")}</dd>
        <dt>Tests</dt><dd>{w.test_hints.join("; ") || "none detected yet"}</dd>
        <dt>Instructions</dt><dd>{w.instruction_files.join(", ") || "none"}</dd>
        <dt>Builder session</dt><dd><code>{p.builder_session_id ?? "not started"}</code></dd>
        <dt>Tester session</dt><dd><code>{p.tester_session_id ?? "not started"}</code></dd>
      </dl>
      {detail.decisions.length > 0 && (
        <>
          <h3>Decisions &amp; constraints</h3>
          <ul>{detail.decisions.map((d) => <li key={d.id}><span className="muted">{d.kind}:</span> {d.text}</li>)}</ul>
        </>
      )}
      {p.progress_summary && (
        <>
          <h3>Progress summary</h3>
          <p>{p.progress_summary}</p>
        </>
      )}
      <h3>Export &amp; slot</h3>
      <div className="row">
        <button className="btn" onClick={async () => { try { onToast(`Exported to ${await api.exportProject(p.id)}`); } catch (e) { onError(errText(e)); } }}>Export PRD &amp; progress</button>
        {!confirmRemove ? (
          <button className="btn btn-ghost" onClick={() => setConfirmRemove(true)}>Free this slot…</button>
        ) : (
          <>
            <span className="warn">Removes this project's chat, PRD, and tasks from the app. Files in the folder are not touched.</span>
            <button className="btn btn-danger" onClick={async () => { try { await api.removeProject(p.id); onRemoved(); } catch (e) { onError(errText(e)); } }}>Remove from app</button>
            <button className="btn" onClick={() => setConfirmRemove(false)}>Keep</button>
          </>
        )}
      </div>
    </div>
  );
}

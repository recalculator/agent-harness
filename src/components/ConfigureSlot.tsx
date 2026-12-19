import { useState } from "react";
import { api, errText } from "../api";
import type { WorkspaceInfo } from "../types";
import { Modal } from "./common";

export function ConfigureSlot({ slot, onClose, onDone }: { slot: number; onClose: () => void; onDone: (projectId: string, warning: string | null) => void }) {
  const [path, setPath] = useState("");
  const [name, setName] = useState("");
  const [info, setInfo] = useState<WorkspaceInfo | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const pick = async () => {
    setErr(null);
    try {
      const p = await api.pickFolder();
      if (!p) return;
      setPath(p);
      if (!name) setName(p.split("/").filter(Boolean).pop() ?? "");
      setInfo(await api.inspectFolder(p));
    } catch (e) {
      setErr(errText(e));
    }
  };

  const save = async () => {
    setBusy(true);
    setErr(null);
    try {
      const r = await api.configureProject(slot, name, path);
      onDone(r.project.id, r.warning);
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title={`Set up slot ${slot + 1}`} onClose={onClose}>
      <p className="muted">Choose an existing repository or a new empty folder. {""}
        Nothing in the folder is changed until you start building, and uncommitted work is always preserved.</p>
      <div className="field">
        <label>Project folder</label>
        <div className="row">
          <input value={path} readOnly placeholder="No folder selected" aria-label="Project folder" />
          <button className="btn" onClick={pick} data-testid="pick-folder">Choose folder…</button>
        </div>
      </div>
      {info && (
        <div className="folder-info">
          {info.is_empty ? <div>Empty folder: the team will start a new project here.</div> : (
            <>
              {info.detected_stack.length > 0 && <div><b>Detected:</b> {info.detected_stack.join(", ")}</div>}
              {info.is_git && <div><b>Git:</b> {info.git_branch} · {info.uncommitted_changes ?? 0} uncommitted change(s), which will be preserved</div>}
              {info.instruction_files.length > 0 && <div><b>Instructions found:</b> {info.instruction_files.join(", ")}</div>}
              {info.test_hints.length > 0 && <div><b>Tests:</b> {info.test_hints.join("; ")}</div>}
            </>
          )}
        </div>
      )}
      <div className="field">
        <label htmlFor="pname">Project name</label>
        <input id="pname" value={name} onChange={(e) => setName(e.target.value)} placeholder="e.g. Recipe Box" maxLength={60} />
      </div>
      <p className="hint">A chosen folder is a working directory, not a security sandbox. Workers may only run the commands allowed in the project's settings.</p>
      {err && <div className="error-box">{err}</div>}
      <div className="modal-actions">
        <button className="btn" onClick={onClose}>Cancel</button>
        <button className="btn btn-primary" disabled={!path || !name.trim() || busy} onClick={save}>Create project</button>
      </div>
    </Modal>
  );
}

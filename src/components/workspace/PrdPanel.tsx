import { useEffect, useState } from "react";
import { api, errText } from "../../api";
import type { PrdVersion, ProjectDetail } from "../../types";
import { Markdown, timeAgo } from "../common";

export function PrdPanel({ detail, onError, onSaved }: { detail: ProjectDetail; onError: (s: string) => void; onSaved: () => void }) {
  const cur = detail.prd;
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [note, setNote] = useState("");
  const [viewing, setViewing] = useState<PrdVersion | null>(null);

  useEffect(() => {
    setViewing(null);
  }, [cur?.version]);

  if (!cur) {
    return (
      <div className="empty-panel">
        <div className="pixel">No PRD yet</div>
        <p>Chat with the lead about your idea. It will draft the PRD here: goal, users, workflows, requirements, constraints, non-goals, acceptance criteria, open questions, and definition of done.</p>
        <button className="btn" onClick={() => { setDraft("# Product Requirements\n\n## Product goal\n\n## Intended users\n\n## Core workflows\n\n## Functional requirements\n\n## Constraints\n\n## Non-goals\n\n## Acceptance criteria\n\n## Open questions\n\n## Definition of done\n"); setEditing(true); }}>Write it myself</button>
        {editing && <Editor draft={draft} setDraft={setDraft} note={note} setNote={setNote} onCancel={() => setEditing(false)} onSave={save} />}
      </div>
    );
  }

  async function save() {
    try {
      await api.savePrd(detail.project.id, draft, note);
      setEditing(false);
      setNote("");
      onSaved();
    } catch (e) {
      onError(errText(e));
    }
  }

  const shown = viewing ?? cur;
  return (
    <div className="prd">
      <div className="panel-bar">
        <select
          value={shown.version}
          onChange={async (e) => {
            const v = Number(e.target.value);
            if (v === cur.version) return setViewing(null);
            try {
              setViewing(await api.prdVersion(detail.project.id, v));
            } catch (err) {
              onError(errText(err));
            }
          }}
          aria-label="PRD version"
        >
          {detail.prd_versions.map((v) => (
            <option key={v.version} value={v.version}>
              v{v.version} · {v.author === "user" ? "you" : "lead"} · {timeAgo(v.created_at)}{v.change_note ? ` · ${v.change_note.slice(0, 40)}` : ""}
            </option>
          ))}
        </select>
        {viewing && <span className="pill pill-warn">Viewing an older version</span>}
        {!editing && !viewing && (
          <button className="btn" onClick={() => { setDraft(cur.content); setEditing(true); }} data-testid="edit-prd">Edit</button>
        )}
      </div>
      {editing ? (
        <Editor draft={draft} setDraft={setDraft} note={note} setNote={setNote} onCancel={() => setEditing(false)} onSave={save} />
      ) : (
        <div className="doc">
          <Markdown text={shown.content} />
        </div>
      )}
    </div>
  );
}

function Editor({ draft, setDraft, note, setNote, onCancel, onSave }: { draft: string; setDraft: (s: string) => void; note: string; setNote: (s: string) => void; onCancel: () => void; onSave: () => void }) {
  return (
    <div className="editor">
      <textarea value={draft} onChange={(e) => setDraft(e.target.value)} spellCheck aria-label="PRD markdown" />
      <div className="row">
        <input value={note} onChange={(e) => setNote(e.target.value)} placeholder="What changed? (helps the lead update tasks)" />
        <button className="btn" onClick={onCancel}>Cancel</button>
        <button className="btn btn-primary" onClick={onSave}>Save as new version</button>
      </div>
      <p className="hint">Saving creates a new PRD version. The lead then reconciles the task list; completed work that still applies is kept.</p>
    </div>
  );
}

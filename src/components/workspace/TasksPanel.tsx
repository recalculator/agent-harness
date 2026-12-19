import { useState } from "react";
import { api, errText } from "../../api";
import type { ProjectDetail, Task, TaskSpec } from "../../types";
import { TASK_STATUS_LABEL, taskTone } from "../../theme/labels";
import { Pill } from "../common";

export function TasksPanel({ detail, onError, onChanged }: { detail: ProjectDetail; onError: (s: string) => void; onChanged: () => void }) {
  const [editing, setEditing] = useState<string | "new" | null>(null);
  const tasks = detail.tasks;
  const keyOf = (id: string) => tasks.find((t) => t.id === id)?.key ?? "?";
  const act = async (f: () => Promise<unknown>) => {
    try {
      await f();
      onChanged();
    } catch (e) {
      onError(errText(e));
    }
  };

  return (
    <div className="tasks">
      <div className="panel-bar">
        <span className="muted">{tasks.length === 0 ? "No tasks yet. The lead creates them from the PRD." : "Ordered by priority. Dependencies must pass first."}</span>
        {detail.prd && <button className="btn" onClick={() => setEditing("new")}>+ Add task</button>}
      </div>
      {editing === "new" && <TaskForm tasks={tasks} onCancel={() => setEditing(null)} onSave={(spec) => act(async () => { await api.saveTask(detail.project.id, spec); setEditing(null); })} />}
      {tasks.map((t) =>
        editing === t.id ? (
          <TaskForm key={t.id} task={t} tasks={tasks} onCancel={() => setEditing(null)} onSave={(spec) => act(async () => { await api.saveTask(detail.project.id, spec); setEditing(null); })} />
        ) : (
          <div key={t.id} className={`task-card tone-${taskTone(t.status)}`} data-testid={`task-${t.key}`}>
            <div className="task-head">
              <span className="task-key">{t.key}</span>
              <span className="task-title">{t.title}</span>
              <Pill tone={taskTone(t.status)}>{TASK_STATUS_LABEL[t.status]}</Pill>
            </div>
            <div className="task-meta">
              <span>P{t.priority}</span>
              {t.test_first && <span title="The tester writes tests before the builder implements">test-first</span>}
              {t.depends_on.length > 0 && <span>after {t.depends_on.map(keyOf).join(", ")}</span>}
              {t.attempts > 0 && <span>{t.attempts} attempt{t.attempts > 1 ? "s" : ""}</span>}
              {t.validation_stale && <span className="warn" title="Product code changed after this passed; it will be re-tested">validation stale</span>}
              {t.interrupted && <span className="warn">interrupted</span>}
              {!!t.pending_revision && <span className="warn" title="Edits will apply when the current run ends">edit pending</span>}
              <span className="muted">PRD v{t.prd_version}</span>
            </div>
            {t.description && <p className="task-desc">{t.description}</p>}
            {t.acceptance_criteria.length > 0 && (
              <ul className="criteria">{t.acceptance_criteria.map((c, i) => <li key={i}>{c}</li>)}</ul>
            )}
            {t.blocked_reason && <div className="task-blocked">{t.blocked_reason}</div>}
            {t.feedback && t.status !== "passed" && (
              <details className="feedback">
                <summary>Latest tester feedback</summary>
                <pre>{t.feedback}</pre>
              </details>
            )}
            {t.notes && (
              <details className="feedback">
                <summary>Guidance from the lead</summary>
                <pre>{t.notes}</pre>
              </details>
            )}
            <div className="task-actions">
              {t.status !== "cancelled" && <button className="btn btn-small" onClick={() => setEditing(t.id)}>Edit</button>}
              {(t.status === "blocked" || t.status === "cancelled") && <button className="btn btn-small btn-primary" onClick={() => act(() => api.retryTask(detail.project.id, t.id))}>Retry</button>}
              {!["building", "testing", "cancelled", "passed"].includes(t.status) && <button className="btn btn-small btn-ghost" onClick={() => act(() => api.cancelTask(detail.project.id, t.id))}>Cancel task</button>}
            </div>
          </div>
        ),
      )}
    </div>
  );
}

function TaskForm({ task, tasks, onCancel, onSave }: { task?: Task; tasks: Task[]; onCancel: () => void; onSave: (s: TaskSpec) => void }) {
  const [title, setTitle] = useState(task?.title ?? "");
  const [desc, setDesc] = useState(task?.description ?? "");
  const [criteria, setCriteria] = useState((task?.acceptance_criteria ?? []).join("\n"));
  const [deps, setDeps] = useState<string[]>((task?.depends_on ?? []).map((id) => tasks.find((t) => t.id === id)?.key ?? "").filter(Boolean));
  const [priority, setPriority] = useState(task?.priority ?? 2);
  const [testFirst, setTestFirst] = useState(task?.test_first ?? false);
  return (
    <div className="task-card task-form">
      <input value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Task title" aria-label="Task title" />
      <textarea value={desc} onChange={(e) => setDesc(e.target.value)} placeholder="Description" rows={2} />
      <textarea value={criteria} onChange={(e) => setCriteria(e.target.value)} placeholder="Acceptance criteria, one per line" rows={3} aria-label="Acceptance criteria" />
      <div className="row">
        <label>Priority <select value={priority} onChange={(e) => setPriority(Number(e.target.value))}><option value={1}>1 high</option><option value={2}>2 normal</option><option value={3}>3 low</option></select></label>
        {!task && <label className="check"><input type="checkbox" checked={testFirst} onChange={(e) => setTestFirst(e.target.checked)} /> test-first</label>}
      </div>
      {tasks.filter((t) => t.id !== task?.id).length > 0 && (
        <div className="deps">
          Depends on:{" "}
          {tasks.filter((t) => t.id !== task?.id && t.status !== "cancelled").map((t) => (
            <label key={t.id} className="check"><input type="checkbox" checked={deps.includes(t.key)} onChange={(e) => setDeps(e.target.checked ? [...deps, t.key] : deps.filter((d) => d !== t.key))} /> {t.key}</label>
          ))}
        </div>
      )}
      <div className="row end">
        <button className="btn" onClick={onCancel}>Cancel</button>
        <button className="btn btn-primary" disabled={!title.trim() || !criteria.trim()} onClick={() => onSave({
          key: task?.key, title, description: desc, acceptance_criteria: criteria.split("\n").map((s) => s.trim()).filter(Boolean),
          depends_on: deps, priority, test_first: task ? undefined : testFirst,
        })}>Save</button>
      </div>
    </div>
  );
}

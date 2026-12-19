import { useEffect, useRef, useState } from "react";
import { api, errText } from "../../api";
import type { Attachment, Message, MessageAction, ProjectDetail, StopReason } from "../../types";
import { Markdown, clockTime } from "../common";
import { AttachmentChip, visionNote } from "./Attachments";

const ACTION_LABEL: Record<string, string> = {
  update_prd: "Updated PRD",
  upsert_tasks: "Updated tasks",
  cancel_task: "Cancelled task",
  start_building: "Started building",
  dispatch_builder: "Sent to builder",
  dispatch_tester: "Sent to tester",
  request_clarification: "Asked you a question",
  mark_blocked: "Marked blocked",
  propose_completion: "Proposed completion",
  record_decision: "Recorded decision",
  update_progress_summary: "Updated summary",
  read_attachment: "Read a file",
  search_attachments: "Searched files",
};

/** Badge text: what was read or searched, not just "Read a file". */
export function actionText(a: MessageAction): string {
  const base = ACTION_LABEL[a.name] ?? a.name;
  if (a.name !== "read_attachment" && a.name !== "search_attachments") return base;
  if (a.detail) return `${a.name === "read_attachment" ? (a.repeat ? "Skipped read:" : "Read") : (a.repeat ? "Skipped search:" : "Searched")} ${a.detail}`;
  // Older replies stored only the result text; its first line names the range.
  const m = a.ok && a.name === "read_attachment" ? /^(A\d+) "([^"]+)".*? lines (\d+)-(\d+) of \d+(, pages? [\d-]+)?/.exec(a.result) : null;
  if (m) return `Read ${m[1]} "${m[2]}" lines ${m[3] === m[4] ? m[3] : `${m[3]}-${m[4]}`}${m[5] ?? ""}`;
  return base;
}

export const STOP_LABEL: Record<StopReason, { text: string; why: string }> = {
  action_limit: { text: "Action limit", why: "The lead used all file/tool actions allowed for one reply, then answered from what it had read." },
  repeat_reads: { text: "Stopped repeated reads", why: "The lead asked for content it had already read, so Bench stopped the reads and asked for an answer." },
  continuation_limit: { text: "Continuation limit", why: "This piece of work was continued the maximum number of times." },
  output_limit: { text: "Output limit", why: "The reply reached the maximum output tokens set in Settings." },
  context_limit: { text: "Context limit", why: "There was no room left in the model's context window for more file text, so the lead answered from what fit." },
  unfinished_read: { text: "Reading not finished", why: "Part of the range the lead asked to read is still unread. Say “continue” to pick up there." },
};

// Files attached but not yet sent, per project (kept when switching projects).
const pendingByProject = new Map<string, string[]>();

function newClientId() {
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

export function Chat({ detail, stream, onError }: { detail: ProjectDetail; stream: { id: string; text: string } | null; onError: (s: string) => void }) {
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [pending, setPendingState] = useState<string[]>(() => pendingByProject.get(detail.project.id) ?? []);
  const [dragging, setDragging] = useState(false);
  const [adding, setAdding] = useState(false);
  const [skipped, setSkipped] = useState<string[]>([]);
  const setPending = (ids: string[]) => {
    pendingByProject.set(detail.project.id, ids);
    setPendingState(ids);
  };
  const pendingId = useRef<string | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const p = detail.project;
  const generating = detail.orchestrator_busy || !!stream;
  const queued = detail.orchestrator_pending > 0 && !detail.orchestrator_busy;
  const [retrying, setRetrying] = useState(false);
  // The latest message still has no reply (model error, stop, or app restart).
  const lastReal = [...detail.messages].reverse().find((m) => m.role !== "event");
  const canRetry = !generating && detail.orchestrator_pending === 0 && !!lastReal && (lastReal.role === "user" || lastReal.role === "error");
  const retry = async () => {
    if (retrying) return;
    setRetrying(true);
    try {
      await api.retryReply(p.id);
    } catch (e) {
      onError(errText(e));
    } finally {
      setRetrying(false);
    }
  };

  useEffect(() => {
    const el = list.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [detail.messages.length, stream?.text]);

  const atts = detail.attachments ?? [];
  const pendingAtts = pending.map((id) => atts.find((a) => a.id === id)).filter((a): a is Attachment => !!a);
  const stillProcessing = pendingAtts.some((a) => a.status === "processing");

  const addPaths = async (paths: string[]) => {
    if (!paths.length) return;
    setAdding(true);
    setSkipped([]);
    try {
      const r = await api.addAttachments(p.id, paths);
      const ids = r.attachments.map((a) => a.id);
      const cur = pendingByProject.get(p.id) ?? [];
      setPending([...cur, ...ids.filter((id) => !cur.includes(id))]);
      if (r.skipped.length) setSkipped(r.skipped.map((s) => `${s.path.split("/").pop()}: ${s.reason}`));
    } catch (e) {
      onError(errText(e));
    } finally {
      setAdding(false);
    }
  };
  const pick = async () => {
    try {
      await addPaths(await api.pickAttachmentFiles());
    } catch (e) {
      onError(errText(e));
    }
  };
  const latestAdd = useRef(addPaths);
  latestAdd.current = addPaths;
  const [dropReady, setDropReady] = useState(false);
  useEffect(() => {
    let off: (() => void) | undefined;
    let dead = false;
    api.onDragDrop((e) => {
      if (e.type === "enter" || e.type === "over") setDragging(true);
      else if (e.type === "leave") setDragging(false);
      else if (e.type === "drop") {
        setDragging(false);
        latestAdd.current(e.paths ?? []);
      }
    }).then((u) => { if (dead) u(); else { off = u; setDropReady(true); } });
    return () => { dead = true; setDropReady(false); off?.(); };
  }, [p.id]);

  const send = async () => {
    const t = text.trim();
    if ((!t && pending.length === 0) || sending || adding) return;
    // One client id per message: a double submit is ignored by the backend.
    const id = pendingId.current ?? newClientId();
    pendingId.current = id;
    setSending(true);
    try {
      await api.sendMessage(p.id, t, id, pending);
      setText("");
      setPending([]);
      setSkipped([]);
      pendingId.current = null;
    } catch (e) {
      const m = errText(e);
      if (!m.includes("duplicate")) onError(m);
    } finally {
      setSending(false);
    }
  };

  const empty = detail.messages.length === 0;
  return (
    <div className="chat">
      <div className="chat-list" ref={list} data-testid="chat-list">
        {empty && (
          <div className="chat-empty">
            <div className="pixel">Talk to your lead</div>
            <p>Describe what you want to build in your own words. The lead (your local Qwen model) will ask a few questions if needed, draft a PRD, and break it into tasks. Nothing is built until you say so.</p>
            <p className="muted">Example: "I want a little web app to track my reading list. Just me, runs locally, add books and mark them done."</p>
          </div>
        )}
        {detail.messages.map((m) => <Bubble key={m.id} m={m} atts={(detail.message_attachments ?? []).filter(([mid]) => mid === m.id).map(([, aid]) => atts.find((a) => a.id === aid)).filter((a): a is Attachment => !!a)} />)}
        {stream && stream.text && (
          <div className="msg msg-assistant streaming">
            <div className="msg-meta">Lead · writing…</div>
            <Markdown text={stream.text} />
          </div>
        )}
        {generating && !stream?.text && <div className="msg-system typing">Lead is thinking…</div>}
        {queued && <div className="msg-system">Waiting for the local model (another project is using it)…</div>}
        {canRetry && (
          <div className="msg-system retry-row">
            {lastReal!.role === "user" ? "This message has no reply yet." : "The last reply failed."}{" "}
            <button className="btn btn-small" onClick={retry} disabled={retrying} data-testid="retry-reply">Retry</button>
          </div>
        )}
      </div>
      {detail.questions.length > 0 && (
        <div className="questions">
          <b>Open question{detail.questions.length > 1 ? "s" : ""}:</b>
          <ul>{detail.questions.map((q) => <li key={q.id}>{q.question}</li>)}</ul>
          <span className="muted">Reply below to answer.</span>
        </div>
      )}
      <div className={`composer ${dragging ? "dragging" : ""}`} data-testid="composer-box" data-drop-ready={dropReady ? "yes" : "no"}>
        {dragging && <div className="drop-overlay">Drop files to attach them to this project</div>}
        {(pendingAtts.length > 0 || skipped.length > 0) && (
          <div className="att-pending" data-testid="pending-attachments">
            {pendingAtts.map((a) => (
              <AttachmentChip key={a.id} a={a} visionNote={visionNote(detail)} onRemove={() => setPending(pending.filter((x) => x !== a.id))} />
            ))}
            {skipped.map((s, i) => <div key={i} className="att-skipped">Not attached: {s}</div>)}
          </div>
        )}
        <textarea
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            pendingId.current = null;
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              send();
            }
          }}
          placeholder={pendingAtts.length ? "Say what these files are for (optional)…" : empty ? "Describe your idea…" : "Message the lead (Enter to send, Shift+Enter for a new line)"}
          rows={3}
          aria-label="Message the lead"
          data-testid="composer"
        />
        <div className="composer-actions">
          <button className="btn" onClick={pick} disabled={adding} data-testid="attach" title="Attach documents, screenshots or code (or drag files onto the chat)">
            {adding ? "Adding…" : "Attach files"}
          </button>
          {generating ? (
            <button className="btn" onClick={() => api.stopGeneration(p.id)}>Stop reply</button>
          ) : (
            <span className="hint">{stillProcessing ? "Reading files… you can send now; the lead waits for them." : "Runs locally on your Mac"}</span>
          )}
          <button className="btn btn-primary" onClick={send} disabled={(!text.trim() && pending.length === 0) || sending || adding} data-testid="send">Send</button>
        </div>
      </div>
    </div>
  );
}

function Bubble({ m, atts }: { m: Message; atts: Attachment[] }) {
  if (m.role === "event") {
    return (
      <div className="msg-event">
        <span className="event-time">{clockTime(m.created_at)}</span>
        <Markdown text={m.content} />
      </div>
    );
  }
  const metrics = m.metrics;
  return (
    <div className={`msg msg-${m.role}`}>
      <div className="msg-meta">
        {m.role === "user" ? "You" : m.role === "error" ? "Problem" : "Lead"} · {clockTime(m.created_at)}
        {metrics?.output_tokens != null && (
          <span className="metrics" title={`prompt ${metrics.prompt_tokens ?? "?"} tokens · output ${metrics.output_tokens} tokens · total ${Math.round((metrics.total_ms ?? 0) / 100) / 10}s${metrics.load_ms && metrics.load_ms > 500 ? ` (model load ${Math.round(metrics.load_ms / 100) / 10}s)` : ""}`}>
            {" "}· {metrics.output_tokens} tok{metrics.tokens_per_sec ? ` · ${metrics.tokens_per_sec.toFixed(1)} tok/s` : ""}
          </span>
        )}
      </div>
      {m.role === "user" ? <div className="plain">{m.content}</div> : <Markdown text={m.content} />}
      {atts.length > 0 && (
        <div className="msg-atts" data-testid="message-attachments">
          {atts.map((a) => <AttachmentChip key={a.id} a={a} />)}
        </div>
      )}
      {metrics?.stop_reason && STOP_LABEL[metrics.stop_reason] && (
        <div className={`stop-reason stop-${metrics.stop_reason}`} title={STOP_LABEL[metrics.stop_reason].why} data-testid="stop-reason">
          {STOP_LABEL[metrics.stop_reason].text}
        </div>
      )}
      {m.actions && m.actions.length > 0 && (
        <div className="actions">
          {m.actions.map((a, i) => (
            <span key={i} className={`action ${a.ok ? (a.repeat ? "repeat" : "ok") : "rejected"}`} title={a.result} data-testid="action-badge">
              {a.ok ? (a.repeat ? "↺" : "✓") : "✕"} {actionText(a)}
              {!a.ok && <span className="action-why">: {a.result}</span>}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

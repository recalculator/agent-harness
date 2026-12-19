import { useEffect, useRef, useState } from "react";
import { api, errText } from "../../api";
import type { Message, ProjectDetail } from "../../types";
import { Markdown, clockTime } from "../common";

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
};

function newClientId() {
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

export function Chat({ detail, stream, onError }: { detail: ProjectDetail; stream: { id: string; text: string } | null; onError: (s: string) => void }) {
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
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

  const send = async () => {
    const t = text.trim();
    if (!t || sending) return;
    // One client id per message: a double submit is ignored by the backend.
    const id = pendingId.current ?? newClientId();
    pendingId.current = id;
    setSending(true);
    try {
      await api.sendMessage(p.id, t, id);
      setText("");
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
        {detail.messages.map((m) => <Bubble key={m.id} m={m} />)}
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
      <div className="composer">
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
          placeholder={empty ? "Describe your idea…" : "Message the lead (Enter to send, Shift+Enter for a new line)"}
          rows={3}
          aria-label="Message the lead"
          data-testid="composer"
        />
        <div className="composer-actions">
          {generating ? (
            <button className="btn" onClick={() => api.stopGeneration(p.id)}>Stop reply</button>
          ) : (
            <span className="hint">Runs locally on your Mac</span>
          )}
          <button className="btn btn-primary" onClick={send} disabled={!text.trim() || sending} data-testid="send">Send</button>
        </div>
      </div>
    </div>
  );
}

function Bubble({ m }: { m: Message }) {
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
      {m.actions && m.actions.length > 0 && (
        <div className="actions">
          {m.actions.map((a, i) => (
            <span key={i} className={`action ${a.ok ? "ok" : "rejected"}`} title={a.result}>
              {a.ok ? "✓" : "✕"} {ACTION_LABEL[a.name] ?? a.name}
              {!a.ok && <span className="action-why">: {a.result}</span>}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

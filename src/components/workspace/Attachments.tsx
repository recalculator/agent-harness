import { useState } from "react";
import { api, errText } from "../../api";
import type { Attachment, ProjectDetail } from "../../types";

export function humanSize(b: number): string {
  if (b < 1024) return `${b} B`;
  if (b < 1024 * 1024) return `${(b / 1024).toFixed(1)} KB`;
  return `${(b / (1024 * 1024)).toFixed(1)} MB`;
}

const KIND: Record<string, string> = {
  text: "Text", markdown: "Markdown", code: "Code", csv: "CSV", json: "JSON", pdf: "PDF", docx: "DOCX", image: "Image", unsupported: "Unsupported",
};

export function statusText(a: Attachment): string {
  switch (a.status) {
    case "processing": return "Processing…";
    case "ready": return a.kind === "image" ? "Ready" : "Text extracted";
    case "needs_ocr": return "Needs OCR";
    case "unsupported": return "Not supported";
    default: return "Couldn't read";
  }
}

export function readText(a: Attachment): string {
  if (a.kind === "image" && a.lead_read === "full") return "Viewed by lead";
  switch (a.lead_read) {
    case "full": return "Lead read it in full";
    case "partial": return `Lead read part${a.lead_read_detail ? ` (${a.lead_read_detail})` : ""}`;
    case "overview": return "Lead saw an overview only";
    default: return "Not read by lead yet";
  }
}

function sizeLine(a: Attachment) {
  const bits = [KIND[a.kind] ?? a.kind, humanSize(a.size_bytes)];
  if (a.pages != null) bits.push(`${a.pages} page${a.pages === 1 ? "" : "s"}`);
  else if (a.lines != null && a.kind !== "image") bits.push(`${a.lines} lines`);
  return bits.join(" · ");
}

export function AttachmentChip({ a, onRemove, visionNote }: { a: Attachment; onRemove?: () => void; visionNote?: string | null }) {
  const bad = a.status === "error" || a.status === "unsupported" || a.status === "needs_ocr";
  return (
    <div className={`att-chip att-${a.status}`} data-testid="attachment-chip" data-status={a.status} title={a.status_detail ?? undefined}>
      <div className="att-main">
        <span className="att-ref">A{a.ref_no}</span>
        <span className="att-name">{a.name}</span>
        {a.version > 1 && <span className="att-ver">v{a.version}</span>}
        {onRemove && (
          <button className="att-x" onClick={onRemove} aria-label={`Remove ${a.name}`} title="Don't send this file">×</button>
        )}
      </div>
      <div className="att-sub">
        {sizeLine(a)} · <span className={`att-status ${bad ? "bad" : ""}`}>{statusText(a)}</span>
      </div>
      {a.status_detail && <div className={`att-detail ${bad ? "bad" : ""}`}>{a.status_detail}</div>}
      {visionNote && a.kind === "image" && <div className="att-detail">{visionNote}</div>}
    </div>
  );
}

export function visionNote(detail: ProjectDetail): string | null {
  if (detail.lead_vision === true) return null;
  if (detail.lead_vision === false) return "The selected lead model can't view images. The builder and tester can open it.";
  return "The lead can view images only if the selected model supports vision. The builder and tester can open it.";
}

export function FilesPanel({ detail, onError, onChanged }: { detail: ProjectDetail; onError: (s: string) => void; onChanged: () => void }) {
  const [busy, setBusy] = useState<string | null>(null);
  const atts = detail.attachments ?? [];
  const links = detail.task_attachments ?? [];
  const taskKey = (id: string) => detail.tasks.find((t) => t.id === id)?.key ?? "?";
  const act = async (id: string, f: () => Promise<void>) => {
    setBusy(id);
    try { await f(); onChanged(); } catch (e) { onError(errText(e)); } finally { setBusy(null); }
  };
  if (atts.length === 0) {
    return (
      <div className="files-empty" data-testid="files-panel">
        <p><b>No reference files yet.</b></p>
        <p className="muted">Attach requirements, documents, screenshots or code in the chat (Attach button, or drag files onto the chat). The lead uses them for planning, and linked files go to the builder and tester with each task.</p>
      </div>
    );
  }
  return (
    <div className="files" data-testid="files-panel">
      <p className="muted files-note">Bench keeps its own read-only copy of each file in its app data folder; your original is never changed or deleted. Removing a file only takes it out of future context and assignments.</p>
      <table className="files-table">
        <thead><tr><th>File</th><th>Status</th><th>Lead</th><th>Tasks</th><th /></tr></thead>
        <tbody>
          {[...atts].reverse().map((a) => {
            const used = links.filter(([, aid]) => aid === a.id).map(([tid]) => taskKey(tid));
            const replaced = !!a.superseded_by;
            const off = !a.in_context || replaced;
            return (
              <tr key={a.id} className={off ? "off" : ""} data-testid="file-row" data-name={a.name} data-active={off ? "no" : "yes"}>
                <td>
                  <div><span className="att-ref">A{a.ref_no}</span> <b>{a.name}</b>{a.version > 1 && <span className="att-ver"> v{a.version}</span>}</div>
                  <div className="muted small">{sizeLine(a)} · added {new Date(a.created_at).toLocaleString()}</div>
                  <div className="muted small" title={a.source_path}>from {a.source_path}</div>
                </td>
                <td>
                  <div className={a.status === "ready" ? "" : "bad"}>{statusText(a)}{a.truncated ? " (truncated)" : ""}</div>
                  {a.status_detail && <div className="small muted">{a.status_detail}</div>}
                </td>
                <td className="small">{readText(a)}</td>
                <td className="small">{used.length ? used.join(", ") : <span className="muted">—</span>}</td>
                <td>
                  {replaced ? (
                    <span className="muted small">Replaced by a newer version</span>
                  ) : a.in_context ? (
                    <button className="btn btn-small" disabled={busy === a.id} onClick={() => act(a.id, () => api.removeAttachment(detail.project.id, a.id))} data-testid="file-remove">Remove from context</button>
                  ) : (
                    <button className="btn btn-small" disabled={busy === a.id} onClick={() => act(a.id, () => api.restoreAttachment(detail.project.id, a.id))} data-testid="file-restore">Use again</button>
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

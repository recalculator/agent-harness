import { describe, expect, it } from "vitest";
import { actionText } from "./Chat";

describe("action badges name the file and range", () => {
  it("uses the recorded detail for new replies", () => {
    expect(actionText({ name: "read_attachment", ok: true, result: "", detail: 'A1 "spec.pdf" lines 201-400, pages 13-25' })).toBe('Read A1 "spec.pdf" lines 201-400, pages 13-25');
    expect(actionText({ name: "read_attachment", ok: true, result: "", detail: 'A1 "spec.pdf" lines 1-200: already read, skipped', repeat: true })).toBe('Skipped read: A1 "spec.pdf" lines 1-200: already read, skipped');
    expect(actionText({ name: "search_attachments", ok: true, result: "", detail: '"backups" in A2' })).toBe('Searched "backups" in A2');
  });
  it("recovers the range from older stored replies (the ones in the bug report)", () => {
    const old = 'A1 "CUBE Template (Spring 2026).pptx.pdf" (PDF, 1.7 MB, 39 pages, 587 lines) lines 201-201 of 587, page 13. This is reference material';
    expect(actionText({ name: "read_attachment", ok: true, result: old })).toBe('Read A1 "CUBE Template (Spring 2026).pptx.pdf" lines 201, page 13');
    const old2 = 'A1 "CUBE Template (Spring 2026).pptx.pdf" (PDF, 1.7 MB, 39 pages, 587 lines) lines 1-200 of 587, pages 1-12. This is';
    expect(actionText({ name: "read_attachment", ok: true, result: old2 })).toBe('Read A1 "CUBE Template (Spring 2026).pptx.pdf" lines 1-200, pages 1-12');
  });
  it("leaves other actions alone", () => {
    expect(actionText({ name: "update_prd", ok: true, result: "PRD saved" })).toBe("Updated PRD");
  });
});

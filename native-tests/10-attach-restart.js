// Relaunch on the data from 08-attach with the original files moved away:
// attachments, statuses, removals and versions must survive, and the lead must
// still read the managed copy.
const detail = async (i) => { const d = await inv("get_dashboard"); return inv("get_project", { projectId: d.slots[i].project.id }); };
await run("attachments survive relaunch with originals gone", async () => {
  await waitFor(() => q('[data-testid="room-0"]'), 10000, "app ready"); await closeModal();
  const d = await detail(0);
  const sum = d.attachments.map((a) => a.ref_no + ":" + a.name + ":v" + a.version + ":" + a.status + ":" + (a.in_context ? "in" : "out") + (a.superseded_by ? ":replaced" : "")).join(" ");
  log("A attachments: " + sum);
  if (d.attachments.length !== 14) throw new Error("expected 14 rows, got " + d.attachments.length);
  const by = (n) => d.attachments.filter((a) => a.name === n);
  if (by("notes.md")[0].in_context) throw new Error("removal not preserved");
  if (!by("spec.md").some((a) => a.version === 2 && !a.superseded_by)) throw new Error("v2 not preserved");
  if (by("scanned-contract.pdf")[0].status !== "needs_ocr") throw new Error("status not preserved");
  if ((await detail(1)).attachments.length !== 0) throw new Error("B gained files");
  log("message chips after relaunch: " + (d.message_attachments || []).length);
  await openRoom(0);
  click([...qa('[role="tab"]')].find((t) => t.textContent.startsWith("Files")));
  await waitFor(() => qa('[data-testid="file-row"]').length === 14, 8000, "14 file rows");
});
await run("lead still reads the managed copies", async () => {
  click([...qa('[role="tab"]')].find((t) => t.textContent.startsWith("Chat")) || q('[role="tab"]'));
  await sleep(300);
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("Quote the release codename from Product spec.docx and the export format requirement from page 2 of requirements.pdf. Brief.");
  const b = await waitReply(n + 1, 300000);
  log("reply: " + b.text.replace(/\s+/g, " ").slice(0, 400));
  if (!/MARIGOLD-42/.test(b.text)) throw new Error("docx not read after relaunch");
  if (!/CSV/i.test(b.text)) throw new Error("pdf page 2 not read after relaunch");
});
done();

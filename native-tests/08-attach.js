// Attachments in the real packaged app: picker button, drag-and-drop, statuses,
// lead reading (real qwen3:8b), Files tab, removal, versions, dedupe, isolation, vision.
// BENCH_TEST_PICK_FILES (set by the runner) stands in for the macOS open panel;
// ui_test_drop delivers Tauri's own drag-drop event with real file paths.
const F = "/private/tmp/claude-501/s/985942868234/scratchpad/native/attfix";
const SAMPLES = ["/private/tmp/claude-501/s/985942868234/scratchpad/native/attsamples/a", "/private/tmp/claude-501/s/985942868234/scratchpad/native/attsamples/b"];
const dropReady = () => waitFor(() => q('[data-testid="composer-box"][data-drop-ready="yes"]'), 8000, "drop listener ready");
const pendingChips = () => qa('[data-testid="pending-attachments"] [data-testid="attachment-chip"]');
const chipInfo = (el) => el.getAttribute("data-status") + " | " + el.innerText.replace(/\s+/g, " ").slice(0, 200);
const detail = async (i) => { const d = await inv("get_dashboard"); return inv("get_project", { projectId: d.slots[i].project.id }); };
async function waitProcessed(n) {
  await waitFor(() => pendingChips().length >= n && !pendingChips().some((c) => c.getAttribute("data-status") === "processing"), 90000, n + " chips processed");
}
const tab = (name) => [...qa('[role="tab"]')].find((t) => t.textContent.startsWith(name));

await run("setup two projects on disposable samples", async () => {
  await waitFor(() => q('[data-testid="room-0"]'), 10000, "app ready"); await closeModal();
  const s = await inv("get_settings"); s.model = "qwen3:8b"; await inv("save_settings", { settings: s });
  await inv("configure_project", { slot: 0, name: "Files A", path: SAMPLES[0] });
  await inv("configure_project", { slot: 1, name: "Files B", path: SAMPLES[1] });
  await sleep(400);
});

await run("Attach button (multi-select) shows name, type, size and status for each file", async () => {
  await openRoom(0);
  click(q('[data-testid="attach"]'));
  await waitProcessed(11);
  const chips = pendingChips().map(chipInfo);
  chips.forEach((c) => log("  chip: " + c));
  const by = (name) => chips.find((c) => c.includes(name)) || "";
  const expect = { "Product spec.docx": "ready", "requirements.pdf": "ready", "scanned-contract.pdf": "needs_ocr", "broken.pdf": "error", "budget.xlsx": "unsupported", "huge-log.txt": "error", "data.csv": "ready", "config.json": "ready", "util.py": "ready", "notes.md": "ready", "spec.md": "ready" };
  for (const [n, st] of Object.entries(expect)) if (!by(n).startsWith(st)) throw new Error(n + " expected " + st + ", got: " + by(n));
  if (!by("scanned-contract.pdf").includes("OCR")) throw new Error("scan not explained");
  if (!by("huge-log.txt").includes("Too large")) throw new Error("size limit not explained");
  if (!by("budget.xlsx").includes("CSV")) throw new Error("xlsx not explained");
  if (!by("requirements.pdf").includes("3 pages")) throw new Error("page count missing");
});

await run("drag-and-drop adds more files to the same pending message", async () => {
  await dropReady();
  await inv("ui_test_drop", { paths: [F + "/Downloads/operations-manual.txt", F + "/Downloads/red-square.png"] });
  await waitProcessed(13);
  log("  dropped: " + pendingChips().slice(-2).map(chipInfo).join(" || "));
  if (!pendingChips().some((c) => c.innerText.includes("operations-manual.txt"))) throw new Error("drop did not attach");
  if (!q('[data-testid="pending-attachments"]').innerText.includes("can't view images")) throw new Error("no vision limitation note for the image");
});

await run("send with an explaining message; the lead answers from the files", async () => {
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("These are reference files for this project. From Product spec.docx: what is the release codename and the maximum note length? From operations-manual.txt: when do nightly backups run? Answer briefly and name the file each answer came from.");
  const b = await waitReply(n + 1, 400000);
  log("  reply: " + short(b.text) + " …");
  log("  reply full: " + b.text.replace(/\s+/g, " ").slice(0, 700));
  if (pendingChips().length !== 0) throw new Error("pending chips not cleared after send");
  const sent = qa('[data-testid="message-attachments"]').slice(-1)[0];
  log("  chips on the sent message: " + sent.querySelectorAll('[data-testid="attachment-chip"]').length);
  if (!/MARIGOLD-42/i.test(b.text)) throw new Error("lead did not use the DOCX content");
  if (!/120/.test(b.text)) throw new Error("note length missing");
  if (!/03:15|3:15/.test(b.text)) throw new Error("backup time (only in line 4321 of the large manual) not answered correctly");
});

await run("Files tab: project-level list with status and what the lead actually read", async () => {
  click(tab("Files"));
  await waitFor(() => qa('[data-testid="file-row"]').length >= 13, 10000, "file rows");
  qa('[data-testid="file-row"]').forEach((r) => log("  row: " + r.getAttribute("data-name") + " | " + r.innerText.replace(/\s+/g, " ").slice(0, 230)));
  const row = (n) => q(`[data-testid="file-row"][data-name="${n}"]`);
  if (!row("Product spec.docx").innerText.includes("Lead read it in full")) throw new Error("docx should be read in full");
  if (row("scanned-contract.pdf").innerText.includes("Lead read")) throw new Error("scan must not be shown as read");
  if (!row("operations-manual.txt").innerText.match(/4321/)) throw new Error("manual read status missing");
});

await run("remove a file from context (original kept)", async () => {
  const row = () => q('[data-testid="file-row"][data-name="notes.md"]');
  click(row().querySelector('[data-testid="file-remove"]'));
  await waitFor(() => row().getAttribute("data-active") === "no", 8000, "row inactive");
  const d = await detail(0);
  const a = d.attachments.find((x) => x.name === "notes.md");
  log("  notes.md in_context=" + a.in_context + " stored copy=" + a.stored_path);
  if (!d.messages.some((m) => m.role === "event" && m.content.includes("removed from the project's context"))) throw new Error("no event message");
});

await run("same file name with new content becomes v2; identical content is not duplicated", async () => {
  const before = (await detail(0)).attachments.length;
  await dropReady();
  await inv("ui_test_drop", { paths: [F + "/Other/spec.md"] });
  await waitFor(() => qa('[data-testid="file-row"]').length === before + 1, 15000, "v2 row");
  const d = await detail(0);
  const v = d.attachments.filter((a) => a.name === "spec.md").map((a) => "v" + a.version + (a.superseded_by ? " replaced" : " active"));
  log("  spec.md versions: " + v.join(", "));
  if (!v.includes("v1 replaced") || !v.includes("v2 active")) throw new Error("versioning wrong");
  await dropReady();
  await inv("ui_test_drop", { paths: [F + "/Downloads/data.csv"] });
  await sleep(2500);
  const after = (await detail(0)).attachments.length;
  log("  rows after re-dropping identical data.csv: " + after + " (was " + (before + 1) + ")");
  if (after !== before + 1) throw new Error("identical file duplicated");
  // Clear the pending chips from these drops so they don't ride along later.
  qa('[data-testid="pending-attachments"] .att-x').forEach((x) => click(x));
});

await run("project isolation: project B sees none of A's files", async () => {
  await openRoom(1);
  const d = await detail(1);
  if (d.attachments.length !== 0) throw new Error("B has attachments");
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("Are any reference files attached to this project? If so, name them; if not, say none. One sentence.");
  const b = await waitReply(n + 1, 300000);
  log("  B reply: " + short(b.text));
  if (/MARIGOLD|Product spec|operations-manual/i.test(b.text)) throw new Error("A's files leaked into B");
});

await run("vision model sees an image; text model is told it can't", async () => {
  const s = await inv("get_settings"); s.model = "gemma3:4b"; await inv("save_settings", { settings: s });
  await openRoom(0);
  click(tab("Files"));
  await dropReady();
  await inv("ui_test_drop", { paths: [F + "/Downloads/red-square.png"] });
  await sleep(1500);
  // Identical image is already attached: the drop re-selects it for this message.
  await waitFor(() => pendingChips().length >= 1, 10000, "image chip");
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("What single colour fills the attached image red-square.png? Answer with one word.");
  const b = await waitReply(n + 1, 300000);
  log("  gemma3:4b reply: " + short(b.text));
  const d = await detail(0);
  log("  lead_vision=" + d.lead_vision + " red-square lead_read=" + d.attachments.find((a) => a.name === "red-square.png").lead_read);
  if (!/red/i.test(b.text)) throw new Error("vision model did not see the image");
  s.model = "qwen3:8b"; await inv("save_settings", { settings: s });
});
done();

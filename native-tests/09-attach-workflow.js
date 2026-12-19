// Full workflow: a requirement that exists ONLY in an uploaded DOCX goes
// attachment -> real Qwen lead (PRD + task linked to the file) -> Start building
// -> real Claude builder implements it -> real Claude tester verifies it.
const W = "/private/tmp/claude-501/s/985942868234/scratchpad/native/attwf";
const detail = async (i) => { const d = await inv("get_dashboard"); return inv("get_project", { projectId: d.slots[i].project.id }); };
const dropReady = () => waitFor(() => q('[data-testid="composer-box"][data-drop-ready="yes"]'), 8000, "drop listener ready");
const pendingChips = () => qa('[data-testid="pending-attachments"] [data-testid="attachment-chip"]');
await run("setup", async () => {
  await waitFor(() => q('[data-testid="room-0"]'), 10000, "app ready"); await closeModal();
  const s = await inv("get_settings"); s.model = "qwen3:8b"; s.claude_model = "haiku"; await inv("save_settings", { settings: s });
  await inv("configure_project", { slot: 0, name: "Notes Req", path: W + "/notes" });
  await sleep(400);
});
await run("attach the requirements document by drag-and-drop and ask the lead to plan from it", async () => {
  await openRoom(0);
  await dropReady();
  await inv("ui_test_drop", { paths: [W + "/docs/Notes API requirements.docx"] });
  await waitFor(() => pendingChips().length === 1 && pendingChips()[0].getAttribute("data-status") === "ready", 30000, "docx ready");
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("Please implement the requirement in the attached document for this notes app. Write a short PRD and create exactly one small task for it, linking the attached document to the task. Do not start building yet.");
  const b = await waitReply(n + 1, 400000);
  log("lead: " + short(b.text));
  let d = await detail(0);
  log("tasks: " + d.tasks.map((t) => t.key + " " + t.title + " :: " + t.acceptance_criteria.join(" / ")).join(" || "));
  log("task links: " + JSON.stringify(d.task_attachments));
  if (!d.tasks.length) {
    // One nudge if the small model only talked.
    const n2 = bubbles().filter((b) => !b.cls.includes("streaming")).length;
    await sendViaUI("Please create the PRD and the one task now with your tools, and link the attached document (A1) to the task.");
    const b2 = await waitReply(n2 + 1, 400000);
    log("lead (nudge): " + short(b2.text));
    d = await detail(0);
    log("tasks: " + d.tasks.map((t) => t.key + " " + t.title + " :: " + t.acceptance_criteria.join(" / ")).join(" || "));
    log("task links: " + JSON.stringify(d.task_attachments));
  }
  if (!d.tasks.length) throw new Error("lead created no task");
  const a = d.attachments[0];
  log("lead_read of the docx: " + a.lead_read + " (" + a.lead_read_detail + ")");
});
await run("Start building; builder and tester run with the document", async () => {
  click(await waitFor(() => q('[data-testid="start-building"]'), 10000, "start button"));
  const end = Date.now() + 40 * 60000;
  let d;
  while (Date.now() < end) { d = await detail(0); if (["finished", "blocked"].includes(d.project.state)) break; await sleep(5000); }
  log("project: " + d.project.state + (d.project.blocked_reason ? " (" + d.project.blocked_reason + ")" : ""));
  log("tasks: " + d.tasks.map((t) => t.key + ":" + t.status + ":a" + t.attempts).join(", "));
  for (const r of [...d.runs].reverse()) log("  run " + r.role + "/" + (r.phase || "-") + " " + r.status + " :: " + (r.summary || "").replace(/\s+/g, " ").slice(0, 260));
  if (d.project.state !== "finished") throw new Error("project did not finish");
});
done();

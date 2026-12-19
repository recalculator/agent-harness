const PATHS = ["/private/tmp/claude-501/s/985942868234/scratchpad/native/wf2/notes-web", "/private/tmp/claude-501/s/985942868234/scratchpad/native/wf2/notes-b", "/private/tmp/claude-501/s/985942868234/scratchpad/native/wf2/notes-c"];
const NAMES = ["Web Notes", "Health", "Trim"];
const MIN = 60000;
const dash = () => inv("get_dashboard");
const detail = async (i) => { const d = await dash(); return inv("get_project", { projectId: d.slots[i].project.id }); };
const activeRuns = (det) => det.runs.filter((r) => r.status === "running" || r.status === "starting");
let peak = { claude: 0, testers: 0, perProject: 0 }, violations = [];
async function monitor() {
  while (!window.__stopMon) {
    try {
      const d = await dash();
      const qd = d.queue;
      peak.claude = Math.max(peak.claude, qd.claude_active); peak.testers = Math.max(peak.testers, qd.tester_active);
      if (qd.claude_active > qd.limits.max_claude_workers) violations.push("claude " + qd.claude_active);
      if (qd.tester_active > qd.limits.max_testers) violations.push("testers " + qd.tester_active);
      for (let i = 0; i < 3; i++) if (d.slots[i]) {
        const det = await inv("get_project", { projectId: d.slots[i].project.id });
        const a = activeRuns(det); peak.perProject = Math.max(peak.perProject, a.length);
        if (a.length > 1) violations.push("project " + (i + 1) + " has " + a.map((r) => r.role).join("+"));
      }
    } catch (e) {}
    await sleep(1000);
  }
}
async function sendAndWait(text, t = 4 * MIN) {
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI(text);
  return waitReply(n + 1, t);
}
async function ensureTasks(i, text) {
  await openRoom(i);
  let b = await sendAndWait(text);
  log("slot " + (i + 1) + " lead: " + short(b.text));
  let det = await detail(i);
  if (!det.tasks.length) { b = await sendAndWait("Please create the PRD and the single task now with your tools."); det = await detail(i); }
  if (!det.prd || !det.tasks.length) throw new Error("no PRD/task in slot " + (i + 1));
  for (const t of det.tasks) log("slot " + (i + 1) + " task " + t.key + " [" + t.status + "] " + t.title + " :: " + t.acceptance_criteria.join(" / "));
}
await run("setup: models via Settings UI, three projects", async () => {
  await waitFor(() => q('[data-testid="room-0"]'), 10000, "ready");
  if (!q('[data-testid="model-select"]')) click(q('[aria-label="Settings"]'));
  const sel = await waitFor(() => { const x = q('[data-testid="model-select"]'); return x && [...x.options].some((o) => o.value === "qwen3:8b") && x; }, 15000, "models");
  fill(sel, "qwen3:8b");
  fill(q('input[placeholder="Your Claude Code default"]'), "haiku");
  click([...qa('button')].find((b) => b.textContent === "Save settings"));
  await waitFor(() => [...qa('.ok')].some((e) => e.textContent === "Saved"), 5000, "saved");
  const diag = q('.modal').innerText;
  log("settings shows: " + (diag.match(/Signed in[^\n]*/) || ["(no sign-in line)"])[0]);
  await closeModal();
  for (let i = 0; i < 3; i++) await inv("configure_project", { slot: i, name: NAMES[i], path: PATHS[i] });
  await sleep(500);
});
await run("describe features to the lead; inspect PRD + task", async () => {
  await ensureTasks(0, "Feature request: empty or whitespace-only notes must be rejected. POST /api/notes returns HTTP 400 with an error message, and the web page shows the text 'Note cannot be empty.' when you try to add one. Add a Playwright browser test for the page behavior (Playwright is already set up, see AGENTS.md). Write the PRD and exactly one task now. Do not start building yet.");
  click([...qa('[role=tab]')].find((t) => t.textContent.startsWith("PRD")));
  const prd = await waitFor(() => { const el = q('.tab-body .md'); return el && el.innerText.length > 50 && el; }, 10000, "PRD");
  log("slot 1 PRD (" + prd.innerText.length + " chars): " + short(prd.innerText));
  await ensureTasks(1, "Write the PRD and exactly one tiny task: add GET /api/health that returns JSON {\"ok\":true}, with a unit test. Do not start building yet.");
  await ensureTasks(2, "Write the PRD and exactly one tiny task: addNote must trim surrounding whitespace from the note text before storing it, with a unit test. Do not start building yet.");
});
monitor();
await run("click Start building in all three projects", async () => {
  for (let i = 0; i < 3; i++) {
    await openRoom(i);
    click(await waitFor(() => q('[data-testid="start-building"]'), 10000, "start button slot " + (i + 1)));
    await waitFor(async () => true, 100);
    await sleep(800);
    log("slot " + (i + 1) + " state after Start: " + (await detail(i)).project.state);
  }
  const d = await dash();
  log("queued/working across slots: " + d.slots.map((s, i) => (i + 1) + ":" + s.project.state + "/" + (s.active_run ? s.active_run.role : "-") + "/" + JSON.stringify(s.counts)).join("  "));
});
await run("Stop current run in slot 3 kills the worker and pauses; Resume continues", async () => {
  await openRoom(2);
  await waitFor(async () => false, 1).catch(() => {});
  const end = Date.now() + 10 * MIN; let det;
  while (Date.now() < end) { det = await detail(2); if (activeRuns(det).some((r) => r.role === "builder" && r.pid)) break; await sleep(1000); }
  const run0 = activeRuns(det)[0]; if (!run0) throw new Error("slot 3 builder never started");
  log("slot 3 builder running, pid " + run0.pid + "; clicking Stop current run");
  log("STOP_PID " + run0.pid);
  click(await waitFor(() => [...qa('.ws-controls .btn')].find((b) => b.textContent.includes("Stop")), 5000, "stop button"));
  await waitFor(async () => false, 1).catch(() => {});
  let after; const e2 = Date.now() + 30000;
  while (Date.now() < e2) { after = await detail(2); if (!activeRuns(after).length) break; await sleep(500); }
  const r = after.runs.find((x) => x.id === run0.id);
  log("after Stop: project=" + after.project.state + " run=" + r.status + " task=" + after.tasks[0].status + " interrupted=" + after.tasks[0].interrupted);
  if (activeRuns(after).length || after.project.state !== "paused" || r.status !== "cancelled") throw new Error("stop did not cancel+pause");
  await sleep(4000);
  if (activeRuns(await detail(2)).length) throw new Error("work started while paused");
  click(await waitFor(() => q('[data-testid="resume"]'), 5000, "resume"));
  await sleep(1500);
  log("after Resume: " + (await detail(2)).project.state);
});
await run("Pause slot 2: current run finishes, nothing new starts; Resume", async () => {
  await openRoom(1);
  let det = await detail(1);
  const end = Date.now() + 10 * MIN;
  while (Date.now() < end && !activeRuns(det).length && det.project.state === "running") { await sleep(1000); det = await detail(1); }
  if (det.project.state !== "running") { log("slot 2 already " + det.project.state + " (" + JSON.stringify(det.tasks.map((t) => t.status)) + "); pausing anyway"); }
  const wasRunning = activeRuns(det)[0];
  click(await waitFor(() => [...qa('.ws-controls .btn')].find((b) => b.textContent === "Pause"), 5000, "pause button"));
  await sleep(1000);
  det = await detail(1);
  log("after Pause: project=" + det.project.state + ", active run kept=" + (wasRunning ? activeRuns(det).some((r) => r.id === wasRunning.id) : "n/a"));
  const e2 = Date.now() + 10 * MIN;
  while (Date.now() < e2 && activeRuns(det).length) { await sleep(1000); det = await detail(1); }
  const runsBefore = det.runs.length;
  await sleep(15000);
  det = await detail(1);
  log("15s after the run ended while paused: new runs=" + (det.runs.length - runsBefore) + ", tasks=" + JSON.stringify(det.tasks.map((t) => t.status)));
  if (det.runs.length !== runsBefore) throw new Error("work was dispatched while paused");
  const resume = q('[data-testid="resume"]');
  if (resume) { click(resume); await sleep(1000); }
  log("after Resume: " + (await detail(1)).project.state);
});
await run("all three projects finish", async () => {
  const end = Date.now() + 40 * MIN;
  while (Date.now() < end) {
    const d = await dash();
    const states = d.slots.map((s) => s.project.state);
    if (states.every((s) => s === "finished" || s === "blocked")) break;
    await sleep(5000);
  }
  for (let i = 0; i < 3; i++) {
    const det = await detail(i);
    log("slot " + (i + 1) + ": " + det.project.state + (det.project.blocked_reason ? " (" + det.project.blocked_reason + ")" : "") + " tasks=" + JSON.stringify(det.tasks.map((t) => t.key + ":" + t.status + ":a" + t.attempts)));
    for (const r of [...det.runs].reverse()) log("   run " + r.role + "/" + (r.phase || "-") + " " + r.status + " session=" + (r.session_id || "").slice(0, 8) + " files=" + JSON.stringify(r.changed_files) + " :: " + short(r.summary || r.error || ""));
  }
  log("concurrency peaks: " + JSON.stringify(peak) + " violations: " + JSON.stringify(violations));
});
await run("change a requirement on the finished project -> failing re-test drives fix + retest", async () => {
  await openRoom(0);
  click([...qa('[role=tab]')].find((t) => t.textContent.startsWith("Tasks")));
  await sleep(500);
  click(await waitFor(() => [...qa('.task-card .btn')].find((b) => b.textContent === "Edit"), 5000, "edit"));
  const crit = await waitFor(() => q('textarea[aria-label="Acceptance criteria"]'), 5000, "criteria box");
  fill(crit, crit.value.trim() + "\nEach note in the page list shows its creation time formatted as HH:MM after the note text.");
  click([...qa('.task-form .btn-primary')].find((b) => b.textContent === "Save"));
  await sleep(1000);
  let det = await detail(0);
  log("after edit: stale=" + det.tasks[0].validation_stale + " status=" + det.tasks[0].status + " project=" + det.project.state);
  const runsBefore = det.runs.length;
  click(await waitFor(() => q('[data-testid="start-building"]'), 8000, "start (re-test) button"));
  const end = Date.now() + 30 * MIN;
  while (Date.now() < end) { det = await detail(0); if (["finished", "blocked"].includes(det.project.state) && det.runs.length > runsBefore) break; await sleep(5000); }
  log("slot 1 after requirement change: " + det.project.state + " task=" + det.tasks[0].status + " attempts=" + det.tasks[0].attempts);
  const newRuns = det.runs.slice(0, det.runs.length - runsBefore).reverse();
  for (const r of newRuns) log("   run " + r.role + "/" + (r.phase || "-") + " " + r.status + " :: " + short(r.summary || r.error || ""));
  const seq = newRuns.map((r) => r.role).join(">");
  log("sequence: " + seq);
  if (!/tester>builder>tester/.test(seq)) throw new Error("expected tester(fail) > builder(fix) > tester(retest)");
});
window.__stopMon = true;
log("final concurrency peaks: " + JSON.stringify(peak) + " violations: " + JSON.stringify(violations));
done();

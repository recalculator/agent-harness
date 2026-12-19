// Queue a new tiny task in slot 2, then quit the app (normal quit) while its builder runs.
const detail = async (i) => { const d = await inv("get_dashboard"); return inv("get_project", { projectId: d.slots[i].project.id }); };
const activeRuns = (det) => det.runs.filter((r) => r.status === "running" || r.status === "starting");
await run("queue a task and quit while the builder works", async () => {
  await waitFor(() => q('[data-testid="room-1"]'), 10000, "ready"); await closeModal();
  await openRoom(1);
  const before = (await detail(1)).tasks.length;
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("Add exactly one more tiny task: GET /api/count returns JSON {\"count\": <number of notes>}, with a unit test. Create the task now; do not start building.");
  await waitReply(n + 1, 240000);
  let det = await detail(1);
  log("tasks: " + det.tasks.map((t) => t.key + ":" + t.status).join(", "));
  if (det.tasks.length <= before) throw new Error("lead did not add the task");
  click(await waitFor(() => q('[data-testid="start-building"]'), 10000, "start"));
  const end = Date.now() + 600000;
  while (Date.now() < end) { det = await detail(1); if (activeRuns(det).some((r) => r.pid)) break; await sleep(1000); }
  const r = activeRuns(det)[0];
  if (!r) throw new Error("builder never started");
  log("QUIT_PID " + r.pid + " run " + r.id.slice(0, 8) + " role " + r.role);
  await sleep(5000);
  log("QUIT_NOW");
});

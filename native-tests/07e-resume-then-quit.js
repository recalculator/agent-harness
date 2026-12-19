// Slot 2 has queued/interrupted work: Resume (or Start) it, wait until a real
// Claude worker is running, then quit the app normally (Apple Event quit).
const detail = async (i) => { const d = await inv("get_dashboard"); return inv("get_project", { projectId: d.slots[i].project.id }); };
const activeRuns = (det) => det.runs.filter((r) => r.status === "running" || r.status === "starting");
await run("resume slot 2 and quit while a worker runs", async () => {
  await waitFor(() => q('[data-testid="room-2"]'), 10000, "ready"); await closeModal();
  await openRoom(2);
  let det = await detail(2);
  log("before: project=" + det.project.state + " tasks=" + det.tasks.map((t) => t.key + ":" + t.status).join(", "));
  if (det.project.state !== "running") {
    const btn = await waitFor(() => q('[data-testid="resume"]') || q('[data-testid="start-building"]'), 10000, "resume/start button");
    click(btn);
  }
  const end = Date.now() + 600000;
  while (Date.now() < end) { det = await detail(2); if (activeRuns(det).some((r) => r.pid)) break; await sleep(1000); }
  const r = activeRuns(det)[0];
  if (!r || !r.pid) throw new Error("no worker started");
  await sleep(4000); // let it get properly underway
  log("QUIT_PID " + r.pid + " run " + r.id.slice(0, 8) + " role " + r.role);
  log("QUIT_NOW");
});

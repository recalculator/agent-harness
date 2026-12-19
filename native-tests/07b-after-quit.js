const detail = async (i) => { const d = await inv("get_dashboard"); return inv("get_project", { projectId: d.slots[i].project.id }); };
await run("relaunch after quitting mid-run: interrupted, nothing re-run silently, Resume finishes", async () => {
  await waitFor(() => q('[data-testid="room-1"]'), 10000, "ready"); await closeModal();
  let det = await detail(1);
  const last = det.runs[0];
  const t = det.tasks.find((x) => x.id === last.task_id);
  log("on relaunch: project=" + det.project.state + " lastRun=" + last.role + "/" + last.status + " task=" + t.key + ":" + t.status + " interrupted=" + t.interrupted);
  if (det.project.state !== "interrupted" || last.status !== "interrupted" || !t.interrupted) throw new Error("interrupted work not recorded as interrupted");
  const runsBefore = det.runs.length;
  await sleep(8000);
  det = await detail(1);
  if (det.runs.length !== runsBefore) throw new Error("work was re-run without the user resuming");
  log("no automatic re-run after 8s");
  await openRoom(1);
  log("chat shows: " + short([...qa('.msg-event')].slice(-1)[0]?.innerText || "(no event)"));
  click(await waitFor(() => q('[data-testid="resume"]'), 5000, "resume"));
  const end = Date.now() + 1800000;
  while (Date.now() < end) { det = await detail(1); if (["finished", "blocked"].includes(det.project.state)) break; await sleep(5000); }
  log("after Resume: " + det.project.state + " tasks=" + det.tasks.map((x) => x.key + ":" + x.status).join(", "));
  for (const r of det.runs.slice(0, det.runs.length - runsBefore + 1).reverse()) log("   run " + r.role + " " + r.status + " :: " + short(r.summary || r.error || ""));
  if (det.project.state !== "finished") throw new Error("did not finish after resume");
});
done();

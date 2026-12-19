// Packaged app: an unfinished range read survives "continue" (checkpoint), with
// no re-reading of what was already read and no build started.
const FILE = "/private/tmp/claude-501/s/985942868234/scratchpad/loop/ops-manual-v2.txt";
const detail = async () => { const d = await inv("get_dashboard"); return inv("get_project", { projectId: d.slots[0].project.id }); };
const lastActs = async () => { const d = await detail(); const m = [...d.messages].reverse().find((x) => x.role === "assistant"); return { m, acts: (m.actions || []).filter((a) => a.name === "read_attachment") }; };
const ranges = [];
await run("drop the manual and ask for a 600-line range", async () => {
  await waitFor(() => q('[data-testid="room-0"]'), 10000, "app ready"); await closeModal();
  await openRoom(0);
  await waitFor(() => q('[data-testid="composer-box"][data-drop-ready="yes"]'), 8000, "drop ready");
  await inv("ui_test_drop", { paths: [FILE] });
  await waitFor(() => qa('[data-testid="pending-attachments"] [data-testid="attachment-chip"][data-status="ready"]').length === 1, 30000, "chip ready");
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("Go through lines 2000 to 2600 of ops-manual-v2.txt section by section and tell me if any line in that range differs from the ordinary boilerplate. Quote it with its line number.");
  const b = await waitReply(n + 1, 500000);
  const { m, acts } = await lastActs();
  acts.forEach((a) => ranges.push(a.detail));
  log("reply 1: " + b.text.replace(/\s+/g, " ").slice(0, 900));
  log("reads 1: " + JSON.stringify(acts.map((a) => a.detail)) + " stop=" + (m.metrics || {}).stop_reason);
});
for (const k of [2, 3]) {
  await run("continue #" + (k - 1) + " resumes from the unread part", async () => {
    const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
    await sendViaUI("continue");
    const b = await waitReply(n + 1, 500000);
    const { m, acts } = await lastActs();
    log("reply " + k + ": " + b.text.replace(/\s+/g, " ").slice(0, 900));
    log("reads " + k + ": " + JSON.stringify(acts.map((a) => a.detail)) + " stop=" + (m.metrics || {}).stop_reason);
    const fresh = acts.filter((a) => !a.repeat).map((a) => a.detail);
    for (const r of fresh) if (ranges.includes(r)) throw new Error("re-read an earlier range: " + r);
    fresh.forEach((r) => ranges.push(r));
    const d = await detail();
    if (d.project.state === "running" || d.runs.length) throw new Error("a build started");
  });
}
done();

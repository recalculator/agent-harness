// The reported bug, in the real packaged app on a copy of the user's data:
// the template-slides question (an attached 39-page PDF) and then
// "Okay, can you keep going?". Real qwen3:8b via Ollama.
const detail = async () => { const d = await inv("get_dashboard"); return inv("get_project", { projectId: d.slots[0].project.id }); };
const badges = () => qa('[data-testid="chat-list"] .msg:last-child [data-testid="action-badge"]').map((b) => b.innerText);
let pid;
await run("open the affected project; its history is intact", async () => {
  await waitFor(() => q('[data-testid="room-0"]'), 10000, "app ready"); await closeModal();
  await openRoom(0);
  const d = await detail(); pid = d.project.id;
  log("project: " + d.project.name + " path=" + d.project.path + " messages=" + d.messages.length + " attachments=" + d.attachments.map((a) => a.name + ":" + a.status).join(","));
  if (!d.project.path.includes("scratchpad")) throw new Error("project not repointed at the disposable copy");
});
await run("original question (Retry on the unanswered message): progress and a grounded answer", async () => {
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await inv("retry_reply", { projectId: pid });
  const b = await waitReply(n, 400000);
  log("reply: " + b.text.replace(/\s+/g, " ").slice(0, 1400));
  log("badges: " + JSON.stringify(badges()));
  const stop = q('[data-testid="chat-list"] .msg:last-child [data-testid="stop-reason"]');
  log("stop chip: " + (stop ? stop.innerText : "none"));
  if (/Stopped after the maximum number of action rounds/.test(b.text)) throw new Error("old limit message");
  if (b.text.replace(/Lead ·.*?tok/, "").trim().length < 80) throw new Error("no useful answer");
  if (badges().some((t) => t === "✓ Read a file")) throw new Error("generic badge");
});
await run("'Okay, can you keep going?' continues without restarting or starting a build", async () => {
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("Okay, can you keep going?");
  const b = await waitReply(n + 1, 400000);
  log("reply: " + b.text.replace(/\s+/g, " ").slice(0, 1400));
  log("badges: " + JSON.stringify(badges()));
  const d = await detail();
  log("project state after: " + d.project.state + " active runs: " + d.runs.filter((r) => r.status === "running").length);
  if (d.project.state === "running") throw new Error("'keep going' started a build");
  if (d.runs.length) throw new Error("a worker run was created");
  if (badges().some((t) => /Sent to (tester|builder)/.test(t)) && !b.text.includes("nothing is being built yet")) throw new Error("dispatch saved before start but reply not corrected");
  if (/Stopped after the maximum number of action rounds/.test(b.text)) throw new Error("old limit message");
});
done();

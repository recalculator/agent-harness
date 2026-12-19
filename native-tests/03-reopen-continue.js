// Run after 02 on the same data dir: the app was quit and is launched again.
const CODES = ["HERON", "OTTER", "LYNX"];
await run("conversations survived quit + relaunch", async () => {
  await waitFor(() => q('[data-testid="room-0"]'), 10000, "app ready");
  await closeModal();
  const d = await inv("get_dashboard");
  for (let i = 0; i < 3; i++) {
    const det = await inv("get_project", { projectId: d.slots[i].project.id });
    log("slot " + (i + 1) + " after relaunch: " + det.messages.length + " messages, busy=" + det.orchestrator_busy + ", pending=" + det.orchestrator_pending);
    if (det.messages.length < 20) throw new Error("history lost in slot " + (i + 1));
  }
});
for (let i = 0; i < 3; i++) {
  await run("slot " + (i + 1) + ": continue the conversation after relaunch", async () => {
    await openRoom(i);
    const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
    await sendViaUI("We just restarted the app. What is this project's codename? One word.");
    const b = await waitReply(n + 1, 180000);
    log("slot " + (i + 1) + " says: " + short(b.text));
    if (!b.text.toUpperCase().includes(CODES[i])) throw new Error("lost its context after restart");
  });
}
done();

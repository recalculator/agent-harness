await run("relaunch after the app was killed mid-reply", async () => {
  await waitFor(() => q('[data-testid="room-1"]'), 10000, "ready"); await closeModal();
  await openRoom(1);
  await sleep(800);
  const last = bubbles().slice(-1)[0];
  log("last bubble after relaunch: " + last.cls + " :: " + short(last.text));
  if (!last.text.includes("Interrupted-work test")) throw new Error("user message lost");
  if (busy()) throw new Error("shows a stuck busy/streaming state");
  if (!q('[data-testid="retry-reply"]')) throw new Error("no Retry for the unanswered message");
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  click(q('[data-testid="retry-reply"]'));
  const b = await waitReply(n, 240000);
  log("retry reply: " + b.cls + " :: " + short(b.text));
  if (!b.cls.includes("msg-assistant")) throw new Error("retry failed");
  const users = bubbles().filter((x) => x.cls.includes("msg-user") && x.text.includes("Interrupted-work test")).length;
  if (users !== 1) throw new Error("user message duplicated: " + users);
});
done();

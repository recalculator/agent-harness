await run("original crash path: 'Hi' to existing project with no model selected", async () => {
  await waitFor(() => q('[data-testid="room-0"]'), 10000, "app ready");
  await closeModal();
  await openRoom(0);
  const n = bubbles().length;
  log("existing bubbles: " + n);
  await sendViaUI("Hi");
  const b = await waitReply(n + 1, 20000);
  log("reply: " + b.cls + " :: " + short(b.text));
  if (!b.text.includes("No local model selected")) throw new Error("expected a clear no-model error");
  if (!q('[data-testid="retry-reply"]')) throw new Error("Retry not offered");
});
await run("choose qwen3:8b in Settings via the UI, then Retry", async () => {
  click(q('[aria-label="Settings"]'));
  const sel = await waitFor(() => { const s = q('[data-testid="model-select"]'); return s && [...s.options].some((o) => o.value === "qwen3:8b") && s; }, 15000, "model list");
  fill(sel, "qwen3:8b");
  click([...qa('button')].find((b) => b.textContent === "Save settings"));
  await waitFor(() => [...qa('.ok')].some((e) => e.textContent === "Saved"), 5000, "saved");
  await closeModal();
  const n = bubbles().length;
  click(q('[data-testid="retry-reply"]'));
  const b = await waitReply(n, 180000);
  log("reply after retry: " + b.cls + " :: " + short(b.text));
  if (!b.cls.includes("msg-assistant")) throw new Error("expected a real lead reply");
  const users = bubbles().filter((x) => x.cls.includes("msg-user")).length;
  log("user bubbles (should be unchanged by retry): " + users);
});
await run("realistic product request in the existing project", async () => {
  const n = bubbles().length;
  await sendViaUI("I'd like a small settings screen for this desktop app where I can pick light or dark theme and it's remembered between launches. Just tell me how you'd scope it; don't start building.");
  const b = await waitReply(n + 1, 240000);
  log("reply: " + b.cls + " :: " + short(b.text));
  if (!b.cls.includes("msg-assistant")) throw new Error("expected a lead reply");
});
done();

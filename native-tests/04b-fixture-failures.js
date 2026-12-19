// Recoverable failures through the real UI. FAKE_PORT is substituted by the runner.
async function setSettings(patch) {
  click(q('[aria-label="Settings"]'));
  await waitFor(() => q('[data-testid="model-select"]'), 8000, "settings");
  const s = await inv("get_settings");
  if (patch.ollama_url !== undefined) {
    const url = [...qa('.modal input')].find((i) => i.value === s.ollama_url);
    fill(url, patch.ollama_url);
  }
  if (patch.model_ui !== undefined) {
    const sel = await waitFor(() => { const x = q('[data-testid="model-select"]'); return [...x.options].some((o) => o.value === patch.model_ui) && x; }, 15000, "model option " + patch.model_ui);
    fill(sel, patch.model_ui);
  }
  click([...qa('button')].find((b) => b.textContent === "Save settings"));
  await waitFor(() => [...qa('.ok')].some((e) => e.textContent === "Saved"), 5000, "saved");
  await closeModal();
}
async function expectError(label, needle) {
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI(label + ": hello?");
  const b = await waitReply(n + 1, 60000);
  log(label + " -> " + b.cls + " :: " + short(b.text));
  if (!b.cls.includes("msg-error")) throw new Error("expected an in-app error");
  if (!b.text.toLowerCase().includes(needle)) throw new Error("error text missing '" + needle + "'");
  if (!q('[data-testid="retry-reply"]')) throw new Error("Retry not offered");
  if (busy()) throw new Error("still shows busy after the error");
}
await run("open slot 1", async () => { await waitFor(() => q('[data-testid="room-0"]'), 10000, "ready"); await closeModal(); await openRoom(0); });
await run("stream cut off mid-reply (fixture server, real app)", async () => {
  await setSettings({ ollama_url: "http://127.0.0.1:FAKE_PORT/cutoff" });
  await expectError("cutoff", "cut off");
  log("partial text kept: " + lastBubble().text.includes("This reply will"));
});
await run("unreadable response (fixture server, real app)", async () => {
  await setSettings({ ollama_url: "http://127.0.0.1:FAKE_PORT/garbage" });
  await expectError("garbage", "could not read");
});
await run("restore real Ollama + qwen3:8b and Retry the failed reply", async () => {
  await setSettings({ ollama_url: "http://127.0.0.1:11434" });
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  click(await waitFor(() => q('[data-testid="retry-reply"]'), 5000, "retry button"));
  const b = await waitReply(n, 180000);
  log("retry -> " + b.cls + " :: " + short(b.text));
  if (!b.cls.includes("msg-assistant")) throw new Error("retry did not recover");
});
done();

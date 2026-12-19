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
await run("Ollama unavailable (URL with nothing listening, set via Settings UI)", async () => {
  await setSettings({ ollama_url: "http://127.0.0.1:9" });
  await expectError("ollama down", "not reachable");
});
await run("selected model missing (qwen3.5:9b not installed; set via save_settings since the picker lists only installed models)", async () => {
  await setSettings({ ollama_url: "http://127.0.0.1:11434" });
  const s = await inv("get_settings"); s.model = "qwen3.5:9b"; await inv("save_settings", { settings: s });
  await expectError("missing model", "not installed");
});
await run("stream cut off mid-reply (fixture server, real app)", async () => {
  await setSettings({ ollama_url: "http://127.0.0.1:FAKE_PORT/cutoff" });
  await expectError("cutoff", "cut off");
  log("partial text kept: " + lastBubble().text.includes("This reply will"));
});
await run("unreadable response (fixture server, real app)", async () => {
  await setSettings({ ollama_url: "http://127.0.0.1:FAKE_PORT/garbage" });
  await expectError("garbage", "could not read");
});
await run("model without tool calling: real gemma3:4b via the Settings UI", async () => {
  await setSettings({ ollama_url: "http://127.0.0.1:11434" });
  await sleep(800);
  await setSettings({ model_ui: "gemma3:4b" });
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("Say hello in five words.");
  const b = await waitReply(n + 1, 240000);
  log("gemma3:4b -> " + b.cls + " :: " + short(b.text));
  if (!b.cls.includes("msg-assistant") || !b.text.includes("does not support tool calling")) throw new Error("expected plain chat with a clear note");
});
await run("back to qwen3:8b via the UI, Retry recovers and app is fully usable", async () => {
  await setSettings({ model_ui: "qwen3:8b" });
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("Final check after all failures: reply with just OK.");
  const b = await waitReply(n + 1, 240000);
  log("qwen3:8b -> " + b.cls + " :: " + short(b.text));
  if (!b.cls.includes("msg-assistant")) throw new Error("not recovered");
});
done();

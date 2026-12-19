const SAMPLES = ["/private/tmp/claude-501/s/985942868234/scratchpad/native/samples/notes-a", "/private/tmp/claude-501/s/985942868234/scratchpad/native/samples/notes-b", "/private/tmp/claude-501/s/985942868234/scratchpad/native/samples/notes-c"];
const CODES = ["HERON", "OTTER", "LYNX"];
const SHORT = ["Keep answers to one or two sentences for now.", "What language is this project written in?", "Does it have any dependencies?", "How do I run its tests?", "Which file stores the notes?", "Is there a web UI?", "What port does it use?", "Thanks, that's helpful."];
let ok = true;
async function setup() {
  await waitFor(() => q('[data-testid="room-0"]'), 10000, "app ready");
  await closeModal();
  const s = await inv("get_settings");
  if (s.model !== "qwen3:8b") { s.model = "qwen3:8b"; await inv("save_settings", { settings: s }); }
  for (let i = 0; i < 3; i++) await inv("configure_project", { slot: i, name: "Notes " + CODES[i], path: SAMPLES[i] });
  await sleep(500);
}
await run("setup three projects", setup);
for (let i = 0; i < 3; i++) {
  await run("slot " + (i + 1) + ": 10 short messages via the UI", async () => {
    await openRoom(i);
    const msgs = ["Remember this: the codename for this project is " + CODES[i] + ". Reply with just OK.", ...SHORT, "What is this project's codename? Answer with one word."];
    for (const [k, m] of msgs.entries()) {
      const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
      await sendViaUI(m);
      const b = await waitReply(n + 1, 180000);
      if (!b.cls.includes("msg-assistant")) throw new Error("message " + (k + 1) + " got " + b.cls + ": " + short(b.text));
      if (k === msgs.length - 1) {
        log("slot " + (i + 1) + " codename answer: " + short(b.text));
        if (!b.text.toUpperCase().includes(CODES[i])) throw new Error("did not remember its own codename");
        for (const other of CODES.filter((c) => c !== CODES[i])) if (b.text.toUpperCase().includes(other)) throw new Error("leaked another project's codename " + other);
      }
    }
    log("slot " + (i + 1) + ": " + msgs.length + " messages answered");
  });
}
await run("stored conversations are separate per project", async () => {
  const d = await inv("get_dashboard");
  for (let i = 0; i < 3; i++) {
    const det = await inv("get_project", { projectId: d.slots[i].project.id });
    const users = det.messages.filter((m) => m.role === "user");
    const mine = users.filter((m) => m.content.includes(CODES[i])).length;
    const foreign = users.filter((m) => CODES.some((c) => c !== CODES[i] && m.content.includes(c))).length;
    log("slot " + (i + 1) + ": " + users.length + " user msgs, " + det.messages.filter((m) => m.role === "assistant").length + " replies, own-code msgs=" + mine + ", foreign=" + foreign);
    if (foreign || users.length !== 10) throw new Error("conversation mixing or wrong count in slot " + (i + 1));
  }
});
await run("multiline product idea, follow-up, PRD generation (slot 3)", async () => {
  await openRoom(2);
  let n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("New feature idea for Tiny Notes:\n- each note can be deleted\n- deleting asks for no confirmation\n- the list updates immediately\n\nAsk me one question if anything is unclear.");
  let b = await waitReply(n + 1, 240000);
  log("idea reply: " + short(b.text));
  n = bubbles().filter((x) => !x.cls.includes("streaming")).length;
  await sendViaUI("Only via the web UI and the API, no undo needed. Please write the PRD and a single task now; don't start building.");
  b = await waitReply(n + 1, 300000);
  log("PRD reply: " + short(b.text) + " | actions: " + [...qa('.msg:last-child .action')].map((a) => a.textContent).join(", "));
  click([...qa('[role=tab]')].find((t) => t.textContent.startsWith("PRD")));
  const prd = await waitFor(() => { const el = q('.tab-body .md'); return el && el.innerText.length > 50 && el; }, 10000, "PRD content");
  log("PRD tab shows " + prd.innerText.length + " chars, starts: " + short(prd.innerText));
  click([...qa('[role=tab]')].find((t) => t.textContent.startsWith("Tasks")));
  await sleep(300);
  log("tasks shown: " + qa('.task-card .task-title').map((t) => t.textContent).join(" | "));
  if (!qa('.task-card').length) throw new Error("no task generated");
});
await run("switch projects while a reply streams", async () => {
  await openRoom(0);
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("Describe in about 120 words how you would add tags to notes. No tools, just explain.");
  await waitFor(() => q('.msg.streaming'), 120000, "streaming started");
  const partial = q('.msg.streaming').innerText.length;
  await openRoom(1);
  await sleep(400);
  if (q('.msg.streaming')) throw new Error("slot 1 shows slot 0's streaming reply");
  log("slot 2 opened mid-stream: no foreign streaming bubble; busy=" + busy());
  await openRoom(0);
  await sleep(400);
  const back = q('.msg.streaming');
  log("back in slot 1: streaming bubble " + (back ? "restored with " + back.innerText.length + " chars (was " + partial + " when we left)" : "already finished"));
  const b = await waitReply(n + 1, 180000);
  if (!b.cls.includes("msg-assistant")) throw new Error("stream did not finish into a reply");
  log("final reply length " + b.text.length);
});
await run("double-click Send creates one message", async () => {
  const usersBefore = bubbles().filter((b) => b.cls.includes("msg-user")).length;
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  fill(q('[data-testid="composer"]'), "Double click test: reply with just OK.");
  await sleep(100);
  click(q('[data-testid="send"]')); click(q('[data-testid="send"]'));
  await waitReply(n + 1, 120000);
  await sleep(1500);
  const usersAfter = bubbles().filter((b) => b.cls.includes("msg-user")).length;
  log("user bubbles before/after double-click: " + usersBefore + " -> " + usersAfter);
  if (usersAfter !== usersBefore + 1) throw new Error("double click produced " + (usersAfter - usersBefore) + " messages");
});
await run("submit while a reply is pending", async () => {
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("First: what is 2+2? One word.");
  await sleep(300);
  await sendViaUI("Second: what is 3+3? One word.");
  await waitFor(() => bubbles().filter((b) => b.cls.includes("msg-assistant")).length >= 0 && bubbles().filter((b) => !b.cls.includes("streaming")).length >= n + 4 && !busy(), 240000, "both replies");
  const tail = bubbles().slice(-4).map((b) => (b.cls.includes("user") ? "U:" : "A:") + short(b.text).slice(-40));
  log("last four: " + tail.join(" || "));
});
await run("Stop a reply, then send another", async () => {
  const n = bubbles().filter((b) => !b.cls.includes("streaming")).length;
  await sendViaUI("Write a 300-word story about a lighthouse. No tools.");
  await waitFor(() => q('.msg.streaming') && q('.msg.streaming').innerText.length > 40, 120000, "streaming");
  click([...qa('.chat .btn')].find((x) => x.textContent === "Stop reply"));
  const b = await waitReply(n + 1, 30000);
  log("stopped reply ends with: " + b.text.slice(-30).replace(/\s+/g, " "));
  if (!b.text.includes("stopped")) throw new Error("reply not marked stopped");
  const n2 = bubbles().filter((x) => !x.cls.includes("streaming")).length;
  await sendViaUI("After stopping: reply with just OK.");
  const b2 = await waitReply(n2 + 1, 120000);
  log("next reply: " + short(b2.text));
  if (!b2.cls.includes("msg-assistant")) throw new Error("could not chat after stop");
});
done();

// Shared helpers for native scenarios (concatenated before each scenario).
const B = window.__bt;
const { run, waitFor, q, qa, fill, click, log, sleep, inv, done } = B;
async function closeModal() { const c = q('[aria-label="Close"]'); if (c) { click(c); await sleep(200); } }
async function openRoom(i) {
  if (q('[data-testid="back"]')) { click(q('[data-testid="back"]')); await sleep(300); }
  click(await waitFor(() => q(`[data-testid="room-${i}"]`), 8000, `room ${i}`));
  return waitFor(() => q('[data-testid="composer"]'), 8000, "composer");
}
const bubbles = () => qa('[data-testid="chat-list"] .msg').map((el) => ({ cls: el.className, text: el.innerText }));
const lastBubble = () => bubbles().filter((b) => !b.cls.includes("streaming")).slice(-1)[0];
const busy = () => !!q('.chat .typing') || !!q('.msg.streaming') || [...qa('.chat .btn')].some((b) => b.textContent === "Stop reply");
async function sendViaUI(text) {
  fill(q('[data-testid="composer"]'), text);
  await sleep(100);
  click(q('[data-testid="send"]'));
}
async function waitReply(prevCount, timeout = 180000) {
  await waitFor(() => bubbles().filter((b) => !b.cls.includes("streaming")).length > prevCount && !busy(), timeout, "lead reply");
  await sleep(300);
  return lastBubble();
}
const short = (s) => s.replace(/\s+/g, " ").slice(0, 160);

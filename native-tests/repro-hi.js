// Reproduce: open the project in slot 1 and send "Hi" through the real UI.
const { run, waitFor, q, fill, click, log, sleep, done } = window.__bt;
await run("send Hi in slot 1", async () => {
  const close = await waitFor(() => q('[aria-label="Close"]') || q('[data-testid="room-0"]'), 10000, "app ready");
  if (q('[aria-label="Close"]')) click(q('[aria-label="Close"]'));
  click(await waitFor(() => q('[data-testid="room-0"]'), 5000, "room 0"));
  const box = await waitFor(() => q('[data-testid="composer"]'), 8000, "composer");
  fill(box, "Hi");
  await sleep(200);
  log("clicking Send");
  click(q('[data-testid="send"]'));
  await sleep(6000);
  log("still alive 6s after Send; chat text: " + q('[data-testid="chat-list"]').innerText.slice(-400));
});
done();

// Start a long reply; the runner force-kills the app (SIGKILL) once KILL_NOW is logged.
await run("start a long reply then get killed", async () => {
  await waitFor(() => q('[data-testid="room-1"]'), 10000, "ready"); await closeModal();
  await openRoom(1);
  await sendViaUI("Interrupted-work test: write 250 words about tide pools. No tools.");
  await waitFor(() => q('.msg.streaming') && q('.msg.streaming').innerText.length > 30, 120000, "streaming");
  log("KILL_NOW");
  await sleep(60000);
});

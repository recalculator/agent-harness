// New project on fresh data: project created via the same command the folder
// picker flow calls (native file dialog can't be scripted), then "Hi" via the UI.
const { run, waitFor, q, fill, click, log, sleep, inv, done } = window.__bt;
await run("new project send Hi", async () => {
  await waitFor(() => q('[data-testid="room-1"]'), 10000, "app ready");
  if (q('[aria-label="Close"]')) click(q('[aria-label="Close"]'));
  await inv("configure_project", { slot: 1, name: "Fresh", path: "/private/tmp/claude-501/s/985942868234/scratchpad/new-proj-sample" });
  await sleep(500);
  click(await waitFor(() => q('[data-testid="room-1"]'), 5000, "room 1"));
  fill(await waitFor(() => q('[data-testid="composer"]'), 8000, "composer"), "Hi");
  log("clicking Send");
  click(q('[data-testid="send"]'));
  await sleep(5000);
  log("still alive after Send");
});
done();

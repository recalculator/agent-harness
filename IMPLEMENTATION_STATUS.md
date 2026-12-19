# Implementation status

Last updated: 2026-12-19

## Summary

Bench builds as a native macOS app (`Bench.app`) and runs the full loop against the
real local model and real Claude Code: chat → PRD → tasks → start → tester
(test-first) → builder → tester (validate) → finished. This was driven through the
real packaged app's UI.

## 2026-12-19: crash on sending a chat message (fixed)

**Symptom.** Sending any message to a project's lead quit the whole app.

**Root cause.** Tauri runs synchronous `#[tauri::command]` functions on the macOS
main thread, which has no Tokio runtime context. `send_message` (and `save_prd`)
started the lead's reply with `tokio::spawn`. That panicked with "there is no
reactor running…" inside a WebKit IPC callback, and a panic there cannot unwind,
so the process aborted (SIGABRT, "failed to initiate panic"). The saved model
setting was irrelevant. The engine tests missed it because they run inside a Tokio
test runtime.

**Evidence.** Reproduced in the packaged pre-fix app launched through LaunchServices,
both on a copy of the user's data and on a fresh project. stderr showed
`thread 'main' panicked at src/engine.rs:300:9: there is no reactor running`, and
new `bench-*.ips` crash reports appeared, matching the user's two reports.

**Fix.** The engine keeps a handle to Tauri's runtime and spawns on it from any
thread. Also:
- A panic inside a reply is contained: it becomes an error message, and the app
  keeps working.
- Every failure releases the lead's busy state and keeps the user's message.
- A failed reply shows an error and **Retry**, which replies once without
  re-adding the message.
- A panic hook writes to `bench.log`, and locks tolerate poisoning.
- Ollama errors are specific: not running, model not installed, model without tool
  support (falls back to plain chat with a note), cut-off stream (partial text
  kept), and unreadable response.

**Regression test.** `chat_commands_work_from_a_thread_without_tokio_context` calls
the commands from a plain thread. It reproduces the exact panic with the old code
and passes with the fix.

## How native verification was done

The packaged app at `src-tauri/target/release/bundle/macos/Bench.app` was launched
through LaunchServices (`open -n`, as Finder does) with real Ollama (`qwen3:8b`)
and the real Claude Code CLI on the subscription login.

macOS denied this session Accessibility and event-posting permission, so OS-level
clicks were not possible. The UI was driven instead by a test-only script that the
app injects into its own webview when `BENCH_UI_SCRIPT` is set. It clicks and types
through real DOM events in the real native window, and the real Tauri backend
handles everything. These are DOM events, not mouse events from the OS.

Tests used copies of the data (`BENCH_DATA_DIR`) and disposable sample projects.
Scenarios are in `native-tests/`; run them with
`native-tests/run.sh <scenario> <data-dir>`. The runner also records peak memory,
leftover worker processes, panics in `bench.log`, and new crash reports.

## Verification

| Area | How verified | Result |
|---|---|---|
| Original crash: "Hi" to the existing project (`model: null`) | Native UI, final build, copy of the user's data | Clear "No local model selected" error and Retry. Chose qwen3:8b in Settings, then Retry gave a real reply with no duplicate message. Realistic request then produced a PRD and tasks. 0 panics, 0 crash reports |
| Plain Finder-style launch (`open Bench.app`, no test env) | Native, final build, user's real data | Starts and quits cleanly; data unchanged |
| 10 short messages in each of 3 slots; isolation | Native UI | 10 user + 10 lead messages per project. Each lead remembered only its own codename; no cross-project messages |
| Multiline idea, follow-up question, PRD generation | Native UI | Lead asked a follow-up, then wrote the PRD and a task |
| Switch projects mid-stream; return | Native UI | No foreign text; the in-progress reply is restored |
| Double-click Send; send while pending; Stop then send | Native UI | One message; both replies in order; Stop then send works |
| Close and reopen | Native UI | History persists; context remembered |
| Ollama not running | Native UI, live | Specific error + Retry; Retry works after restoring Ollama |
| Model not installed | Native, live (set via the settings command, because the picker lists only installed models) | "not installed … `ollama pull`" error |
| Model without tool support (`gemma3:4b`) | Native UI, live | Plain reply plus a note that it can't update PRD or tasks |
| Stream cut off mid-reply; invalid response | Native UI against a **local fake Ollama fixture** (`native-tests/fake_ollama.py`) + Rust tests with a fragmenting HTTP server | Partial text kept with "cut off" and Retry; "could not read" error |
| App killed (SIGKILL) mid-reply, relaunch | Native UI | Message kept, no stuck busy state, Retry gives one full reply |
| Full workflow in 3 slots (Playwright web sample + 2 Node samples) | Native UI, real Qwen + real Claude Code (haiku) | All three finished. Tester wrote tests first, builder implemented, tester validated. Playwright ran (`npx playwright test --workers=1 --trace retain-on-failure`). I re-ran `npm test` and Playwright in the samples myself: all pass, matching what Bench showed |
| Failing check drives fix + retest | Native UI (changed a requirement on a finished project) | Tester failed it, builder fixed it, tester passed it |
| Global limits | Native (sampled during the run) | Peaks: 2 Claude workers, 1 tester, 1 worker per project; 0 violations |
| Stop current run | Native UI + process watcher | Real `claude` process and its group gone; run cancelled; project paused; Resume continues and finishes |
| Pause / Resume | Native UI | Current run finishes; nothing new for 15 s; Resume finishes |
| Quit mid-run (Apple Event quit), relaunch | Native UI + process sampler, final build | Worker stopped within ~1 s and reaped before the app exited. On relaunch: Interrupted with an explanation in chat, no automatic rerun, Resume finishes |
| Subscription login, no API fallback | Native, app launched with a fake `ANTHROPIC_API_KEY` in its environment | Settings show the Claude subscription. Every Claude init reported `apiKeySource: none`. The key never reached logs or the DB. Builder and tester sessions are separate per project |
| Permission checks stay on | Live | Commands needing approval are denied, not auto-approved |
| Rust | `cargo test` | 100 passed, 1 ignored (opt-in live test) |
| Frontend | `tsc`, vitest | Clean, 7/7 |
| Preview UI | Playwright against the **labeled preview backend** (not native) | 8/8 |

## Problems found by native testing and fixed (2026-12-19)

- **Stop before Claude saved the session.** Resume then pointed `--resume` at a
  session that didn't exist. Claude reports that only in `errors` and
  `startup_failure_reason` (the result text is empty), so Bench retried three times,
  counted each as an attempt, and blocked the task. Now it starts a fresh session
  and doesn't count an attempt. Other startup failures block with Claude's real
  error instead of looping.
- **Playwright silently denied in workers.** Testers appended `echo "EXIT=$?"` or
  redirected output to `/tmp`. Headless Claude Code denies those (they need approval
  and nobody can give it). Workers are now told the rules up front. Permissions were
  not loosened.
- **Deliberate failing experiments counted as failures.** A tester ran mutation
  experiments on a copy outside the project. Testers are now told to run only real
  checks of the project. The strict rule that a failing check is a failure stays.
- **All tasks blocked, project still "running".** The project now shows Blocked,
  with the reasons.
- **Changed criteria on a finished project couldn't be re-tested.** Start building
  now restarts validation.
- **A macOS quit orphaned the running worker.** Quitting via Cmd+Q, Dock or an Apple
  Event skips the deferrable exit event. Shutdown now also runs on the final exit
  event, and affected projects are marked Interrupted.

## Known limitations

- Native UI tests use DOM events injected into the real app, not OS-level mouse
  and keyboard events, because macOS denied Accessibility permission. The folder
  picker (a native dialog) was not scripted; projects in tests were created with
  the same backend command the picker calls.
- "Model not installed" was set through the settings command, because the UI
  picker only offers installed models.
- A cut-off or garbage stream from Ollama was tested against a local fixture
  server, not a real Ollama failure.
- A real Claude usage limit was not hit; that path is fixture-verified.
- On this 16 GB Mac, memory pressure sat at "warn" during testing, mostly from
  other apps (a 7.8 GB VM and Chrome). It reached "critical" once during the
  3-slot workflow. qwen3:8b used about 6.2 GB; Bench about 60–96 MB plus about
  130–200 MB for WebKit.
- Small local models sometimes phrase replies loosely, or may not create a task
  when asked; backend state stays authoritative.
- The app is unsigned (right-click → Open the first time). No auto-update.
- Qwen 3.5 is not installed on the dev machine; testing used `qwen3:8b`.
- Token usage is shown only when Claude reports it.

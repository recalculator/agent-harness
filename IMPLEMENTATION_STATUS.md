# Implementation status

Last updated: 2026-12-19

## Summary

Bench builds as a native macOS app (`Bench.app`) and runs the full loop against the
real local model and real Claude Code: chat → PRD → tasks → start → tester
(test-first) → builder → tester (validate) → finished. This was driven through the
real packaged app's UI.

## 2026-12-19: lead file-reading loop (fixed)

- **Root cause.** Traced with a logging proxy on a copy of the affected conversation.
  - qwen3:8b called `read_attachment(start_line=201, end_line=200)`: the start line advanced but the end line stayed at its first value. Bench clamped that to one line and pointed at the next line, so each of the 6 rounds read one line.
  - The limit round then saved an empty reply.
  - "Continue" had no record of the reads, so it replayed them.
  - Tool calls and results were correctly passed back to the model, and nothing was truncated.
- **Fixes.**
  - Backwards ranges read forward.
  - Per-reply read tracking per file version. Repeat reads and reads of files already in context are refused.
  - A reserved final answer round with tools off, plus a grounded fallback.
  - A checkpoint holds the goal, reads, findings and remaining work. "Continue" resumes from it, at most 3 times.
  - A context-window guard.
  - Ranges the model asked for stay owed until read, and the model is nudged back to finish them, at most twice per reply.
  - A lone small file is inlined whole.
  - `start_building` requires build intent, so "keep going" can't start a build.
  - Dispatches saved before start get an explicit "nothing is being built yet" note.
  - Badges show file and range; stop reasons are labeled.
- **Tests.** 136 Rust tests, including repeated reads, multi-section reads, context retention, limit recovery, continuation and fabricated coverage. 10 vitest tests.
- **Packaged app** (`src-tauri/target/release/bundle/macos/Bench.app`), on a copy of the user's data with the project pointed at a disposable folder copy:
  - `native-tests/11-lead-read-loop.js`: the original question got a template-grounded answer; "Okay, can you keep going?" continued with no build (0 runs, project idle).
  - `native-tests/12-continue-reading.js`: each "continue" resumed exactly at the unread line with no re-reads.
- **Limitation.** With an 8K context, dense text allows about 150 lines per reply. Long range scans need several "continue" messages and can exceed the 3-continuation cap; Bench then states exactly which lines remain.

## 2026-12-19: file attachments

Supported formats, limits and behaviour are listed in the README under
"Reference files". Verified in the packaged `Bench.app` with real qwen3:8b,
gemma3:4b and Claude Code (haiku, subscription login, `apiKeySource: none`):

- `native-tests/08-attach.js`, all 9 steps pass:
  - **Attach button**, 11 files at once. Each chip shows name, type, size and
    status:
    - ready: docx, pdf, csv, json, py, md;
    - Needs OCR: a scanned PDF made with `sips`;
    - error: a corrupt PDF and a 30 MB file;
    - unsupported: xlsx, with the reason.
  - **Drag-and-drop** of two more files, including a PNG, with the "this model
    can't view images" note.
  - **Lead answers.** Sent with an explaining message; the lead answered from
    the DOCX and from line 4321 of a 6,000-line manual.
  - **Files tab** shows what the lead read: full, part (lines 4321), or not
    read for unreadable files.
  - **Remove from context** keeps the stored copy.
  - **Versions and duplicates.** Same name with new content → v2; an identical
    file is not duplicated.
  - **Isolation.** Project B sees none of project A's files.
  - **Vision.** gemma3:4b named the colour of the attached image.
- `native-tests/10-attach-restart.js`: relaunched with the original files moved
  away. All 14 rows, statuses, the removal and v2 survived, and the lead still
  quoted the DOCX and page 2 of the PDF from Bench's copies.
- `native-tests/09-attach-workflow.js`: a requirement that exists only in an
  uploaded DOCX (HTTP 413, `{"error":"NOTE_TOO_LONG","max":80}`).
  - **Lead:** read the DOCX in full, wrote the PRD, created T1 with those exact
    values and linked the file.
  - **Builder:** implemented it.
  - **Tester:** opened the read-only copy
    (`runs/<run>/A1-…docx.extracted.txt`) and added HTTP tests for 80 vs 81
    characters.
  - **Result:** T1 passed and the project finished. `npm test` in the sample:
    9/9 pass. `run_attachments` recorded v1 and its sha256 for both runs; the
    per-run copy folders were removed afterwards.
- **Real data:** a copy of the real database migrated v1 → v3 in the packaged
  app; the existing 9 messages are byte-identical and a new message got a real
  reply.
- **Automated tests:** 120 Rust tests, 7 vitest, 10 Playwright (browser
  preview, labeled as such).

Attachment limitations:

- **No OCR.** Scanned PDFs are marked Needs OCR; workers can still open the
  original.
- **Simulated picker and drag.** The macOS open panel and a real Finder drag
  were not driven (no Accessibility permission). In test runs only,
  `BENCH_TEST_PICK_FILES` replaces the open panel and `ui_test_drop` emits
  Tauri's own drag-drop event with real file paths. The app code after that
  point is the same.
- **Builder read the excerpt, not the file.** In the live workflow the builder
  worked from the full text embedded in its assignment (the document was
  small) rather than opening the file copy; the tester opened the copy.
- **Changes during a run** (keep the run's version, flag for review) are
  covered by Rust tests, not by a live run.
- **qwen3:8b doesn't search on its own.** It did not call the search/read
  tools by itself. Bench therefore adds the lines of large files that match
  your latest question; questions that share no words with the relevant text
  still depend on the model calling the tools.
- **Not supported:** .doc, .rtf, iWork, xlsx, pptx, heic, archives. DOCX
  footnotes, comments and text boxes are not extracted.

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

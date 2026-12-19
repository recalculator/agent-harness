# Implementation status

Last updated: 2026-12-18

## Summary

Bench builds as a native macOS app (`Bench.app`, ~11.5 MB) and runs the full
loop against the real local model and real Claude Code: chat → PRD → tasks →
start → tester (test-first) → builder → tester (validate) → finished.

## Verification

| Area | How verified | Result |
|---|---|---|
| Packaged app launches from Finder (`open Bench.app`) | Live, on the target Mac | Window opens; DB migrated; Ollama found; `claude` found via login-shell PATH; subscription login detected |
| Single instance | Live (`open -n` a second copy) | Second copy exits; one process remains |
| Full loop with real Qwen + real Claude | Live: `live_end_to_end` (qwen3:8b + Claude Code haiku) on a disposable Tiny Notes copy | Finished in 77 s; T1 passed; sample `npm test` 9/9 afterwards; nothing committed by Bench |
| Lead structured actions | Live (above) + fixtures | update_prd, upsert_tasks, start_building (with quote check) applied; duplicate dispatch rejected |
| Claude session reuse (`--resume`) | Live (same tester session id across 2 runs) + fixtures | Works |
| Permission checks stay on | Live | Unlisted shell command denied and surfaced to the user |
| Task state machine, retries, identical-failure blocking | Rust unit + engine tests (fake model, fake `claude` script, real subprocesses + SQLite) | Pass |
| Global scheduler limits, fairness, overlap, no builder+tester per project | Unit + engine tests across 3 projects | Pass |
| Usage-limit hold + explicit Resume Claude | Fixture (scripted `rate_limit_event`) | Pass; **not observed live** (no real limit hit) |
| Stop run kills owned process tree (incl. detached grandchild), pauses project | Engine test with real processes | Pass (run 5× in full suite, no flakes after deflake) |
| Restart recovery: interrupted, never complete, no silent rerun | Engine test | Pass |
| Stale validation after product change; completion re-check | Engine test | Pass |
| Per-project context isolation; bounded prompt | Unit tests | Pass |
| Malformed actions never executed; JSON in chat is just chat | Engine tests | Pass |
| Duplicate message / Start idempotency; folder validation | Engine tests | Pass |
| UI: 3 rooms, empty slot setup, workspace, PRD edit, settings, safe rendering | Playwright (7 tests) against the **labeled preview backend** in Chrome | Pass |
| Visual state mapping (animate only real work), sprite integrity | Vitest | Pass |

Counts at this update: 79 Rust tests (+1 ignored live test), 7 vitest, 7 Playwright.

## Done

- Tauri 2 + React + TypeScript + Vite app; Rust backend; SQLite (WAL, migrations)
- Pixel-art dashboard with 3 rooms mapped to real state, room cards, activity feed
- Project workspace: chat (streaming, stop), PRD view/edit/versions, tasks (edit/add/retry/cancel),
  activity with expandable timelines + raw output, tests/evidence, project settings, export
- Setup & settings: Ollama status/models/capabilities, model choice, context size, Claude
  diagnostics (path, version, subscription check), resource limits, local-vs-cloud note
- Global scheduler, task state machine, bounded retries, stale tracking, overlap detection
- Pause / resume / stop run / pause all / resume all / stop all; cancel and save on quit
- Claude workers: subscription-only (API key env stripped, API-key sessions aborted), no
  skip-permissions, allow-listed commands, destructive git/rm/sudo denied, no shell interpolation
- Disposable sample project (`npm run sample`)

## Known limitations

- The packaged GUI was smoke-tested (launch, setup screen, single instance), but the full
  agent loop was verified live through the engine (`live_end_to_end`), not by clicking
  through the GUI. UI tests use the labeled preview backend, not Tauri.
- Cancel-on-quit is covered by engine tests; it was not observed by quitting the packaged
  app mid-run.
- A real Claude usage limit was not hit during testing; that path is fixture-verified.
- Small local models sometimes phrase replies loosely (e.g. asking again after starting);
  backend state stays authoritative and the prompt now asks replies to match tool results.
- Workers can't run background servers unless you allow that command per project
  (Project → Allowed commands); Playwright still works through `npx playwright test`.
- The app is unsigned (right-click → Open the first time). No auto-update.
- Qwen 3.5 is not installed on the dev machine; testing used `qwen3:8b`. Any tool-capable
  Ollama model can be selected.
- Token usage is shown only when Claude reports it (rate-limit utilization); Bench does not
  estimate budgets.

# Architecture

```
┌──────────────── Bench.app (Tauri 2) ────────────────┐
│ React UI (src/)                                     │
│  Dashboard (canvas pixel rooms) · Workspace · Setup │
│        │ invoke()              ▲ "bench://event"    │
│ ───────┼───────────────────────┼─────────────────── │
│ Rust backend (src-tauri/src/)  │                    │
│  lib.rs  commands, lifecycle, single instance       │
│  engine.rs  ── owns all state changes ──────────────┤
│   ├ scheduler.rs  pure planning: limits, fairness   │
│   ├ task_state.rs task state machine                │
│   ├ actions.rs    schema-checked lead actions       │
│   ├ context.rs    bounded per-project prompts       │
│   ├ worker.rs     builder/tester prompts + verdicts │
│   ├ ollama.rs     local model client (streaming)    │
│   ├ claude/       CLI runner, stream parser, auth   │
│   ├ procs.rs      owned process-tree tracking       │
│   ├ workspace.rs  folder inspection, fingerprints   │
│   └ db.rs         SQLite (WAL, migrations)          │
└─────────────────────────────────────────────────────┘
         │ HTTP 127.0.0.1:11434          │ spawn `claude -p` (no shell)
      Ollama (one loaded model)     Claude Code CLI ── subscription login
```

## Principles

- **The backend owns state.** The lead model only *proposes* actions through
  native tool calls. `actions.rs` parses each call against a strict schema
  (`deny_unknown_fields`) and applies it in a transaction, or rejects it with a
  reason that is fed back to the model. JSON in plain chat text is never executed.
- **Task state machine** (`task_state.rs`): draft → queued → building →
  awaiting_testing → testing → passed, with needs_fixes, blocked, paused and
  cancelled. Every transition goes through `can_transition`.
  Retries are bounded (`max_task_attempts`), and repeated identical failure
  signatures block the task instead of looping.
- **One scheduler** (`scheduler.rs` planning + `Engine::tick` claiming). It
  enforces global limits, never runs a builder and tester in the same project
  at once, skips projects whose folders overlap a running one, and orders by
  least-recently-dispatched for fairness. Claims are transactional, and a
  partial unique index on `runs` makes double dispatch impossible even under
  races.
- **Shared model, separate minds.** One `Ollama` client and one inference
  semaphore are shared by all three leads. Each turn is built only from that
  project's PRD, tasks, decisions and recent messages (`context.rs`), within a
  token budget derived from `num_ctx`.
- **Workers are real CLI sessions.** Each project keeps a builder and a tester
  session id, used with `--session-id` (new) or `--resume` (continue). The
  prompt goes over stdin; args are passed directly (no shell). Output is the
  stream-json event stream, turned into friendly activity plus capped raw logs.
- **Evidence over claims.** A tester "pass" counts only if a passing test
  command was actually observed in the tool stream, and stream errors override
  claimed passes. Product-code changes after a pass mark that evidence and those
  tasks stale; completion requires every task passed and none stale.
- **Interruptions are explicit.** On start, any run left "running" is marked
  interrupted, its task returns to the queue flagged `interrupted`, and the
  project waits in *Interrupted* until you resume. Nothing is re-run silently.
  On quit, active runs are cancelled and saved as interrupted.
- **Owned processes only.** Workers start in their own process group. The
  tracker follows descendants (by pid/ppid/pgid with a command-name check) and
  terminates only those, SIGTERM then SIGKILL.

## Data

SQLite at `~/Library/Application Support/dev.bench.harness/bench.sqlite3`:
settings (also holds small flags such as the Claude hold), projects (3 slots), messages, prd_versions, tasks, runs, run_events
(raw output capped), evidence, questions, decisions, activity.

## Frontend

`src/api.ts` picks the Tauri backend inside the app, or the clearly labeled
static preview (`src/preview/mockBackend.ts`, only with `?preview`) for UI
development and Playwright tests. `src/pixel/visualState.ts` maps real backend
state to what each sprite shows. The canvas redraws on a timer only while some
agent is actually working.

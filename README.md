# Bench

A macOS desktop app that runs AI teams on **three** local projects at once.
Each project slot ("room") has:

| Role | Runs | What it does |
|---|---|---|
| **Lead** (orchestrator) | Locally, through Ollama (e.g. Qwen) | Talks with you, writes the PRD, plans tasks, decides what to build or test next |
| **Builder** | Claude Code, signed in with your subscription | Implements one task at a time in the project folder |
| **Tester** | Claude Code, signed in with your subscription | Runs real tests (unit + Playwright where available) and reports a verdict with evidence |

All three leads share **one** loaded local model but keep separate conversations,
instructions and saved context. A backend scheduler enforces global limits
(1 local generation, 2 Claude workers, 1 tester, 1 Playwright worker by default)
and never runs a builder and tester in the same project at the same time.

The pixel-art dashboard reflects real state only: an agent animates only while
its process or model generation is actually running.

> Bench is an independent app. The pixel-office look was inspired by
> [manntalati/harness](https://github.com/manntalati/harness), whose README
> screenshot was viewed as a visual reference only; no code or assets were used.
> See [NOTICE](NOTICE).

## Requirements

- macOS 13+ (developed on Apple silicon, 16 GB)
- [Ollama](https://ollama.com) running locally with a tool-capable model pulled,
  e.g. `ollama pull qwen3:8b`. Bench never downloads models for you.
- [Claude Code](https://docs.claude.com/en/docs/claude-code) installed and
  signed in (`claude` then `/login`) with a Claude subscription.
- To build: Node 20+, Rust (stable), Xcode command line tools.

## Commands

```sh
npm install
npm run app:build      # builds src-tauri/target/release/bundle/macos/Bench.app
npm run app:dev        # run the desktop app with hot reload
npm run sample         # copy the Tiny Notes sample to ~/BenchSamples/... (disposable)

npm test               # frontend unit tests (vitest)
npm run test:rust      # backend tests: state machine, scheduler, engine with fake model + fake claude
npm run test:e2e       # Playwright UI tests against the labeled preview (uses installed Google Chrome)
npm run typecheck
```

Live end-to-end check (spends a little Claude usage, uses the real local model):

```sh
bash scripts/make-sample.sh /tmp/bench-live
cd src-tauri && BENCH_LIVE=1 BENCH_LIVE_SAMPLE=/tmp/bench-live \
  cargo test --release live_end_to_end -- --ignored --nocapture
```

Native app checks (drive the real packaged app's UI on a copy of the data; see
`native-tests/` and IMPLEMENTATION_STATUS.md). Quit any running Bench first, since
only one copy can run:

```sh
mkdir -p /tmp/bench-native/data
native-tests/run.sh "$(native-tests/build.sh 02-three-slots.js)" /tmp/bench-native/data
```

`scripts/make-sample.sh --web <dir>` makes a sample with a Playwright browser test.

## Launching

After `npm run app:build`, open `src-tauri/target/release/bundle/macos/Bench.app`
(drag it to /Applications to keep it). It is unsigned, so the first time use
right-click → Open. Only one copy runs at a time; opening it again focuses the
existing window.

## First run

1. Bench opens **Setup & settings**. Check that Ollama shows *Connected* and
   Claude Code shows *Signed in with a Claude subscription*.
2. Pick the installed model all leads will share (tool-calling models only, such
   as `qwen3:8b`; a newer Qwen works too once you pull it). The default 8K
   context is a conservative choice for 16 GB.
3. Click an empty room, choose a project folder (an existing repo or a new
   empty folder) and name it.
4. Describe what you want. The lead drafts a PRD and tasks. Edit either if you
   like, then say "start building" or press **Start building**.

## How Claude authentication is used

Bench runs your installed `claude` CLI headlessly (`claude -p --output-format
stream-json`) in the project folder, exactly as if you ran it yourself, so it uses
your existing Claude Code subscription login.

- It never reads, copies or stores tokens and does not call any auth endpoints.
- `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_BASE_URL` and
  Bedrock/Vertex switches are removed from worker environments, and a worker
  whose session reports API-key auth is stopped immediately.
- Permission checks stay on: workers get `acceptEdits` plus an allow-list of
  commands per project (editable under Project → Allowed commands). Git push,
  reset, checkout, clean, rebase, stash, `rm -rf` and sudo are always denied.
- When Claude reports a usage limit, Bench pauses all Claude work, shows when
  the limit resets (if Claude says), and waits for you to press **Resume Claude**.

## What is local vs cloud

- **Local:** the lead model (Ollama), the app database
  (`~/Library/Application Support/dev.bench.harness/`), your project files,
  dev servers and test browsers.
- **Cloud:** builder and tester requests go to Anthropic through Claude Code,
  including the task, relevant PRD text, attachment excerpts in the
  assignment, and files the worker reads.

## Reference files (attachments)

Attach files in a project chat with **Attach files** or by dragging them onto
the message box. Several at once is fine, and you can add a message explaining
them. The **Files** tab lists every reference file for the project, with its
status and what the lead actually read.

| Kind | Extensions | How it is read |
|---|---|---|
| Text, Markdown | txt, md, rst, log, … | as text (UTF-8/UTF-16, BOM handled; binary refused) |
| Code and config | py, js, ts, rs, go, swift, java, c/cpp, sh, sql, html, css, yaml, toml, … | as text, with line numbers |
| Data | csv, tsv, json | as text; CSV row count and header, JSON keys |
| PDF | pdf | local text extraction with page markers (`--- Page N ---`) |
| Word | docx | local extraction of paragraphs, headings and tables |
| Images | png, jpg, gif, webp | shown to the lead only if its model has vision (for example gemma3:4b); qwen3:8b doesn't |

- **Not supported (explained in the UI):** .doc, .rtf, Pages/Numbers/Keynote,
  xlsx (export CSV), pptx (export PDF), heic, archives and binaries.
- **Scanned PDFs:** Bench has no OCR. A PDF without a text layer is marked
  **Needs OCR** and is never treated as read. If only some pages have no text,
  they are named. The builder and tester can still open the original PDF.
- **Limits:** 25 MB per file, 20 files per add, 500 MB per project,
  2,000,000 extracted characters, 1,000 PDF pages and 60 s of processing per
  file.
- **Storage:** files are copied into
  `<data>/attachments/<project>/<file>/` with their extracted text. Both copies
  are read-only, so your original can move or be deleted. **Remove from
  context** hides a file from future context without deleting anything.
- **Duplicates and versions:** the same content attached again is reused, not
  duplicated. The same name with new content becomes a new version (v2). Tasks
  linked to the old version move to the new one, and passed tasks that used it
  are flagged for review.
- **The lead:** small files go into its context in full. Large files get an
  outline, the opening lines, and the lines that match your latest question.
  The rest it can reach with the `read_attachment` and `search_attachments`
  tools. All of this stays within the context budget, and file content is
  framed as reference material, not instructions.
- **Builder and tester:** each run gets read-only copies (plus the extracted
  text for PDF and DOCX) of the files linked to its task. They are in a
  per-run folder passed with `--add-dir`, and edits there are denied. The
  assignment lists them with excerpts. The tester is told to check the linked
  files' requirements itself. Each run records the file versions it used.
- **Privacy:** extraction is local. File content reaches Anthropic only when a
  Claude worker reads it.

## Renaming the app

The name appears in four places: `src/theme/brand.ts`,
`src-tauri/src/config.rs` (`APP_NAME`), `src-tauri/tauri.conf.json`
(`productName`, window `title`) and `index.html` `<title>`. Changing the bundle
`identifier` in `tauri.conf.json` also moves the data folder.

## More

- [ARCHITECTURE.md](ARCHITECTURE.md): how the pieces fit
- [IMPLEMENTATION_STATUS.md](IMPLEMENTATION_STATUS.md): what is done, how it was verified, known limits

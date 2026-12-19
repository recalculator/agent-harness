//! Live end-to-end check against the REAL local model and the REAL Claude Code
//! CLI (subscription login). Ignored by default; it spends Claude usage.
//!
//!   BENCH_LIVE=1 BENCH_LIVE_SAMPLE=/path/to/disposable/copy \
//!     cargo test --release live_end_to_end -- --ignored --nocapture
//!
//! Optional: BENCH_LIVE_MODEL (default qwen3:8b), BENCH_LIVE_CLAUDE_MODEL (default haiku).

use super::*;

async fn wait_turns(e: &Arc<Engine>, pid: &str, secs: u64) {
    let until = std::time::Instant::now() + Duration::from_secs(secs);
    while std::time::Instant::now() < until {
        if e.turns_pending.lock().unwrap().get(pid).copied().unwrap_or(0) == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    panic!("lead turn did not finish in {secs}s");
}

fn last_reply(e: &Arc<Engine>, pid: &str) -> String {
    e.with_db(|c| db::list_messages(c, pid, 200).map_err(dbe))
        .unwrap()
        .into_iter()
        .rev()
        .find(|m| m.role != "user")
        .map(|m| format!("[{}] {} {:?}", m.role, m.content, m.actions))
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn live_end_to_end() {
    if std::env::var("BENCH_LIVE").as_deref() != Ok("1") {
        eprintln!("set BENCH_LIVE=1 to run");
        return;
    }
    let sample = std::env::var("BENCH_LIVE_SAMPLE").expect("BENCH_LIVE_SAMPLE: a disposable copy made by scripts/make-sample.sh");
    let data = tempfile::tempdir().unwrap();
    let sink: Sink = Arc::new(|v: Value| {
        let k = v["kind"].as_str().unwrap_or("");
        if k == "activity" || k == "run_line" {
            println!("  · {}", v["payload"]["text"].as_str().or(v["payload"]["line"].as_str()).unwrap_or(""));
        }
    });
    let e = Engine::new(db::open(&data.path().join("live.sqlite3")).unwrap(), sink, data.path().into(), crate::claude::resolve_tool_path(), tokio::runtime::Handle::current());
    let mut s = e.settings();
    s.model = Some(std::env::var("BENCH_LIVE_MODEL").unwrap_or("qwen3:8b".into()));
    s.claude_model = Some(std::env::var("BENCH_LIVE_CLAUDE_MODEL").unwrap_or("haiku".into()));
    s.worker_timeout_minutes = 15;
    e.save_settings(s).unwrap();
    e.start_scheduler();

    let (p, _) = e.configure_project(0, "Tiny Notes", &sample).unwrap();
    let t0 = std::time::Instant::now();
    e.send_message(&p.id, "Small change to this notes app: adding an empty or whitespace-only note must be rejected with an error (addNote should throw). Add a unit test for it in tests/. Keep it dependency-free. Please write the PRD and a single task.", "live-1").unwrap();
    wait_turns(&e, &p.id, 600).await;
    println!("LEAD 1 ({:?}): {}", t0.elapsed(), last_reply(&e, &p.id));
    let tasks = e.with_db(|c| db::list_tasks(c, &p.id).map_err(dbe)).unwrap();
    println!("tasks: {:?}", tasks.iter().map(|t| (&t.key, &t.title, t.status)).collect::<Vec<_>>());
    assert!(!tasks.is_empty(), "lead produced no tasks");

    e.send_message(&p.id, "Looks good. Start building.", "live-2").unwrap();
    wait_turns(&e, &p.id, 600).await;
    println!("LEAD 2: {}", last_reply(&e, &p.id));
    let proj = e.with_db(|c| db::get_project(c, &p.id).map_err(dbe)).unwrap().unwrap();
    if proj.state != ProjectState::Running {
        println!("lead did not call start_building; starting via the UI control path");
        e.start_building(&p.id).unwrap();
    }

    let until = std::time::Instant::now() + Duration::from_secs(40 * 60);
    loop {
        let proj = e.with_db(|c| db::get_project(c, &p.id).map_err(dbe)).unwrap().unwrap();
        if matches!(proj.state, ProjectState::Finished | ProjectState::Blocked) || std::time::Instant::now() > until {
            println!("FINAL state={:?} reason={:?} after {:?}", proj.state, proj.blocked_reason, t0.elapsed());
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let tasks = e.with_db(|c| db::list_tasks(c, &p.id).map_err(dbe)).unwrap();
    for t in &tasks {
        println!("task {} {:?} attempts={} feedback={}", t.key, t.status, t.attempts, t.feedback.lines().next().unwrap_or(""));
    }
    let runs = e.with_db(|c| db::list_runs(c, &p.id, 50).map_err(dbe)).unwrap();
    for r in &runs {
        println!("run {:?} {:?} session={:?} files={:?} summary={:?} err={:?}", r.role, r.status, r.session_id, r.changed_files, r.summary, r.error);
    }
    e.shutdown().await;
}

/// Replays a real conversation copy against the real local model, for tracing
/// the lead's tool loop. Never touches the user's own data folder.
///   BENCH_TRACE_DATA=<copy dir with bench.sqlite3> [BENCH_TRACE_OLLAMA=http://127.0.0.1:11535] \
///   [BENCH_TRACE_FOLLOWUPS="msg1|msg2"] cargo test --release live_lead_trace -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn live_lead_trace() {
    let Ok(dir) = std::env::var("BENCH_TRACE_DATA") else {
        eprintln!("set BENCH_TRACE_DATA");
        return;
    };
    let dir = PathBuf::from(dir);
    assert!(!dir.to_string_lossy().contains("Application Support/dev.bench.harness"), "never run on the real data folder");
    let sink: Sink = Arc::new(|_v: Value| {});
    let e = Engine::new(db::open(&dir.join("bench.sqlite3")).unwrap(), sink, dir.clone(), crate::claude::resolve_tool_path(), tokio::runtime::Handle::current());
    if let Ok(u) = std::env::var("BENCH_TRACE_OLLAMA") {
        let mut s = e.settings();
        s.ollama_url = u;
        e.save_settings(s).unwrap();
    }
    let pid = e.with_db(|c| db::list_projects(c).map_err(dbe)).unwrap()[0].id.clone();
    let t0 = std::time::Instant::now();
    if let (Ok(file), Ok(ask)) = (std::env::var("BENCH_TRACE_ATTACH"), std::env::var("BENCH_TRACE_ASK")) {
        // Fresh question with a newly attached file instead of replaying.
        let r = e.add_attachments(&pid, vec![file]).await.unwrap();
        for _ in 0..400 {
            if e.list_attachments(&pid).unwrap().iter().all(|a| a.status != "processing") { break; }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let ids: Vec<String> = r.attachments.iter().map(|a| a.id.clone()).collect();
        e.send_message_with(&pid, &ask, "trace-ask", &ids).unwrap();
    } else {
        e.retry_reply(&pid).unwrap();
    }
    wait_turns(&e, &pid, 900).await;
    println!("REPLY 1 ({:?}): {}", t0.elapsed(), last_reply(&e, &pid));
    for (i, f) in std::env::var("BENCH_TRACE_FOLLOWUPS").unwrap_or_default().split('|').filter(|s| !s.is_empty()).enumerate() {
        e.send_message(&pid, f, &format!("trace-{i}")).unwrap();
        wait_turns(&e, &pid, 900).await;
        println!("REPLY {} to {f:?} ({:?}): {}", i + 2, t0.elapsed(), last_reply(&e, &pid));
    }
}

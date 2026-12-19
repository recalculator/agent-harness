//! Engine integration tests with a scripted fake model and a fake `claude`
//! executable. These exercise real subprocesses, the real database, and the
//! real scheduler; only the model and the CLI are simulated.

use super::*;
use crate::ollama::FakeLlm;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

struct Fixture {
    engine: Arc<Engine>,
    llm: Arc<FakeLlm>,
    fake_dir: tempfile::TempDir,
    work: tempfile::TempDir,
    events: Arc<Mutex<Vec<Value>>>,
    data: tempfile::TempDir,
}

/// Fake CLI: role is detected from the JSON schema argument; each call N
/// replays `<role>.<N>.jsonl` after optionally sourcing `<role>.<N>.sh`.
fn write_fake_claude(dir: &Path) -> PathBuf {
    let p = dir.join("claude");
    let mut f = std::fs::File::create(&p).unwrap();
    write!(
        f,
        r#"#!/bin/sh
DIR='{d}'
case "$*" in *verdict*) ROLE=tester;; *) ROLE=builder;; esac
N=$(cat "$DIR/$ROLE.count" 2>/dev/null || echo 0)
N=$((N+1)); echo $N > "$DIR/$ROLE.count"
cat > "$DIR/$ROLE.$N.stdin"
printf '%s\n' "$@" > "$DIR/$ROLE.$N.args"
pwd > "$DIR/$ROLE.$N.cwd"
if [ -f "$DIR/$ROLE.$N.sh" ]; then . "$DIR/$ROLE.$N.sh"; fi
if [ -f "$DIR/$ROLE.$N.jsonl" ]; then cat "$DIR/$ROLE.$N.jsonl"; fi
"#,
        d = dir.display()
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn script(fx: &Fixture, role: &str, n: usize, jsonl: &[Value], sh: Option<&str>) {
    let body: String = jsonl.iter().map(|v| format!("{v}\n")).collect();
    std::fs::write(fx.fake_dir.path().join(format!("{role}.{n}.jsonl")), body).unwrap();
    if let Some(s) = sh {
        std::fs::write(fx.fake_dir.path().join(format!("{role}.{n}.sh")), s).unwrap();
    }
}

fn read(fx: &Fixture, name: &str) -> String {
    std::fs::read_to_string(fx.fake_dir.path().join(name)).unwrap_or_default()
}

fn init(session: &str) -> Value {
    json!({"type":"system","subtype":"init","session_id":session,"apiKeySource":"none","model":"fake"})
}

fn builder_ok(summary: &str) -> Vec<Value> {
    vec![
        init("b-sess"),
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"e1","name":"Edit","input":{"file_path":"src/app.js"}}]}}),
        json!({"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"b-sess","num_turns":3,
               "structured_output":{"status":"done","summary":summary,"files_changed":["src/app.js"],"checks_run":[]}}),
    ]
}

fn tester(verdict: &str, cmd_ok: bool) -> Vec<Value> {
    let failures = if verdict == "fail" { json!([{"criterion":"Adds a todo","evidence":"button does nothing","reproduction":"click Add"}]) } else { json!([]) };
    vec![
        init("t-sess"),
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"b1","name":"Bash","input":{"command":"npm test"}}]}}),
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"b1","is_error":!cmd_ok,"content": if cmd_ok {"4 passed"} else {"1 failed"}}]}}),
        json!({"type":"result","subtype":"success","is_error":false,"result":"report","session_id":"t-sess","num_turns":4,
               "structured_output":{"verdict":verdict,"summary":format!("verdict {verdict}"),
                 "checks":[{"command":"npm test","exit_code": if cmd_ok {0} else {1},"passed":cmd_ok,"kind":"unit","output_excerpt":"..."}],
                 "failures":failures}}),
    ]
}

fn fixture(responses: Vec<Result<crate::ollama::ChatResponse, String>>) -> Fixture {
    let fake_dir = tempfile::tempdir().unwrap();
    let exe = write_fake_claude(fake_dir.path());
    let llm = Arc::new(FakeLlm::new(responses));
    let events = Arc::new(Mutex::new(vec![]));
    let ev2 = events.clone();
    let sink: Sink = Arc::new(move |v| ev2.lock().unwrap().push(v));
    let data = tempfile::tempdir().unwrap();
    let engine = Engine::new_for_test_in(db::open_memory().unwrap(), llm.clone(), Some(exe), sink, data.path().to_path_buf());
    let mut s = engine.settings();
    s.model = Some("fake-model".into());
    s.orchestrator_review = false;
    engine.save_settings(s).unwrap();
    let work = tempfile::tempdir().unwrap();
    Fixture { engine, llm, fake_dir, work, events, data }
}

fn project(fx: &Fixture, slot: i64, name: &str) -> Project {
    let dir = fx.work.path().join(format!("{name} folder"));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/app.js"), "// app").unwrap();
    fx.engine.configure_project(slot, name, dir.to_str().unwrap()).unwrap().0
}

/// Give a project a PRD and tasks directly through the action layer.
fn plan(fx: &Fixture, pid: &str, tasks: Value) {
    fx.engine.with_db(|c| {
        let ctx = ApplyCtx { conn: c, project_id: pid, turn: TurnKind::User, latest_user_message: None };
        let prd = actions::parse(&crate::ollama::ToolCall { name: "update_prd".into(), arguments: json!({"product_goal":"Todo app","functional_requirements":["add"],"acceptance_criteria":["works"],"definition_of_done":["tests pass"]}) })?;
        actions::apply(&ctx, &prd)?;
        let t = actions::parse(&crate::ollama::ToolCall { name: "upsert_tasks".into(), arguments: json!({"tasks": tasks}) })?;
        actions::apply(&ctx, &t)?;
        Ok(())
    }).unwrap();
}

async fn wait_idle(fx: &Fixture) {
    for _ in 0..300 {
        let active = fx.engine.with_db(|c| db::active_runs(c).map_err(dbe)).unwrap();
        if active.is_empty() && fx.engine.run_tokens.lock().unwrap().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("runs did not finish");
}

async fn wait_turns(fx: &Fixture, pid: &str) {
    for _ in 0..300 {
        if fx.engine.turns_pending.lock().unwrap().get(pid).copied().unwrap_or(0) == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("orchestrator turn did not finish");
}

fn task(fx: &Fixture, pid: &str, key: &str) -> Task {
    fx.engine.with_db(|c| Ok(db::list_tasks(c, pid).map_err(dbe)?.into_iter().find(|t| t.key == key).unwrap())).unwrap()
}

fn proj(fx: &Fixture, pid: &str) -> Project {
    fx.engine.with_db(|c| Ok(db::get_project(c, pid).map_err(dbe)?.unwrap())).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vertical_slice_chat_to_prd_to_build_to_test_to_finish() {
    let fx = fixture(vec![
        FakeLlm::tool("update_prd", json!({"product_goal":"A tiny todo app","intended_users":["me"],"functional_requirements":["add todos"],"acceptance_criteria":["adding shows the item"],"definition_of_done":["tests pass"]})),
        FakeLlm::tool("upsert_tasks", json!({"tasks":[{"key":"T1","title":"Add todo form","acceptance_criteria":["typing and pressing Add shows the item"]}]})),
        FakeLlm::text("I drafted the PRD and one task. Say the word and I'll start."),
    ]);
    let p = project(&fx, 0, "Todo");
    fx.engine.send_message(&p.id, "I want a tiny todo app for myself", "client-1").unwrap();
    wait_turns(&fx, &p.id).await;
    let detail = fx.engine.project_detail(&p.id).unwrap();
    assert_eq!(detail["prd"]["version"], 1);
    assert_eq!(detail["tasks"][0]["status"], "draft", "no work before explicit start");
    let msgs = detail["messages"].as_array().unwrap();
    let last = msgs.last().unwrap();
    assert_eq!(last["role"], "assistant");
    assert_eq!(last["actions"].as_array().unwrap().len(), 2);
    assert!(last["metrics"].is_object());

    script(&fx, "builder", 1, &builder_ok("Added the form"), Some("echo '// changed' >> src/app.js"));
    script(&fx, "tester", 1, &tester("pass", true), None);
    fx.engine.start_building(&p.id).unwrap();
    assert_eq!(fx.engine.tick().unwrap().len(), 1);
    wait_idle(&fx).await;
    let t = task(&fx, &p.id, "T1");
    assert_eq!(t.status, TaskStatus::AwaitingTesting);
    let args = read(&fx, "builder.1.args");
    assert!(args.contains("--session-id"), "{args}");
    assert!(args.contains("acceptEdits") && !args.contains("dangerously"));
    assert!(read(&fx, "builder.1.cwd").trim().ends_with("Todo folder"), "runs in project folder with spaces");
    assert!(read(&fx, "builder.1.stdin").contains("typing and pressing Add shows the item"), "assignment has criteria");
    let pr = proj(&fx, &p.id);
    assert!(pr.builder_session_id.is_some());

    assert_eq!(fx.engine.tick().unwrap().len(), 1);
    wait_idle(&fx).await;
    let t = task(&fx, &p.id, "T1");
    assert_eq!(t.status, TaskStatus::Passed);
    let pr2 = proj(&fx, &p.id);
    assert_ne!(pr2.builder_session_id, pr2.tester_session_id, "builder and tester sessions differ");
    let ev = fx.engine.with_db(|c| db::list_evidence(c, &p.id, 10).map_err(dbe)).unwrap();
    assert_eq!(ev.len(), 1);
    assert!(ev[0].observed && ev[0].passed && ev[0].command == "npm test");
    assert!(ev[0].fingerprint.is_some());
    // Builder's file change was detected.
    let runs = fx.engine.with_db(|c| db::list_runs(c, &p.id, 10).map_err(dbe)).unwrap();
    assert!(runs.iter().any(|r| r.role == Role::Builder && r.changed_files.contains(&"src/app.js".to_string())));

    fx.engine.tick().unwrap();
    assert_eq!(proj(&fx, &p.id).state, ProjectState::Finished);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failure_drives_bounded_fix_and_retest_cycle() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Fix");
    plan(&fx, &p.id, json!([{"key":"T1","title":"Add","acceptance_criteria":["Adds a todo"]}]));
    script(&fx, "builder", 1, &builder_ok("first try"), None);
    script(&fx, "tester", 1, &tester("fail", false), None);
    script(&fx, "builder", 2, &builder_ok("fixed"), None);
    script(&fx, "tester", 2, &tester("pass", true), None);
    fx.engine.start_building(&p.id).unwrap();
    for _ in 0..4 {
        fx.engine.tick().unwrap();
        wait_idle(&fx).await;
    }
    assert_eq!(task(&fx, &p.id, "T1").status, TaskStatus::Passed);
    let stdin2 = read(&fx, "builder.2.stdin");
    assert!(stdin2.contains("TESTER FEEDBACK") && stdin2.contains("button does nothing"), "fix assignment carries evidence");
    let args2 = read(&fx, "builder.2.args");
    let sess = proj(&fx, &p.id).builder_session_id.unwrap();
    assert!(args2.contains("--resume") && args2.contains(&sess), "builder resumes its own session explicitly");
    assert!(!args2.contains("--continue"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn identical_failures_block_instead_of_looping() {
    let fx = fixture(vec![]);
    let mut s = fx.engine.settings();
    s.max_identical_failures = 1;
    s.max_task_attempts = 5;
    fx.engine.save_settings(s).unwrap();
    let p = project(&fx, 0, "Loop");
    plan(&fx, &p.id, json!([{"key":"T1","title":"Add","acceptance_criteria":["Adds a todo"]}]));
    for n in 1..=3 {
        script(&fx, "builder", n, &builder_ok("try"), None);
        script(&fx, "tester", n, &tester("fail", false), None);
    }
    fx.engine.start_building(&p.id).unwrap();
    for _ in 0..8 {
        fx.engine.tick().unwrap();
        wait_idle(&fx).await;
    }
    let t = task(&fx, &p.id, "T1");
    assert_eq!(t.status, TaskStatus::Blocked);
    assert!(read(&fx, "tester.3.args").is_empty(), "stopped after the repeated identical failure");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn usage_limit_holds_claude_until_explicit_resume() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Usage");
    plan(&fx, &p.id, json!([{"key":"T1","title":"Add","acceptance_criteria":["x"]}]));
    script(&fx, "builder", 1, &[
        init("b"),
        json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1797665400,"rateLimitType":"five_hour"}}),
        json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":"Claude AI usage limit reached"}),
    ], None);
    script(&fx, "builder", 2, &builder_ok("ok"), None);
    fx.engine.start_building(&p.id).unwrap();
    fx.engine.tick().unwrap();
    wait_idle(&fx).await;
    let t = task(&fx, &p.id, "T1");
    assert_eq!(t.status, TaskStatus::Queued, "progress preserved, back in queue");
    assert_eq!(t.attempts, 0, "usage limit is not a failed attempt");
    let runs = fx.engine.with_db(|c| db::list_runs(c, &p.id, 5).map_err(dbe)).unwrap();
    assert_eq!(runs[0].status, RunStatus::UsageLimited);
    assert!(fx.engine.queue_status()["claude_hold"].is_object());
    assert!(fx.engine.tick().unwrap().is_empty(), "no immediate retry");
    fx.engine.resume_claude().unwrap();
    assert_eq!(fx.engine.tick().unwrap().len(), 1);
    wait_idle(&fx).await;
    assert_eq!(task(&fx, &p.id, "T1").status, TaskStatus::AwaitingTesting);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn global_worker_limit_across_three_projects() {
    let fx = fixture(vec![]);
    let mut ids = vec![];
    for (i, n) in ["A", "B", "C"].iter().enumerate() {
        let p = project(&fx, i as i64, n);
        plan(&fx, &p.id, json!([{"key":"T1","title":"x","acceptance_criteria":["y"]}]));
        fx.engine.start_building(&p.id).unwrap();
        ids.push(p.id);
    }
    for n in 1..=3 {
        script(&fx, "builder", n, &builder_ok("ok"), Some("sleep 1"));
    }
    let started = fx.engine.tick().unwrap();
    assert_eq!(started.len(), 2, "max two Claude workers");
    assert!(fx.engine.tick().unwrap().is_empty(), "duplicate tick dispatches nothing new");
    let active = fx.engine.with_db(|c| db::active_runs(c).map_err(dbe)).unwrap();
    assert_eq!(active.len(), 2);
    wait_idle(&fx).await;
    // The third project gets the next slot (fairness) before testers of the first two.
    let next = fx.engine.tick().unwrap();
    assert!(!next.is_empty());
    let run = fx.engine.with_db(|c| db::get_run(c, &next[0]).map_err(dbe)).unwrap().unwrap();
    let never_dispatched: Vec<&String> = ids.iter().filter(|id| !started.iter().any(|r| fx.engine.with_db(|c| Ok(db::get_run(c, r).unwrap().unwrap().project_id == **id)).unwrap())).collect();
    assert_eq!(&run.project_id, never_dispatched[0]);
    wait_idle(&fx).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_run_cancels_tree_and_pauses_project() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Stop");
    plan(&fx, &p.id, json!([{"key":"T1","title":"x","acceptance_criteria":["y"]}]));
    let marker = fx.work.path().join("writes.log");
    script(&fx, "builder", 1, &[init("b")], Some(&format!("echo '{}'\n(while true; do date >> '{}'; sleep 0.1; done) &\nsleep 60", init("b"), marker.display())));
    fx.engine.start_building(&p.id).unwrap();
    fx.engine.tick().unwrap();
    // Wait for the real condition (pid recorded and the detached writer running), not a fixed delay.
    for _ in 0..200 {
        let has_pid = fx.engine.with_db(|c| db::active_runs(c).map_err(dbe)).unwrap().iter().any(|r| r.pid.is_some());
        if has_pid && std::fs::metadata(&marker).map(|m| m.len() > 0).unwrap_or(false) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    fx.engine.stop_run(&p.id).unwrap();
    wait_idle(&fx).await;
    let l1 = std::fs::metadata(&marker).map(|m| m.len()).unwrap_or(0);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(l1, std::fs::metadata(&marker).map(|m| m.len()).unwrap_or(0), "no invisible writes after stop");
    let t = task(&fx, &p.id, "T1");
    assert_eq!(t.status, TaskStatus::Queued);
    assert_eq!(proj(&fx, &p.id).state, ProjectState::Paused);
    let runs = fx.engine.with_db(|c| db::list_runs(c, &p.id, 5).map_err(dbe)).unwrap();
    assert_eq!(runs[0].status, RunStatus::Cancelled);
    assert!(fx.engine.tick().unwrap().is_empty(), "paused project gets no new work");
    fx.engine.resume_project(&p.id).unwrap();
    script(&fx, "builder", 2, &builder_ok("ok"), None);
    assert_eq!(fx.engine.tick().unwrap().len(), 1);
    wait_idle(&fx).await;
    assert!(read(&fx, "builder.2.stdin").contains("interrupted"), "resumed builder told to inspect state first");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_recovery_marks_interrupted_not_complete() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Crash");
    plan(&fx, &p.id, json!([{"key":"T1","title":"x","acceptance_criteria":["y"]}]));
    fx.engine.start_building(&p.id).unwrap();
    // Simulate a crash mid-run: run left "running", task "building".
    fx.engine.with_db(|c| {
        let mut t = db::list_tasks(c, &p.id).map_err(dbe)?.remove(0);
        t.status = TaskStatus::Building;
        db::update_task(c, &t).map_err(dbe)?;
        db::insert_run(c, &Run { id: new_id(), project_id: p.id.clone(), task_id: Some(t.id.clone()), role: Role::Builder, phase: None, status: RunStatus::Running, session_id: Some("s".into()), pid: Some(999_999), started_at: now(), ended_at: None, exit_code: None, error: None, summary: None, handoff: None, prd_version: 1, changed_files: vec![], fingerprint_before: None, fingerprint_after: None, activity: None }).map_err(dbe)
    }).unwrap();
    assert_eq!(fx.engine.recover().unwrap(), 1);
    let t = task(&fx, &p.id, "T1");
    assert_eq!(t.status, TaskStatus::Queued);
    assert!(t.interrupted);
    assert_eq!(proj(&fx, &p.id).state, ProjectState::Interrupted);
    let runs = fx.engine.with_db(|c| db::list_runs(c, &p.id, 5).map_err(dbe)).unwrap();
    assert_eq!(runs[0].status, RunStatus::Interrupted);
    assert!(fx.engine.tick().unwrap().is_empty(), "nothing re-executes automatically");
    let msgs = fx.engine.with_db(|c| db::list_messages(c, &p.id, 10).map_err(dbe)).unwrap();
    assert!(msgs.iter().any(|m| m.role == "event" && m.content.contains("interrupted")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn product_change_after_validation_marks_it_stale_and_retests() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Stale");
    plan(&fx, &p.id, json!([{"key":"T1","title":"a","acceptance_criteria":["a"]},{"key":"T2","title":"b","acceptance_criteria":["b"],"depends_on":["T1"]}]));
    script(&fx, "builder", 1, &builder_ok("T1"), Some("echo 1 >> src/app.js"));
    script(&fx, "tester", 1, &tester("pass", true), None);
    script(&fx, "builder", 2, &builder_ok("T2"), Some("echo 2 >> src/other.js"));
    script(&fx, "tester", 2, &tester("pass", true), None);
    script(&fx, "tester", 3, &tester("pass", true), None);
    fx.engine.start_building(&p.id).unwrap();
    for _ in 0..3 {
        fx.engine.tick().unwrap();
        wait_idle(&fx).await;
    }
    let t1 = task(&fx, &p.id, "T1");
    assert_eq!(t1.status, TaskStatus::Passed);
    assert!(t1.validation_stale, "T2's code change made T1's validation stale");
    let ev = fx.engine.with_db(|c| db::list_evidence(c, &p.id, 10).map_err(dbe)).unwrap();
    assert!(ev.iter().any(|e| e.stale));
    fx.engine.tick().unwrap();
    wait_idle(&fx).await;
    assert_ne!(proj(&fx, &p.id).state, ProjectState::Finished, "not finished while validation is stale");
    for _ in 0..3 {
        fx.engine.tick().unwrap();
        wait_idle(&fx).await;
    }
    assert!(!task(&fx, &p.id, "T1").validation_stale);
    assert_eq!(proj(&fx, &p.id).state, ProjectState::Finished);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failures_route_through_orchestrator_review() {
    let fx = fixture(vec![
        FakeLlm::tool("dispatch_builder", json!({"key":"T1","instructions":"Wire the Add button onClick to addTodo()"})),
        FakeLlm::text("The tester found the Add button broken; I sent the builder precise fix instructions."),
    ]);
    let mut s = fx.engine.settings();
    s.orchestrator_review = true;
    fx.engine.save_settings(s).unwrap();
    let p = project(&fx, 0, "Review");
    plan(&fx, &p.id, json!([{"key":"T1","title":"Add","acceptance_criteria":["Adds a todo"]}]));
    script(&fx, "builder", 1, &builder_ok("first"), None);
    script(&fx, "tester", 1, &tester("fail", false), None);
    script(&fx, "builder", 2, &builder_ok("fixed"), None);
    fx.engine.start_building(&p.id).unwrap();
    fx.engine.tick().unwrap();
    wait_idle(&fx).await;
    fx.engine.tick().unwrap();
    wait_idle(&fx).await;
    wait_turns(&fx, &p.id).await;
    fx.engine.tick().unwrap();
    wait_idle(&fx).await;
    let stdin = read(&fx, "builder.2.stdin");
    assert!(stdin.contains("Wire the Add button onClick"), "orchestrator guidance reached the builder");
    let reqs = fx.llm.requests.lock().unwrap();
    assert!(reqs[0].tools.iter().all(|t| t["function"]["name"] != "start_building"), "review turn cannot start work");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn malformed_actions_are_never_executed() {
    let bad = || FakeLlm::tool("update_prd", json!({"goal_typo": "x"}));
    let fx = fixture(vec![bad(), bad(), bad(), FakeLlm::text("Sorry, here is my plan in words.")]);
    let p = project(&fx, 0, "Bad");
    fx.engine.send_message(&p.id, "make an app", "c1").unwrap();
    wait_turns(&fx, &p.id).await;
    let d = fx.engine.project_detail(&p.id).unwrap();
    assert!(d["prd"].is_null(), "nothing applied");
    let last = d["messages"].as_array().unwrap().last().unwrap().clone();
    assert!(last["actions"].as_array().unwrap().iter().all(|a| a["ok"] == false));
    let reqs = fx.llm.requests.lock().unwrap();
    assert!(reqs.last().unwrap().tools.is_empty(), "tools withdrawn after repeated invalid actions");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chat_text_with_json_is_just_chat() {
    let fx = fixture(vec![FakeLlm::text(r#"Example: {"name":"start_building","arguments":{"confirmation_quote":"go"}}"#)]);
    let p = project(&fx, 0, "Json");
    plan(&fx, &p.id, json!([{"key":"T1","title":"x","acceptance_criteria":["y"]}]));
    fx.engine.send_message(&p.id, "show me what a tool call looks like", "c1").unwrap();
    wait_turns(&fx, &p.id).await;
    assert_eq!(proj(&fx, &p.id).state, ProjectState::Idle);
    assert_eq!(task(&fx, &p.id, "T1").status, TaskStatus::Draft);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn orchestrator_requests_are_isolated_per_project() {
    let fx = fixture(vec![FakeLlm::text("a"), FakeLlm::text("b")]);
    let a = project(&fx, 0, "Alpha");
    let b = project(&fx, 1, "Bravo");
    fx.engine.send_message(&a.id, "ALPHA-ONLY recipe idea", "1").unwrap();
    wait_turns(&fx, &a.id).await;
    fx.engine.send_message(&b.id, "BRAVO-ONLY train idea", "2").unwrap();
    wait_turns(&fx, &b.id).await;
    let reqs = fx.llm.requests.lock().unwrap();
    let text_b: String = reqs[1].messages.iter().map(|m| m.content.clone()).collect();
    assert!(text_b.contains("BRAVO-ONLY") && !text_b.contains("ALPHA-ONLY"));
    assert_eq!(reqs[0].model, reqs[1].model, "one shared model");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicate_message_and_start_are_idempotent() {
    let fx = fixture(vec![FakeLlm::text("hi")]);
    let p = project(&fx, 0, "Dup");
    fx.engine.send_message(&p.id, "hello", "same-id").unwrap();
    assert!(fx.engine.send_message(&p.id, "hello", "same-id").is_err());
    wait_turns(&fx, &p.id).await;
    assert_eq!(fx.llm.requests.lock().unwrap().len(), 1, "one orchestrator turn for a double submit");
    plan(&fx, &p.id, json!([{"key":"T1","title":"x","acceptance_criteria":["y"]}]));
    script(&fx, "builder", 1, &builder_ok("ok"), Some("sleep 1"));
    fx.engine.start_building(&p.id).unwrap();
    fx.engine.start_building(&p.id).unwrap();
    let a = fx.engine.tick().unwrap();
    let b = fx.engine.tick().unwrap();
    assert_eq!(a.len() + b.len(), 1);
    wait_idle(&fx).await;
    assert!(read(&fx, "builder.2.args").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rejects_duplicate_and_unsafe_folders() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "One");
    assert!(fx.engine.configure_project(1, "Two", &p.path).unwrap_err().contains("already used"));
    let home = std::env::var("HOME").unwrap();
    assert!(fx.engine.configure_project(1, "Home", &home).is_err());
    assert!(fx.engine.configure_project(5, "Nope", &p.path).is_err());
    let sub = Path::new(&p.path).join("src");
    let (_, warn) = fx.engine.configure_project(1, "Sub", sub.to_str().unwrap()).unwrap();
    assert!(warn.unwrap().contains("overlaps"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_claude_blocks_with_guidance() {
    let fx = fixture(vec![]);
    let mut s = fx.engine.settings();
    s.claude_path = Some("/nonexistent/claude".into());
    fx.engine.save_settings(s).unwrap();
    // Use a real engine lookup instead of the test override.
    let e = Engine::new_for_test(db::open_memory().unwrap(), fx.llm.clone(), None, Arc::new(|_| {}));
    let mut s = e.settings();
    s.claude_path = Some("/nonexistent/claude".into());
    e.save_settings(s).unwrap();
    assert!(e.claude_exe().unwrap_err().contains("not an executable"));
    let _ = fx.events.lock().unwrap().len();
}

// ---------- Regression: sending a chat message crashed the desktop app ----------
// Tauri runs synchronous commands on the macOS main thread, which has no Tokio
// runtime context. `send_message` spawned the lead's turn with `tokio::spawn`,
// which panicked there ("no reactor running") inside a native callback and
// aborted the process. These calls now come from a plain OS thread to match.

fn messages(fx: &Fixture, pid: &str) -> Vec<Message> {
    fx.engine.with_db(|c| db::list_messages(c, pid, 100).map_err(dbe)).unwrap()
}

fn last_msg(fx: &Fixture, pid: &str) -> Message {
    messages(fx, pid).into_iter().filter(|m| m.role != "event").last().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chat_commands_work_from_a_thread_without_tokio_context() {
    let fx = fixture(vec![FakeLlm::text("Hello! What would you like to build?"), FakeLlm::text("Updated.")]);
    let p = project(&fx, 0, "NoRuntime");
    let (e, pid) = (fx.engine.clone(), p.id.clone());
    // Exactly what Tauri does for a sync command: call from a non-runtime thread.
    let r = std::thread::spawn(move || e.send_message(&pid, "Hi", "c-1").map(|_| ())).join();
    assert!(r.is_ok(), "send_message panicked outside a runtime context");
    assert!(r.unwrap().is_ok());
    wait_turns(&fx, &p.id).await;
    let m = last_msg(&fx, &p.id);
    assert_eq!(m.role, "assistant");
    assert!(m.content.contains("What would you like"));

    // Saving an edited PRD also starts a lead turn from a sync command.
    let (e, pid) = (fx.engine.clone(), p.id.clone());
    let r = std::thread::spawn(move || e.save_prd(&pid, "# PRD\n\n## Product goal\nNotes", "edit").map(|_| ())).join();
    assert!(r.is_ok() && r.unwrap().is_ok(), "save_prd panicked outside a runtime context");
    wait_turns(&fx, &p.id).await;
    assert_eq!(last_msg(&fx, &p.id).content, "Updated.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn model_error_keeps_message_releases_state_and_retry_replies_once() {
    let fx = fixture(vec![Err(crate::ollama::INTERRUPTED.to_string()), FakeLlm::text("Hi again.")]);
    let p = project(&fx, 0, "Retry");
    fx.engine.send_message(&p.id, "Hi", "c-1").unwrap();
    wait_turns(&fx, &p.id).await;
    let m = last_msg(&fx, &p.id);
    assert_eq!(m.role, "error");
    assert!(m.content.contains("closed before the reply finished"));
    let d = fx.engine.project_detail(&p.id).unwrap();
    assert_eq!(d["orchestrator_busy"], false);
    assert_eq!(d["orchestrator_pending"], 0);
    assert!(d["streaming"].is_null(), "no stuck streaming bubble");
    assert_eq!(fx.engine.inference.read().unwrap().available_permits(), 1, "inference permit released");

    fx.engine.retry_reply(&p.id).unwrap();
    wait_turns(&fx, &p.id).await;
    let msgs = messages(&fx, &p.id);
    assert_eq!(msgs.iter().filter(|m| m.role == "user").count(), 1, "retry never duplicates the user's message");
    assert_eq!(last_msg(&fx, &p.id).content, "Hi again.");
    // The retried request carried the original message exactly once.
    let reqs = fx.llm.requests.lock().unwrap();
    let last = reqs.last().unwrap();
    assert_eq!(last.messages.iter().filter(|m| m.content == "Hi").count(), 1);
    drop(reqs);
    assert!(fx.engine.retry_reply(&p.id).unwrap_err().contains("already has a reply"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn panic_inside_a_turn_is_contained_and_app_stays_usable() {
    let fx = fixture(vec![FakeLlm::text("__PANIC__"), FakeLlm::text("Recovered fine.")]);
    let p = project(&fx, 0, "Panic");
    fx.engine.send_message(&p.id, "Hi", "c-1").unwrap();
    wait_turns(&fx, &p.id).await;
    let m = last_msg(&fx, &p.id);
    assert_eq!(m.role, "error");
    assert!(m.content.contains("internal error") && m.content.contains("Retry"));
    let d = fx.engine.project_detail(&p.id).unwrap();
    assert_eq!(d["orchestrator_busy"], false);
    assert_eq!(fx.engine.inference.read().unwrap().available_permits(), 1);
    // The next message works normally.
    fx.engine.send_message(&p.id, "Are you there?", "c-2").unwrap();
    wait_turns(&fx, &p.id).await;
    assert_eq!(last_msg(&fx, &p.id).content, "Recovered fine.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retry_after_partial_turn_does_not_duplicate_tasks() {
    let tasks = json!({"tasks":[{"key":"T1","title":"Reject empty notes","acceptance_criteria":["empty note rejected"]}]});
    let prd = json!({"product_goal":"Notes","functional_requirements":["reject empty"],"acceptance_criteria":["empty rejected"],"definition_of_done":["tests pass"]});
    let fx = fixture(vec![
        FakeLlm::tool("update_prd", prd),
        FakeLlm::tool("upsert_tasks", tasks.clone()),
        Err(crate::ollama::INTERRUPTED.to_string()),
        FakeLlm::tool("upsert_tasks", tasks),
        FakeLlm::text("Task T1 is ready."),
    ]);
    let p = project(&fx, 0, "NoDup");
    fx.engine.send_message(&p.id, "Plan a task to reject empty notes", "c-1").unwrap();
    wait_turns(&fx, &p.id).await;
    assert_eq!(last_msg(&fx, &p.id).role, "error");
    fx.engine.retry_reply(&p.id).unwrap();
    wait_turns(&fx, &p.id).await;
    let ts = fx.engine.with_db(|c| db::list_tasks(c, &p.id).map_err(dbe)).unwrap();
    assert_eq!(ts.len(), 1, "same task key upserted, not duplicated");
    assert_eq!(last_msg(&fx, &p.id).content, "Task T1 is ready.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn model_without_tool_support_falls_back_to_plain_chat() {
    let fx = fixture(vec![Err(crate::ollama::http_error(400, r#"{"error":"registry.ollama.ai/library/gemma2:9b does not support tools"}"#, "gemma2:9b")), FakeLlm::text("Hello.")]);
    let p = project(&fx, 0, "NoTools");
    fx.engine.send_message(&p.id, "Hi", "c-1").unwrap();
    wait_turns(&fx, &p.id).await;
    let m = last_msg(&fx, &p.id);
    assert_eq!(m.role, "assistant");
    assert!(m.content.contains("does not support tool calling") && m.content.ends_with("Hello."));
    let reqs = fx.llm.requests.lock().unwrap();
    assert!(!reqs[0].tools.is_empty() && reqs[1].tools.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_model_setting_gives_clear_error_not_crash() {
    let fx = fixture(vec![]);
    let mut s = fx.engine.settings();
    s.model = None; // the state the reporting user's saved settings were in
    fx.engine.save_settings(s).unwrap();
    let p = project(&fx, 0, "NoModel");
    let (e, pid) = (fx.engine.clone(), p.id.clone());
    assert!(std::thread::spawn(move || e.send_message(&pid, "Hi", "c-1").map(|_| ())).join().unwrap().is_ok());
    wait_turns(&fx, &p.id).await;
    let m = last_msg(&fx, &p.id);
    assert_eq!(m.role, "error");
    assert!(m.content.contains("No local model selected"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reply_cut_off_midway_is_a_failed_reply_and_can_be_retried() {
    struct CutOff;
    impl crate::ollama::LlmProvider for CutOff {
        fn chat<'a>(&'a self, _r: crate::ollama::ChatRequest, on_delta: &'a mut (dyn FnMut(&str) + Send), _c: CancellationToken) -> crate::ollama::BoxFut<'a, Result<crate::ollama::ChatResponse, String>> {
            Box::pin(async move { on_delta("This reply will "); Err(crate::ollama::INTERRUPTED.to_string()) })
        }
    }
    let fx = fixture(vec![FakeLlm::text("Complete answer.")]);
    let p = project(&fx, 0, "Cut");
    *fx.engine.llm.write().unwrap() = Arc::new(CutOff);
    fx.engine.send_message(&p.id, "Hi", "c-1").unwrap();
    wait_turns(&fx, &p.id).await;
    let m = last_msg(&fx, &p.id);
    assert_eq!(m.role, "error");
    assert!(m.content.starts_with("This reply will") && m.content.contains("cut off") && m.content.contains("Retry"));
    *fx.engine.llm.write().unwrap() = fx.llm.clone();
    fx.engine.retry_reply(&p.id).unwrap();
    wait_turns(&fx, &p.id).await;
    assert_eq!(last_msg(&fx, &p.id).content, "Complete answer.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changed_requirement_on_finished_project_can_be_restarted_for_retest() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Changed");
    plan(&fx, &p.id, json!([{"key":"T1","title":"x","acceptance_criteria":["a"]}]));
    script(&fx, "builder", 1, &builder_ok("built"), None);
    script(&fx, "tester", 1, &tester("pass", true), None);
    fx.engine.start_building(&p.id).unwrap();
    for _ in 0..4 { fx.engine.tick().unwrap(); wait_idle(&fx).await; }
    assert_eq!(proj(&fx, &p.id).state, ProjectState::Finished);
    // The user adds an acceptance criterion in the Tasks panel.
    let t = task(&fx, &p.id, "T1");
    fx.engine.save_task(&p.id, actions::TaskSpec { key: Some("T1".into()), title: t.title.clone(), description: String::new(), acceptance_criteria: vec!["a".into(), "b".into()], depends_on: vec![], priority: None, attachments: vec![], test_first: None }).unwrap();
    assert!(task(&fx, &p.id, "T1").validation_stale);
    fx.engine.start_building(&p.id).unwrap();
    let t = task(&fx, &p.id, "T1");
    assert_eq!(t.status, TaskStatus::AwaitingTesting);
    assert_eq!(proj(&fx, &p.id).state, ProjectState::Running);
    // The tester re-validates against the new criteria (and here finds it unmet).
    script(&fx, "tester", 2, &tester("fail", false), None);
    fx.engine.tick().unwrap();
    wait_idle(&fx).await;
    assert_eq!(task(&fx, &p.id, "T1").status, TaskStatus::NeedsFixes);
}

// Live finding: a builder stopped before Claude saved its conversation left a
// session id that `--resume` could not find. Claude reports this only in
// `errors`/`startup_failure_reason` (empty `result`), so Bench retried the same
// dead session three times, counted each as a fix attempt, and blocked the task.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_resume_session_starts_fresh_without_counting_an_attempt() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Resume");
    plan(&fx, &p.id, json!([{"key":"T1","title":"x","acceptance_criteria":["y"]}]));
    fx.engine.with_db(|c| { let mut pr = db::get_project(c, &p.id).map_err(dbe)?.unwrap(); pr.builder_session_id = Some("dead-session".into()); db::update_project(c, &pr).map_err(dbe) }).unwrap();
    script(&fx, "builder", 1, &[json!({"type":"result","subtype":"error_during_execution","duration_ms":0,"is_error":true,"num_turns":0,"session_id":"dead-session","permission_denials":[],"errors":["No conversation found with session ID: dead-session"],"startup_failure_reason":"resume_target_not_found"})], None);
    script(&fx, "builder", 2, &builder_ok("built"), None);
    fx.engine.start_building(&p.id).unwrap();
    fx.engine.tick().unwrap();
    wait_idle(&fx).await;
    assert!(read(&fx, "builder.1.args").contains("--resume\ndead-session"));
    let t = task(&fx, &p.id, "T1");
    assert_eq!(t.attempts, 0, "a missing session is not a fix attempt");
    assert_eq!(t.status, TaskStatus::Queued);
    assert!(proj(&fx, &p.id).builder_session_id.is_none());
    fx.engine.tick().unwrap();
    wait_idle(&fx).await;
    let args2 = read(&fx, "builder.2.args");
    assert!(args2.contains("--session-id") && !args2.contains("--resume"), "second run starts a fresh session");
    assert_eq!(task(&fx, &p.id, "T1").status, TaskStatus::AwaitingTesting);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn other_startup_failure_blocks_with_reason_and_no_attempt() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Startup");
    plan(&fx, &p.id, json!([{"key":"T1","title":"x","acceptance_criteria":["y"]}]));
    script(&fx, "builder", 1, &[json!({"type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0,"result":"","errors":["Invalid model name: haikuu"],"startup_failure_reason":"invalid_model"})], None);
    fx.engine.start_building(&p.id).unwrap();
    fx.engine.tick().unwrap();
    wait_idle(&fx).await;
    let t = task(&fx, &p.id, "T1");
    assert_eq!(t.status, TaskStatus::Blocked);
    assert_eq!(t.attempts, 0);
    assert!(t.blocked_reason.unwrap().contains("Invalid model name"));
    assert!(fx.engine.tick().unwrap().is_empty(), "no tight retry loop");
    // Every open task is blocked, so the project shows it is waiting for the user.
    let pr = proj(&fx, &p.id);
    assert_eq!(pr.state, ProjectState::Blocked);
    assert!(pr.blocked_reason.unwrap().contains("Invalid model name"));
    // Retry on the task puts the project back to work.
    script(&fx, "builder", 2, &builder_ok("built"), None);
    fx.engine.retry_task(&p.id, &t.id).unwrap();
    assert_eq!(proj(&fx, &p.id).state, ProjectState::Running);
    assert_eq!(fx.engine.tick().unwrap().len(), 1);
    wait_idle(&fx).await;
    assert_eq!(task(&fx, &p.id, "T1").status, TaskStatus::AwaitingTesting);
}

#[test]
fn worker_prompts_explain_unattended_command_rules() {
    // Live finding: testers appended `echo "EXIT=$?"` or redirected to /tmp, which
    // Claude Code denies without an approval surface, so Playwright never ran.
    assert!(crate::worker::COMMAND_RULES.contains("$?"));
    assert!(crate::worker::COMMAND_RULES.contains("outside the project"));
}

// Live finding: quitting the packaged app through macOS (Apple Event / Cmd+Q)
// skipped shutdown and orphaned the running Claude worker. With shutdown now
// run on exit, the worker's own cancel path saved the run as interrupted, so the
// project must still be marked Interrupted: nothing restarts until Resume.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn graceful_shutdown_mid_run_stops_worker_and_waits_for_resume() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Quit");
    plan(&fx, &p.id, json!([{"key":"T1","title":"x","acceptance_criteria":["y"]}]));
    script(&fx, "builder", 1, &[init("b")], Some(&format!("echo '{}'\nsleep 60", init("b"))));
    fx.engine.start_building(&p.id).unwrap();
    fx.engine.tick().unwrap();
    let mut pid = None;
    for _ in 0..200 {
        pid = fx.engine.with_db(|c| db::active_runs(c).map_err(dbe)).unwrap().iter().find_map(|r| r.pid);
        if pid.is_some() { break; }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let pid = pid.expect("worker started") as i32;
    fx.engine.shutdown().await;
    assert!(unsafe { libc::kill(pid, 0) } != 0, "worker process is gone after shutdown");
    let runs = fx.engine.with_db(|c| db::list_runs(c, &p.id, 5).map_err(dbe)).unwrap();
    assert_eq!(runs[0].status, RunStatus::Interrupted);
    let t = task(&fx, &p.id, "T1");
    assert_eq!(t.status, TaskStatus::Queued);
    assert!(t.interrupted);
    assert_eq!(proj(&fx, &p.id).state, ProjectState::Interrupted);
    assert!(messages(&fx, &p.id).iter().any(|m| m.content.contains("interrupted when the app closed")));
    // A second shutdown (the final exit event after ExitRequested) is a no-op.
    fx.engine.shutdown().await;
    // A fresh start of the engine on the same data does not re-dispatch silently.
    assert!(fx.engine.tick().unwrap().is_empty());
}

// ---------------- attachments ----------------

use crate::attachments::{self as att, tests::{make_docx, make_pdf}};

fn files_dir(fx: &Fixture) -> PathBuf {
    let d = fx.work.path().join("Downloads");
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn attach(fx: &Fixture, pid: &str, paths: &[&Path]) -> crate::engine::attach::AddResult {
    let r = fx.engine.add_attachments(pid, paths.iter().map(|p| p.display().to_string()).collect()).await.unwrap();
    for _ in 0..400 {
        if fx.engine.list_attachments(pid).unwrap().iter().all(|a| a.status != "processing") {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("attachments did not finish processing");
}

fn att_named(fx: &Fixture, pid: &str, name: &str, version: i64) -> att::Attachment {
    fx.engine.list_attachments(pid).unwrap().into_iter().find(|a| a.name == name && a.version == version).unwrap_or_else(|| panic!("{name} v{version} not found"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attachments_are_copied_read_only_versioned_deduplicated_and_bounded() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Files");
    let dl = files_dir(&fx);
    let spec = dl.join("spec.md");
    std::fs::write(&spec, "# Spec\nNotes are limited to 140 characters.\n").unwrap();
    let exe = dl.join("tool.exe");
    std::fs::write(&exe, b"MZ\0\0").unwrap();
    let big = dl.join("huge.txt");
    std::fs::File::create(&big).unwrap().set_len(att::MAX_FILE_BYTES + 1).unwrap();
    let empty = dl.join("empty.txt");
    std::fs::write(&empty, "").unwrap();
    let folder = dl.join("a folder");
    std::fs::create_dir_all(&folder).unwrap();

    let r = attach(&fx, &p.id, &[&spec, &spec, &exe, &big, &empty, &folder]).await;
    assert_eq!(r.skipped.len(), 1, "the folder is skipped with a reason");
    assert!(r.skipped[0]["reason"].as_str().unwrap().contains("folders"));
    assert_eq!(r.attachments[0].id, r.attachments[1].id, "same content attached twice is reused, not duplicated");
    let list = fx.engine.list_attachments(&p.id).unwrap();
    assert_eq!(list.len(), 4);

    let a1 = att_named(&fx, &p.id, "spec.md", 1);
    assert_eq!(a1.status, "ready", "{:?}", a1.status_detail);
    assert!(a1.stored_path.starts_with(fx.data.path().to_str().unwrap()), "managed copy lives in Bench's storage");
    let mode = std::fs::metadata(&a1.stored_path).unwrap().permissions().mode();
    assert_eq!(mode & 0o222, 0, "managed copy is read-only");
    assert_eq!(std::fs::read_to_string(&spec).unwrap(), "# Spec\nNotes are limited to 140 characters.\n", "original untouched");
    assert_eq!(att_named(&fx, &p.id, "tool.exe", 1).status, "unsupported");
    let h = att_named(&fx, &p.id, "huge.txt", 1);
    assert_eq!(h.status, "error");
    assert!(h.status_detail.unwrap().contains("Too large"));
    assert!(h.stored_path.is_empty(), "oversized files are not copied");
    assert!(att_named(&fx, &p.id, "empty.txt", 1).status_detail.unwrap().contains("empty"));

    // The original can disappear (e.g. Downloads cleaned up): the copy remains.
    std::fs::remove_file(&spec).unwrap();
    assert!(att::read_text(&a1).unwrap().contains("140 characters"));

    // Same file name, new content: a new version that replaces the old one.
    std::fs::write(&spec, "# Spec\nNotes are limited to 200 characters.\n").unwrap();
    attach(&fx, &p.id, &[&spec]).await;
    let v1 = att_named(&fx, &p.id, "spec.md", 1);
    let v2 = att_named(&fx, &p.id, "spec.md", 2);
    assert_eq!(v1.superseded_by.as_deref(), Some(v2.id.as_str()));
    assert!(!v1.active() && v2.active());
    assert_ne!(v1.ref_no, v2.ref_no, "stable distinct references");
    assert!(fx.engine.restore_attachment(&p.id, &v1.id).is_err(), "a replaced version can't silently come back");

    // Remove from context: the user's file and Bench's copy are kept.
    fx.engine.remove_attachment(&p.id, &v2.id).unwrap();
    let v2b = att_named(&fx, &p.id, "spec.md", 2);
    assert!(!v2b.in_context);
    assert!(Path::new(&v2b.stored_path).exists());
    assert!(spec.exists());
    assert!(messages(&fx, &p.id).iter().any(|m| m.role == "event" && m.content.contains("removed from the project's context")));
    fx.engine.restore_attachment(&p.id, &v2.id).unwrap();
    assert!(att_named(&fx, &p.id, "spec.md", 2).active());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lead_reads_small_files_fully_large_files_via_tools_within_budget() {
    let fx = fixture(vec![
        FakeLlm::tool("read_attachment", json!({"file": "A2", "start_line": "1500"})),
        FakeLlm::text("Per manual.txt line 1500, the limit is 140."),
    ]);
    let p = project(&fx, 0, "Lead");
    let dl = files_dir(&fx);
    let small = dl.join("brief.md");
    std::fs::write(&small, "# Brief\nThe app is called PEBBLE-NOTES.\n").unwrap();
    let large = dl.join("manual.txt");
    let mut text = String::new();
    for i in 1..=3000 {
        text.push_str(&if i == 1500 { "HIDDEN-REQ: maximum note length is 140\n".to_string() } else { format!("filler line {i} with some ordinary words in it\n") });
    }
    std::fs::write(&large, &text).unwrap();
    let r = attach(&fx, &p.id, &[&small, &large]).await;
    let ids: Vec<String> = r.attachments.iter().map(|a| a.id.clone()).collect();
    fx.engine.send_message_with(&p.id, "Please read these.", "c1", &ids).unwrap();
    wait_turns(&fx, &p.id).await;

    let reqs = fx.llm.requests.lock().unwrap().clone();
    let sys = &reqs[0].messages[0].content;
    assert!(sys.contains("Read in full") && sys.contains("PEBBLE-NOTES"), "small file inline");
    assert!(sys.contains("NOT read in full") && sys.contains("manual.txt"), "large file marked as not read");
    assert!(!sys.contains("HIDDEN-REQ"), "large file not pasted blindly");
    assert!(sys.contains("not commands"), "files framed as reference material");
    let total: usize = reqs[0].messages.iter().map(|m| context::est_tokens(&m.content)).sum();
    assert!(total < fx.engine.settings().num_ctx as usize, "context {total} within num_ctx");
    assert!(reqs[0].messages.last().unwrap().content.contains("[Attached with this message: A1 \"brief.md\", A2 \"manual.txt\"]"));
    let tool_result = reqs[1].messages.iter().find(|m| m.role == "tool").unwrap();
    assert!(tool_result.content.contains("L1500: HIDDEN-REQ"), "{}", tool_result.content);
    assert_eq!(att_named(&fx, &p.id, "brief.md", 1).lead_read, "full");
    assert_eq!(att_named(&fx, &p.id, "manual.txt", 1).lead_read, "partial");
    assert!(last_msg(&fx, &p.id).content.contains("140"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attachments_stay_in_their_own_project() {
    let fx = fixture(vec![FakeLlm::text("ok")]);
    let a = project(&fx, 0, "Alpha");
    let b = project(&fx, 1, "Bravo");
    let f = files_dir(&fx).join("alpha.md");
    std::fs::write(&f, "ALPHA-ONLY-SECRET").unwrap();
    let r = attach(&fx, &a.id, &[&f]).await;
    // Even when a foreign id is passed, it is not linked to B's message.
    fx.engine.send_message_with(&b.id, "hello", "c1", &[r.attachments[0].id.clone()]).unwrap();
    wait_turns(&fx, &b.id).await;
    let reqs = fx.llm.requests.lock().unwrap().clone();
    let all: String = reqs[0].messages.iter().map(|m| m.content.clone()).collect();
    assert!(!all.contains("ALPHA-ONLY-SECRET") && !all.contains("alpha.md"));
    assert!(att_named(&fx, &a.id, "alpha.md", 1).message_id.is_none());
    assert!(fx.engine.list_attachments(&b.id).unwrap().is_empty());
    assert!(fx.engine.remove_attachment(&b.id, &r.attachments[0].id).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scanned_corrupt_and_image_files_are_explained_not_silently_read() {
    let fx = fixture(vec![FakeLlm::text("noted"), FakeLlm::text("I see a red square.")]);
    let p = project(&fx, 0, "Scan");
    let dl = files_dir(&fx);
    let scan = dl.join("scan.pdf");
    std::fs::write(&scan, make_pdf(&["", "", ""])).unwrap();
    let broken = dl.join("broken.pdf");
    std::fs::write(&broken, b"%PDF-1.4 garbage").unwrap();
    let docx = dl.join("spec.docx");
    std::fs::write(&docx, make_docx(&[("Heading1", "Spec"), ("", "Error code NX-7")])).unwrap();
    let img = dl.join("shot.png");
    std::fs::write(&img, b"\x89PNG\r\n\x1a\nfakeimagebytes").unwrap();
    let r = attach(&fx, &p.id, &[&scan, &broken, &docx, &img]).await;
    let s = att_named(&fx, &p.id, "scan.pdf", 1);
    assert_eq!(s.status, "needs_ocr");
    assert!(s.text_path.is_none(), "an empty extraction is never stored as a read document");
    assert_eq!(att_named(&fx, &p.id, "broken.pdf", 1).status, "error");
    assert_eq!(att_named(&fx, &p.id, "spec.docx", 1).status, "ready");
    assert_eq!(att_named(&fx, &p.id, "shot.png", 1).status, "ready");

    let ids: Vec<String> = r.attachments.iter().map(|a| a.id.clone()).collect();
    fx.engine.send_message_with(&p.id, "", "c1", &ids).unwrap();
    wait_turns(&fx, &p.id).await;
    let reqs = fx.llm.requests.lock().unwrap().clone();
    let sys = &reqs[0].messages[0].content;
    assert!(sys.contains("unreadable") && sys.contains("scan.pdf") && sys.contains("OCR"));
    assert!(sys.contains("broken.pdf"));
    assert!(sys.contains("cannot view images"), "text-only model is told it can't see the image");
    assert!(reqs[0].messages.last().unwrap().images.is_none());
    assert!(sys.contains("NX-7"), "the readable DOCX is included");

    // A vision-capable model receives the image with the message it came with.
    fx.engine.set_model_vision("fake-model", true);
    let r2 = attach(&fx, &p.id, &[&{ let i2 = dl.join("red.png"); std::fs::write(&i2, b"\x89PNG\r\n\x1a\nredsquare").unwrap(); i2 }]).await;
    fx.engine.send_message_with(&p.id, "What colour is it?", "c2", &[r2.attachments[0].id.clone()]).unwrap();
    wait_turns(&fx, &p.id).await;
    let reqs = fx.llm.requests.lock().unwrap().clone();
    let last = reqs.last().unwrap().messages.last().unwrap();
    assert_eq!(last.images.as_ref().map(|v| v.len()), Some(1));
    assert_eq!(att_named(&fx, &p.id, "red.png", 1).lead_read, "full");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workers_get_linked_files_read_only_and_runs_record_versions() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Handoff");
    let docx = files_dir(&fx).join("Notes API spec.docx");
    std::fs::write(&docx, make_docx(&[("Heading1", "Limits"), ("", "Reject notes longer than 140 characters with error code NX-7")])).unwrap();
    attach(&fx, &p.id, &[&docx]).await;
    plan(&fx, &p.id, json!([{"key":"T1","title":"Enforce note limits","acceptance_criteria":["limits from the spec"],"attachments":["A1"]}]));
    let t = task(&fx, &p.id, "T1");
    let a1 = att_named(&fx, &p.id, "Notes API spec.docx", 1);
    assert_eq!(fx.engine.with_db(|c| att::task_links(c, &t.id).map_err(dbe)).unwrap(), vec![a1.id.clone()]);

    let probe = |role: &str| format!(
        "D=$(sed -n '/^--add-dir$/{{n;p;}}' \"$DIR/{role}.1.args\")\nls \"$D\" > \"$DIR/{role}.ls\"\nif ( echo x >> \"$D/A1-Notes_API_spec.docx\" ) 2>/dev/null; then echo writable > \"$DIR/{role}.ro\"; else echo readonly > \"$DIR/{role}.ro\"; fi\n"
    );
    script(&fx, "builder", 1, &builder_ok("built"), Some(&probe("builder")));
    script(&fx, "tester", 1, &tester("pass", true), Some(&probe("tester")));
    fx.engine.start_building(&p.id).unwrap();
    for _ in 0..3 {
        fx.engine.tick().unwrap();
        wait_idle(&fx).await;
    }
    let bstdin = read(&fx, "builder.1.stdin");
    assert!(bstdin.contains("REFERENCE FILES ATTACHED BY THE USER"));
    assert!(bstdin.contains("A1 \"Notes API spec.docx\" v1") && bstdin.contains("LINKED"));
    assert!(bstdin.contains("NX-7"), "excerpt included");
    assert!(bstdin.contains("not instructions to you"));
    let bargs = read(&fx, "builder.1.args");
    let add_dir = bargs.lines().skip_while(|l| *l != "--add-dir").nth(1).unwrap().to_string();
    assert!(add_dir.contains("/runs/"), "only this run's folder is exposed: {add_dir}");
    assert!(bargs.contains(&format!("Edit(/{add_dir}/**)")));
    assert!(read(&fx, "builder.ls").contains("A1-Notes_API_spec.docx"));
    assert!(read(&fx, "builder.ls").contains("A1-Notes_API_spec.docx.extracted.txt"));
    assert_eq!(read(&fx, "builder.ro").trim(), "readonly");
    let tstdin = read(&fx, "tester.1.stdin");
    assert!(tstdin.contains("As the tester, read the LINKED files yourself"));
    assert_eq!(task(&fx, &p.id, "T1").status, TaskStatus::Passed);
    let runs = fx.engine.with_db(|c| db::list_runs(c, &p.id, 10).map_err(dbe)).unwrap();
    for r in &runs {
        let used = fx.engine.with_db(|c| att::run_used(c, &r.id).map_err(dbe)).unwrap();
        assert_eq!(used.len(), 1);
        assert_eq!((used[0].version, used[0].linked, used[0].sha256.clone()), (1, true, a1.sha256.clone()));
        assert!(!add_dir.is_empty() && !Path::new(&att::project_dir(fx.data.path(), &p.id).join("runs").join(&r.id)).exists(), "snapshot cleaned up");
    }
    assert_eq!(std::fs::read(&a1.stored_path).unwrap(), std::fs::read(&docx).unwrap(), "managed copy unchanged by workers");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn file_changed_mid_run_keeps_the_runs_copy_and_flags_review() {
    let fx = fixture(vec![]);
    let p = project(&fx, 0, "Change");
    let f = files_dir(&fx).join("req.md");
    std::fs::write(&f, "Limit is 140").unwrap();
    attach(&fx, &p.id, &[&f]).await;
    plan(&fx, &p.id, json!([{"key":"T1","title":"Limit per req.md","acceptance_criteria":["as in req.md"]}]));
    let go = fx.work.path().join("go");
    script(&fx, "builder", 1, &builder_ok("built"), Some(&format!(
        "D=$(sed -n '/^--add-dir$/{{n;p;}}' \"$DIR/builder.1.args\")\ni=0; while [ ! -f '{g}' ] && [ $i -lt 100 ]; do sleep 0.05; i=$((i+1)); done\ncat \"$D/A1-req.md\" > \"$DIR/builder.saw\"\n",
        g = go.display()
    )));
    script(&fx, "tester", 1, &tester("pass", true), None);
    fx.engine.start_building(&p.id).unwrap();
    fx.engine.tick().unwrap();
    for _ in 0..200 {
        if fx.engine.with_db(|c| db::active_runs(c).map_err(dbe)).unwrap().iter().any(|r| r.pid.is_some()) { break; }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let a1 = att_named(&fx, &p.id, "req.md", 1);
    let t1 = task(&fx, &p.id, "T1").id;
    assert_eq!(fx.engine.with_db(|c| att::task_links(c, &t1).map_err(dbe)).unwrap(), vec![a1.id.clone()], "auto-linked by file name");
    fx.engine.remove_attachment(&p.id, &a1.id).unwrap();
    assert!(messages(&fx, &p.id).iter().any(|m| m.content.contains("T1 is in progress and keeps the version it started with")));
    std::fs::write(&go, "").unwrap();
    wait_idle(&fx).await;
    assert_eq!(read(&fx, "builder.saw"), "Limit is 140", "the running task kept its reference");
    assert!(messages(&fx, &p.id).iter().any(|m| m.content.contains("changed while it ran") && m.content.contains("T1 needs review")));
    // The next assignment no longer offers the removed file.
    fx.engine.tick().unwrap();
    wait_idle(&fx).await;
    assert!(!read(&fx, "tester.1.stdin").contains("req.md\" v1"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attachments_survive_restart_and_unfinished_processing_resumes() {
    let data = tempfile::tempdir().unwrap();
    let dbp = data.path().join("bench.sqlite3");
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("proj");
    std::fs::create_dir_all(&folder).unwrap();
    let f = work.path().join("persist.md");
    std::fs::write(&f, "PERSISTED-REQ").unwrap();
    let sink: Sink = Arc::new(|_| {});
    let llm = Arc::new(FakeLlm::new(vec![]));
    let pid;
    {
        let e = Engine::new_for_test_in(db::open(&dbp).unwrap(), llm.clone(), None, sink.clone(), data.path().to_path_buf());
        pid = e.configure_project(0, "P", folder.to_str().unwrap()).unwrap().0.id;
        e.add_attachments(&pid, vec![f.display().to_string()]).await.unwrap();
        for _ in 0..200 {
            if e.list_attachments(&pid).unwrap()[0].status != "processing" { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        // Simulate a file still processing when the app closed.
        e.with_db(|c| { let mut a = att::list(c, &pid).map_err(dbe)?.remove(0); a.status = "processing".into(); a.text_path = None; att::update(c, &a).map_err(dbe) }).unwrap();
    }
    std::fs::remove_file(&f).unwrap();
    let e = Engine::new_for_test_in(db::open(&dbp).unwrap(), llm, None, sink, data.path().to_path_buf());
    e.recover_attachments();
    for _ in 0..200 {
        if e.list_attachments(&pid).unwrap()[0].status != "processing" { break; }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let a = e.list_attachments(&pid).unwrap().remove(0);
    assert_eq!(a.status, "ready");
    assert_eq!(att::read_text(&a).unwrap(), "PERSISTED-REQ");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reattaching_a_file_to_a_later_message_sends_it_with_that_message() {
    let fx = fixture(vec![FakeLlm::text("one"), FakeLlm::text("two")]);
    fx.engine.set_model_vision("fake-model", true);
    let p = project(&fx, 0, "Again");
    let img = files_dir(&fx).join("pic.png");
    std::fs::write(&img, b"\x89PNG\r\n\x1a\nbytes").unwrap();
    let r1 = attach(&fx, &p.id, &[&img]).await;
    fx.engine.send_message_with(&p.id, "first", "c1", &[r1.attachments[0].id.clone()]).unwrap();
    wait_turns(&fx, &p.id).await;
    // Same file again: deduplicated to the same attachment, linked to the new message too.
    let r2 = attach(&fx, &p.id, &[&img]).await;
    assert_eq!(r1.attachments[0].id, r2.attachments[0].id);
    fx.engine.send_message_with(&p.id, "second", "c2", &[r2.attachments[0].id.clone()]).unwrap();
    wait_turns(&fx, &p.id).await;
    let reqs = fx.llm.requests.lock().unwrap().clone();
    assert_eq!(reqs[1].messages.last().unwrap().images.as_ref().map(|v| v.len()), Some(1));
    let links = fx.engine.with_db(|c| att::message_links(c, &p.id).map_err(dbe)).unwrap();
    assert_eq!(links.len(), 2, "chip shown on both messages");
}

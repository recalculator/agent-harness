//! The engine owns all long-running work: orchestrator turns, the global
//! scheduler loop, Claude worker runs, controls, and recovery. The UI only
//! sends commands and renders snapshots/events; closing a view never affects
//! running work.

use crate::actions::{self, ApplyCtx, TurnKind};
use crate::claude::runner::{self, EndReason, Invocation};
use crate::claude::stream::{describe_tool, truncate, StreamItem};
use crate::context;
use crate::db;
use crate::model::*;
use crate::ollama::{ChatMsg, ChatRequest, LlmProvider, Metrics, Ollama};
use crate::scheduler::{self, GlobalSnapshot, ProjectSnapshot, SchedLimits, Waiting};
use crate::task_state::{self, Limits};
use crate::worker::{self, Assignment, SessionMode};
use crate::workspace;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

pub type Sink = Arc<dyn Fn(Value) + Send + Sync>;

use progress::{MAX_CONTINUATIONS, MAX_TOOL_ROUNDS, STALL_REPEATS};
const MAX_ACTION_ERRORS: usize = 2;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClaudeHold {
    pub message: String,
    pub resets_at: Option<i64>,
    pub since: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct RateInfo {
    pub status: String,
    pub limit_type: Option<String>,
    pub utilization: Option<f64>,
    pub resets_at: Option<i64>,
    pub observed_at: String,
}

pub struct Engine {
    db: Mutex<Connection>,
    sink: Sink,
    llm: RwLock<Arc<dyn LlmProvider>>,
    settings: RwLock<Settings>,
    inference: RwLock<Arc<Semaphore>>,
    inference_waiting: AtomicUsize,
    inference_active: Mutex<Option<String>>,
    wake: Notify,
    run_tokens: Mutex<HashMap<String, CancellationToken>>,
    turn_tokens: Mutex<HashMap<String, CancellationToken>>,
    turn_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    turns_pending: Mutex<HashMap<String, usize>>,
    review_hold: Mutex<HashSet<String>>,
    paused_all: AtomicBool,
    shutting_down: AtomicBool,
    claude_hold: Mutex<Option<ClaudeHold>>,
    rate: Mutex<Option<RateInfo>>,
    waiting: Mutex<Vec<(String, Waiting)>>,
    pub tool_path: String,
    pub data_dir: PathBuf,
    /// Tests point this at a fake CLI.
    claude_override: Option<PathBuf>,
    /// Tests use a provider that is not rebuilt from settings.
    fixed_llm: bool,
    ws_cache: Mutex<HashMap<String, (std::time::Instant, String)>>,
    /// Tokio runtime all background work is spawned on. Tauri runs synchronous
    /// commands on the macOS main thread, which has no runtime context, so a
    /// bare `tokio::spawn` there panics and aborts the whole app.
    rt: tokio::runtime::Handle,
    /// The reply currently streaming per project (message id, text so far), so a
    /// workspace opened mid-reply shows what was already written.
    streams: Mutex<HashMap<String, (String, String)>>,
    /// model name -> whether Ollama reports the "vision" capability.
    vision_cache: Mutex<HashMap<String, bool>>,
}

/// Mutex access that survives poisoning: one panicking task must not make
/// every later call panic too.
trait LockExt<T> {
    fn lk(&self) -> std::sync::MutexGuard<'_, T>;
}
impl<T> LockExt<T> for Mutex<T> {
    fn lk(&self) -> std::sync::MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|e| e.into_inner())
    }
}
trait RwExt<T> {
    fn rd(&self) -> std::sync::RwLockReadGuard<'_, T>;
    fn wr(&self) -> std::sync::RwLockWriteGuard<'_, T>;
}
impl<T> RwExt<T> for RwLock<T> {
    fn rd(&self) -> std::sync::RwLockReadGuard<'_, T> {
        self.read().unwrap_or_else(|e| e.into_inner())
    }
    fn wr(&self) -> std::sync::RwLockWriteGuard<'_, T> {
        self.write().unwrap_or_else(|e| e.into_inner())
    }
}

fn dbe(e: rusqlite::Error) -> String {
    e.to_string()
}

fn strip_think(s: &str) -> String {
    let mut out = s.to_string();
    while let (Some(a), Some(b)) = (out.find("<think>"), out.find("</think>")) {
        if b < a {
            break;
        }
        out.replace_range(a..b + "</think>".len(), "");
    }
    if let Some(a) = out.find("<think>") {
        out.truncate(a);
    }
    out.trim().to_string()
}

impl Engine {
    pub fn new(conn: Connection, sink: Sink, data_dir: PathBuf, tool_path: String, rt: tokio::runtime::Handle) -> Arc<Self> {
        let settings = db::load_settings(&conn).unwrap_or_default();
        let hold = db::get_kv(&conn, "claude_hold").ok().flatten().and_then(|s| serde_json::from_str::<Value>(&s).ok()).map(|v| ClaudeHold {
            message: v["message"].as_str().unwrap_or("").into(),
            resets_at: v["resets_at"].as_i64(),
            since: v["since"].as_str().unwrap_or("").into(),
        });
        let paused_all = db::get_kv(&conn, "paused_all").ok().flatten().as_deref() == Some("1");
        let llm: Arc<dyn LlmProvider> = Arc::new(Ollama::new(&settings.ollama_url));
        Arc::new(Engine {
            inference: RwLock::new(Arc::new(Semaphore::new(settings.max_inference))),
            llm: RwLock::new(llm),
            settings: RwLock::new(settings),
            db: Mutex::new(conn),
            sink,
            inference_waiting: AtomicUsize::new(0),
            inference_active: Mutex::new(None),
            wake: Notify::new(),
            run_tokens: Mutex::new(HashMap::new()),
            turn_tokens: Mutex::new(HashMap::new()),
            turn_locks: Mutex::new(HashMap::new()),
            turns_pending: Mutex::new(HashMap::new()),
            review_hold: Mutex::new(HashSet::new()),
            paused_all: AtomicBool::new(paused_all),
            shutting_down: AtomicBool::new(false),
            claude_hold: Mutex::new(hold),
            rate: Mutex::new(None),
            waiting: Mutex::new(vec![]),
            tool_path,
            data_dir,
            claude_override: None,
            fixed_llm: false,
            ws_cache: Mutex::new(HashMap::new()),
            rt,
            streams: Mutex::new(HashMap::new()),
            vision_cache: Mutex::new(HashMap::new()),
        })
    }

    #[cfg(test)]
    pub fn new_for_test(conn: Connection, llm: Arc<dyn LlmProvider>, claude: Option<PathBuf>, sink: Sink) -> Arc<Self> {
        Self::new_for_test_in(conn, llm, claude, sink, std::env::temp_dir())
    }

    pub fn new_for_test_in(conn: Connection, llm: Arc<dyn LlmProvider>, claude: Option<PathBuf>, sink: Sink, data_dir: PathBuf) -> Arc<Self> {
        let e = Engine::new(conn, sink, data_dir, "/usr/bin:/bin".into(), tokio::runtime::Handle::current());
        let mut e = Arc::try_unwrap(e).ok().expect("fresh engine");
        *e.llm.wr() = llm;
        e.claude_override = claude;
        e.fixed_llm = true;
        Arc::new(e)
    }

    pub fn with_db<T>(&self, f: impl FnOnce(&Connection) -> Result<T, String>) -> Result<T, String> {
        let c = self.db.lk();
        f(&c)
    }

    fn emit(&self, kind: &str, project_id: Option<&str>, payload: Value) {
        (self.sink)(json!({ "kind": kind, "project_id": project_id, "payload": payload }));
    }

    fn activity(&self, project_id: Option<&str>, level: &str, text: &str) {
        if let Ok(a) = self.with_db(|c| db::insert_activity(c, project_id, level, text).map_err(dbe)) {
            self.emit("activity", project_id, serde_json::to_value(a).unwrap_or_default());
        }
    }

    fn changed(&self, project_id: &str) {
        self.emit("project_changed", Some(project_id), Value::Null);
    }

    pub fn settings(&self) -> Settings {
        self.settings.rd().clone()
    }

    pub fn save_settings(&self, s: Settings) -> Result<Settings, String> {
        let s = s.sanitized();
        self.with_db(|c| db::save_settings(c, &s).map_err(dbe))?;
        let old = self.settings();
        if old.max_inference != s.max_inference {
            *self.inference.wr() = Arc::new(Semaphore::new(s.max_inference));
        }
        if old.ollama_url != s.ollama_url && !self.fixed_llm {
            *self.llm.wr() = Arc::new(Ollama::new(&s.ollama_url));
        }
        *self.settings.wr() = s.clone();
        self.emit("settings", None, Value::Null);
        self.wake.notify_one();
        Ok(s)
    }

    pub fn claude_exe(&self) -> Result<PathBuf, String> {
        if let Some(p) = &self.claude_override {
            return Ok(p.clone());
        }
        let s = self.settings();
        crate::claude::find_claude(s.claude_path.as_deref(), &self.tool_path)
    }

    fn workspace_summary(&self, path: &str) -> String {
        if let Some((t, s)) = self.ws_cache.lk().get(path) {
            if t.elapsed() < Duration::from_secs(60) {
                return s.clone();
            }
        }
        let s = workspace::inspect(path).summary();
        self.ws_cache.lk().insert(path.to_string(), (std::time::Instant::now(), s.clone()));
        s
    }

    // ---------------- projects ----------------

    pub fn configure_project(&self, slot: i64, name: &str, path: &str) -> Result<(Project, Option<String>), String> {
        if !(0..crate::config::SLOT_COUNT).contains(&slot) {
            return Err("there are exactly three project slots".into());
        }
        let name = name.trim();
        if name.is_empty() || name.len() > 60 {
            return Err("give the project a name (up to 60 characters)".into());
        }
        let p = std::path::Path::new(path);
        if !p.is_dir() {
            return Err(format!("{path} is not an accessible folder"));
        }
        let canon = workspace::canonical(path);
        let home = std::env::var("HOME").unwrap_or_default();
        if canon == "/" || canon == home {
            return Err("choose a specific project folder, not your home folder or the disk root".into());
        }
        let p = self.with_db(|c| {
            let existing = db::list_projects(c).map_err(dbe)?;
            if existing.iter().any(|e| e.slot == slot) {
                return Err("that slot is already configured".into());
            }
            if let Some(d) = existing.iter().find(|e| workspace::canonical(&e.path) == canon) {
                return Err(format!("that folder is already used by \"{}\"", d.name));
            }
            let p = Project {
                id: new_id(), slot, name: name.into(), path: canon.clone(), state: ProjectState::Idle,
                blocked_reason: None, instructions: String::new(), progress_summary: String::new(),
                builder_session_id: None, tester_session_id: None, allowed_commands: default_allowed_commands(),
                iteration_count: 0, last_dispatch_at: None, current_activity: None, created_at: now(),
            };
            db::insert_project(c, &p).map_err(dbe)?;
            let warning = existing.iter().find(|e| scheduler::paths_overlap(&workspace::canonical(&e.path), &canon)).map(|e| {
                format!("This folder overlaps with \"{}\". Their workers will never run at the same time.", e.name)
            });
            Ok((p, warning))
        })?;
        self.activity(Some(&p.0.id), "info", &format!("Project \"{}\" set up in slot {}", p.0.name, slot + 1));
        self.emit("dashboard_changed", None, Value::Null);
        Ok(p)
    }

    pub fn update_project_settings(&self, id: &str, name: Option<String>, instructions: Option<String>, allowed_commands: Option<Vec<String>>) -> Result<Project, String> {
        let p = self.with_db(|c| {
            let mut p = db::get_project(c, id).map_err(dbe)?.ok_or("project not found")?;
            if let Some(n) = name { if !n.trim().is_empty() { p.name = n.trim().chars().take(60).collect(); } }
            if let Some(i) = instructions { p.instructions = truncate(&i, 4000); }
            if let Some(a) = allowed_commands {
                p.allowed_commands = a.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && !s.contains(['(', ')', '\n'])).take(80).collect();
            }
            db::update_project(c, &p).map_err(dbe)?;
            Ok(p)
        })?;
        self.changed(id);
        Ok(p)
    }

    /// Frees the slot. Never touches the project folder.
    pub fn remove_project(&self, id: &str) -> Result<(), String> {
        if self.with_db(|c| Ok(db::active_runs(c).map_err(dbe)?.iter().any(|r| r.project_id == id)))? {
            return Err("stop the current run before removing this project".into());
        }
        if let Some(t) = self.turn_tokens.lk().get(id) {
            t.cancel();
        }
        self.with_db(|c| db::delete_project(c, id).map_err(dbe))?;
        // Bench's own copies only; the user's original files are never touched.
        let _ = std::fs::remove_dir_all(crate::attachments::project_dir(&self.data_dir, id));
        self.emit("dashboard_changed", None, Value::Null);
        Ok(())
    }

    // ---------------- chat / orchestrator ----------------

    pub fn send_message(self: &Arc<Self>, project_id: &str, text: &str, client_id: &str) -> Result<Message, String> {
        self.send_message_with(project_id, text, client_id, &[])
    }

    /// Send a chat message, optionally with attachments already added to this project.
    pub fn send_message_with(self: &Arc<Self>, project_id: &str, text: &str, client_id: &str, attachment_ids: &[String]) -> Result<Message, String> {
        let mut text = text.trim().to_string();
        if text.is_empty() && attachment_ids.is_empty() {
            return Err("message is empty".into());
        }
        if text.is_empty() {
            text = "(Attached files, no message.)".into();
        }
        let text = text.as_str();
        let m = Message { id: new_id(), project_id: project_id.into(), role: "user".into(), content: truncate(text, 20_000), actions: None, metrics: None, created_at: now() };
        let inserted = self.with_db(|c| {
            db::get_project(c, project_id).map_err(dbe)?.ok_or("project not found")?;
            let ok = db::insert_message(c, &m, Some(client_id)).map_err(dbe)?;
            if ok {
                db::answer_all_questions(c, project_id).map_err(dbe)?;
                self.link_message_attachments(c, project_id, &m.id, attachment_ids)?;
            }
            Ok(ok)
        })?;
        if !inserted {
            return Err("duplicate message ignored".into());
        }
        self.emit("chat_message", Some(project_id), serde_json::to_value(&m).unwrap());
        self.spawn_turn(project_id.to_string(), TurnKind::User, text.to_string(), true, Some(text.to_string()), None);
        Ok(m)
    }

    fn spawn_turn(self: &Arc<Self>, project_id: String, kind: TurnKind, trigger: String, trigger_in_history: bool, latest_user: Option<String>, hold_task: Option<String>) {
        *self.turns_pending.lk().entry(project_id.clone()).or_default() += 1;
        self.changed(&project_id);
        let me = self.clone();
        self.rt.spawn(async move {
            // Run the turn as its own task so even a panic inside it is caught
            // here: the app keeps running and state is cleaned up.
            let inner = {
                let me = me.clone();
                let pid = project_id.clone();
                me.rt.clone().spawn(async move { me.run_turn(&pid, kind, &trigger, trigger_in_history, latest_user.as_deref()).await })
            };
            let outcome = match inner.await {
                Ok(r) => r,
                Err(j) if j.is_panic() => Err("an internal error interrupted the reply (details were written to bench.log)".to_string()),
                Err(_) => Err("the reply task was cancelled".to_string()),
            };
            if let Err(e) = outcome {
                me.turn_failed(&project_id, &e);
            }
            if let Some(t) = hold_task {
                me.review_hold.lk().remove(&t);
                me.wake.notify_one();
            }
            if let Some(n) = me.turns_pending.lk().get_mut(&project_id) {
                *n = n.saturating_sub(1);
            }
            me.changed(&project_id);
        });
    }

    /// A turn ended without producing its reply message. Release every piece
    /// of per-turn state and tell the user in the chat, keeping their message.
    fn turn_failed(&self, project_id: &str, err: &str) {
        {
            let mut active = self.inference_active.lk();
            if active.as_deref() == Some(project_id) {
                *active = None;
            }
        }
        self.turn_tokens.lk().remove(project_id);
        let stream_id = self.streams.lk().remove(project_id).map(|(id, _)| id);
        self.activity(Some(project_id), "error", &format!("Lead: {err}"));
        let m = Message {
            id: new_id(),
            project_id: project_id.into(),
            role: "error".into(),
            content: format!("The lead couldn't reply: {err}\n\nYour message is saved. Press **Retry** to try again."),
            actions: None,
            metrics: None,
            created_at: now(),
        };
        let _ = self.with_db(|c| db::insert_message(c, &m, None).map_err(dbe));
        self.emit("chat_stream", Some(project_id), json!({ "id": stream_id, "phase": "end" }));
        self.emit("chat_message", Some(project_id), serde_json::to_value(&m).unwrap_or(Value::Null));
        self.emit("queue", None, Value::Null);
    }

    /// Re-run the lead for the latest user message that has no reply yet (after
    /// an error, a stop, or a crash). Never re-inserts the user's message.
    pub fn retry_reply(self: &Arc<Self>, project_id: &str) -> Result<(), String> {
        if self.turns_pending.lk().get(project_id).copied().unwrap_or(0) > 0 {
            return Err("the lead is already working on a reply".into());
        }
        let msgs = self.with_db(|c| {
            db::get_project(c, project_id).map_err(dbe)?.ok_or("project not found")?;
            db::list_messages(c, project_id, 50).map_err(dbe)
        })?;
        let latest_user = msgs.iter().rev().find(|m| m.role == "user").ok_or("there is no message to retry")?;
        let answered = msgs.iter().rev().take_while(|m| m.id != latest_user.id).any(|m| m.role == "assistant");
        if answered {
            return Err("the latest message already has a reply".into());
        }
        let text = latest_user.content.clone();
        self.spawn_turn(project_id.to_string(), TurnKind::User, text.clone(), true, Some(text), None);
        Ok(())
    }

    fn turn_lock(&self, project_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.turn_locks.lk().entry(project_id.to_string()).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))).clone()
    }

    pub async fn run_turn(self: Arc<Self>, project_id: &str, kind: TurnKind, trigger: &str, trigger_in_history: bool, latest_user: Option<&str>) -> Result<(), String> {
        let lock = self.turn_lock(project_id);
        let _guard = lock.lock().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Ok(());
        }
        let settings = self.settings();
        let Some(model) = settings.model.clone() else {
            let m = Message { id: new_id(), project_id: project_id.into(), role: "error".into(), content: "No local model selected. Open Settings, check the Ollama connection, and choose your installed Qwen model.".into(), actions: None, metrics: None, created_at: now() };
            self.with_db(|c| db::insert_message(c, &m, None).map_err(dbe))?;
            self.emit("chat_message", Some(project_id), serde_json::to_value(&m).unwrap());
            return Ok(());
        };

        // Global local-inference queue (one generation at a time by default).
        let sem = self.inference.rd().clone();
        self.inference_waiting.fetch_add(1, Ordering::SeqCst);
        self.emit("queue", None, Value::Null);
        let cancel = CancellationToken::new();
        self.turn_tokens.lk().insert(project_id.to_string(), cancel.clone());
        let permit = tokio::select! {
            p = sem.acquire_owned() => p.map_err(|e| e.to_string()),
            _ = cancel.cancelled() => Err("cancelled".to_string()),
        };
        self.inference_waiting.fetch_sub(1, Ordering::SeqCst);
        let _permit = match permit {
            Ok(p) => p,
            Err(_) => {
                self.turn_tokens.lk().remove(project_id);
                return Ok(());
            }
        };
        *self.inference_active.lk() = Some(project_id.to_string());
        self.emit("queue", None, Value::Null);

        let result = self.clone().turn_body(project_id, kind, trigger, trigger_in_history, latest_user, &model, &settings, cancel.clone()).await;

        *self.inference_active.lk() = None;
        self.turn_tokens.lk().remove(project_id);
        self.emit("queue", None, Value::Null);
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn turn_body(self: Arc<Self>, project_id: &str, kind: TurnKind, trigger: &str, trigger_in_history: bool, latest_user: Option<&str>, model: &str, settings: &Settings, cancel: CancellationToken) -> Result<(), String> {
        let project = self.with_db(|c| db::get_project(c, project_id).map_err(dbe)?.ok_or_else(|| "project not found".to_string()))?;
        let ws = self.workspace_summary(&project.path);
        self.wait_for_processing(project_id).await;
        let vision = self.model_has_vision(model, settings).await;
        let mut messages = self.with_db(|c| context::build(c, &context::ContextInput { project: &project, workspace_summary: &ws, settings, trigger, trigger_in_history, vision }))?;
        let tools = actions::tool_schemas(kind);
        // File-reading progress for this reply, and resumable work from a
        // reply that ran out of action rounds.
        let checkpoint = if kind == TurnKind::User { self.with_db(|c| Ok(progress::load(c, project_id)))? } else { None };
        let resuming = checkpoint.clone().filter(|_| progress::is_continue(trigger));
        let mut goal = trigger.to_string();
        let mut continuations = 0u32;
        let mut force_final_now = false;
        let reads = std::sync::Mutex::new(crate::attachments::ReadLog::default());
        if let Some(cp) = &resuming {
            goal = cp.goal.clone();
            continuations = cp.continuations + 1;
            let mut l = crate::attachments::ReadLog::with_prior(cp.reads.clone());
            l.requested = cp.requested.clone();
            *reads.lock().unwrap() = l;
            if let Some(sys) = messages.first_mut() {
                sys.content.push_str(&progress::resume_section(cp));
            }
            force_final_now = continuations > MAX_CONTINUATIONS;
        }
        // Files whose whole text is in the instructions count as read.
        {
            let sys = messages.first().map(|m| m.content.clone()).unwrap_or_default();
            let active = self.with_db(|c| crate::attachments::list_active(c, project_id).map_err(dbe))?;
            let mut log = reads.lock().unwrap();
            for a in active.iter().filter(|a| sys.contains(&format!("<file ref=\"{}\" name=", a.label()))) {
                log.add_in_context(a);
            }
        }
        // The reply's requests must stay inside the context window with room
        // for the answer, so no tool result is ever cut off by the model.
        let window = (settings.num_ctx as usize).saturating_sub(settings.max_output_tokens as usize + 128);
        let mut stop_reason: Option<&'static str> = None;
        let mut final_round_reason: Option<String> = None;
        let msg_id = new_id();
        let llm = self.llm.rd().clone();
        let mut content = String::new();
        let mut action_log: Vec<Value> = vec![];
        let mut metrics_total = Metrics { model: Some(model.into()), ..Default::default() };
        let mut errors = 0usize;
        let mut failure: Option<String> = None;
        let mut no_tools = false;

        self.emit("chat_stream", Some(project_id), json!({ "id": msg_id, "delta": "", "phase": "start" }));
        let mut last_prompt_tokens: Option<i64> = None;
        let mut nudges = 0usize;
        // A premature partial answer, kept only as a fallback after a nudge.
        let mut interim: Option<String> = None;
        for round in 0..MAX_TOOL_ROUNDS {
            // The last round is reserved for an answer: tools are switched off
            // and the model is asked to answer the original request from what
            // it has read. Repeated no-progress reads move there early.
            let (repeats, context_full) = { let l = reads.lock().unwrap(); (l.repeats, l.context_full) };
            let final_round = round + 1 == MAX_TOOL_ROUNDS || repeats >= STALL_REPEATS || context_full || (force_final_now && round == 0);
            if final_round && round > 0 || force_final_now && round == 0 {
                let why = if force_final_now {
                    stop_reason = Some("continuation_limit");
                    format!("this work has already been continued {MAX_CONTINUATIONS} times.")
                } else if context_full {
                    stop_reason = Some("context_limit");
                    "the context window has no room for more file text.".to_string()
                } else if repeats >= STALL_REPEATS {
                    stop_reason = Some("repeat_reads");
                    "the last file actions repeated earlier ones without new information.".to_string()
                } else {
                    stop_reason = Some("action_limit");
                    format!("the {} file/tool actions available for one reply are used up.", MAX_TOOL_ROUNDS - 1)
                };
                final_round_reason = Some(why.clone());
                let note = progress::final_answer_note(&goal, &reads.lock().unwrap(), &why);
                messages.push(ChatMsg::new("user", note));
            }
            let req = ChatRequest {
                model: model.into(),
                messages: messages.clone(),
                tools: if errors > MAX_ACTION_ERRORS || no_tools || final_round_reason.is_some() { vec![] } else { tools.clone() },
                num_ctx: settings.num_ctx,
                num_predict: settings.max_output_tokens,
                think: settings.think,
                keep_alive: settings.keep_alive.clone(),
            };
            let me = self.clone();
            let pid = project_id.to_string();
            let mid = msg_id.clone();
            let mut on_delta = move |d: &str| {
                me.streams.lk().entry(pid.clone()).or_insert_with(|| (mid.clone(), String::new())).1.push_str(d);
                me.emit("chat_stream", Some(&pid), json!({ "id": mid, "delta": d }));
            };
            let resp = match llm.chat(req, &mut on_delta, cancel.clone()).await {
                Ok(r) => r,
                Err(e) if !no_tools && e.contains(crate::ollama::NO_TOOLS) => {
                    // Chat still works with a model that lacks tool calling; it
                    // just cannot change the PRD or tasks. Say so, retry plainly.
                    no_tools = true;
                    content.push_str(&format!("_Note: {model} does not support tool calling, so I can chat but cannot update the PRD or tasks. Choose a tool-capable model (such as qwen3) in Settings._\n\n"));
                    continue;
                }
                Err(e) => {
                    failure = Some(if e == "cancelled" { "(stopped)".into() } else { e });
                    break;
                }
            };
            last_prompt_tokens = resp.metrics.prompt_tokens.or(last_prompt_tokens);
            // Room left for tool results: from Ollama's own count of this
            // request plus the reply, or Bench's estimate if none came back.
            {
                let used_est: usize = messages.iter().map(|m| context::est_tokens(&m.content) + 8).sum::<usize>() + context::est_tokens(&resp.content);
                let used_real = resp.metrics.prompt_tokens.map(|p| p as usize + resp.metrics.output_tokens.unwrap_or(0) as usize);
                // A count far below the estimate means Ollama reported only uncached tokens.
                let used = match used_real { Some(r) if r * 2 >= used_est => r, _ => used_est };
                // Keep room for the final-answer note (~250 tokens) and call overhead.
                let room_tokens = window.saturating_sub(used + 350 + 60 * resp.tool_calls.len());
                reads.lock().unwrap().room_chars = Some(room_tokens * 3 / resp.tool_calls.len().max(1));
            }
            if resp.done_reason.as_deref() == Some("length") {
                stop_reason = Some("output_limit");
            }
            for (a, b) in [
                (&mut metrics_total.prompt_tokens, resp.metrics.prompt_tokens),
                (&mut metrics_total.output_tokens, resp.metrics.output_tokens),
            ] {
                if let Some(b) = b { *a = Some(a.unwrap_or(0) + b); }
            }
            for (a, b) in [
                (&mut metrics_total.total_ms, resp.metrics.total_ms),
                (&mut metrics_total.load_ms, resp.metrics.load_ms),
                (&mut metrics_total.prompt_ms, resp.metrics.prompt_ms),
                (&mut metrics_total.output_ms, resp.metrics.output_ms),
            ] {
                if let Some(b) = b { *a = Some(a.unwrap_or(0.0) + b); }
            }
            let mut text = strip_bench_notes(&strip_think(&resp.content));
            if final_round_reason.is_some() {
                // With tools off, a stray tool-call block in the text is not an answer.
                if let Some(i) = text.find("<tool_call>") {
                    text = text[..i].trim().to_string();
                }
            }
            if !text.is_empty() {
                if !content.is_empty() {
                    content.push_str("\n\n");
                }
                content.push_str(&text);
            }
            // Answered with part of the asked-for range still unread and rounds
            // to spare: send the model back to read it (bounded).
            if resp.tool_calls.is_empty() && final_round_reason.is_none() && nudges < progress::MAX_READ_NUDGES && round + 2 < MAX_TOOL_ROUNDS && !no_tools {
                let nudge = progress::unread_nudge(&reads.lock().unwrap());
                if let Some(nudge) = nudge {
                    nudges += 1;
                    if !text.is_empty() {
                        // Take this round's partial text back out of the reply.
                        if let Some(i) = content.rfind(&text) {
                            content.truncate(i);
                            content = content.trim_end().to_string();
                        }
                        interim = Some(text.clone());
                    }
                    messages.push(ChatMsg::new("assistant", resp.content.clone()));
                    messages.push(ChatMsg::new("user", nudge));
                    continue;
                }
            }
            if resp.tool_calls.is_empty() || final_round_reason.is_some() {
                break;
            }
            messages.push(ChatMsg {
                role: "assistant".into(),
                // The qwen3 template renders an assistant message's text OR its
                // tool calls, never both; the calls must survive so each tool
                // result follows the call that produced it.
                content: String::new(),
                tool_calls: Some(resp.tool_calls.iter().map(|t| json!({ "function": { "name": t.name, "arguments": t.arguments } })).collect()),
                tool_name: None,
                images: None,
            });
            for call in &resp.tool_calls {
                reads.lock().unwrap().last_detail = None;
                let outcome = actions::parse(call).and_then(|a| {
                    self.with_db(|c| actions::apply(&ApplyCtx { conn: c, project_id, turn: kind, latest_user_message: latest_user, reads: Some(&reads) }, &a)).map(|r| (a, r))
                });
                let detail = reads.lock().unwrap().last_detail.take();
                match outcome {
                    Ok((a, (msg, fx))) => {
                        // Refused as a repeat, or for lack of context room: nothing new was read.
                        let repeat = msg.starts_with("ALREADY ") || msg.starts_with("CONTEXT FULL");
                        let entry = json!({ "name": a.name(), "ok": true, "result": msg, "args": call.arguments, "detail": detail, "repeat": repeat });
                        action_log.push(entry.clone());
                        self.emit("action", Some(project_id), entry);
                        if fx.prd_version.is_some() || fx.tasks_changed || fx.project_state.is_some() {
                            self.changed(project_id);
                        }
                        if let Some(st) = fx.project_state {
                            self.activity(Some(project_id), "info", &format!("Orchestrator set project to {st}"));
                            if st == ProjectState::Running {
                                self.paused_all_check();
                            }
                        }
                        if fx.wake_scheduler {
                            self.wake.notify_one();
                        }
                        messages.push(ChatMsg { role: "tool".into(), content: format!("OK: {msg}"), tool_calls: None, tool_name: Some(call.name.clone()), images: None });
                    }
                    Err(e) => {
                        errors += 1;
                        let entry = json!({ "name": call.name, "ok": false, "result": e, "args": call.arguments, "detail": detail });
                        action_log.push(entry.clone());
                        self.emit("action", Some(project_id), entry);
                        messages.push(ChatMsg { role: "tool".into(), content: format!("REJECTED: {e}. Nothing was changed. Fix the arguments or explain to the user."), tool_calls: None, tool_name: Some(call.name.clone()), images: None });
                    }
                }
            }
        }

        // Outcome of this reply's file work: a grounded fallback if the model
        // said nothing, and a checkpoint when the action limit left real work.
        if failure.is_none() && kind == TurnKind::User {
            let log = reads.lock().unwrap();
            let left = progress::remaining(&log);
            if content.trim().is_empty() {
                if let Some(t) = interim.take() {
                    content = t;
                }
            }
            if content.trim().is_empty() && final_round_reason.is_some() {
                content = progress::fallback_answer(&goal, &log);
            }
            let unfinished = stop_reason.is_none() && !log.requested_unread().is_empty();
            if unfinished {
                stop_reason = Some("unfinished_read");
                final_round_reason = Some("the reply ended before the whole range that was asked for had been read.".into());
            }
            let limited = matches!(stop_reason, Some("action_limit") | Some("repeat_reads") | Some("context_limit") | Some("unfinished_read"));
            let summary = log.summary();
            if limited && !left.is_empty() {
                let cp = progress::Checkpoint {
                    goal: goal.clone(),
                    reads: log.prior.iter().chain(log.spans.iter()).cloned().collect(),
                    findings: content.clone(),
                    remaining: left.clone(),
                    continuations,
                    created_at: now(),
                    requested: log.requested.clone(),
                };
                self.with_db(|c| progress::save(c, project_id, &cp).map_err(dbe))?;
                content.push_str(&format!(
                    "\n\n_{}: {} Read so far: {}. Not read yet: {}. Say \"continue\" and I'll pick up from the unread part ({} of {MAX_CONTINUATIONS} continuations used)._",
                    match stop_reason { Some("repeat_reads") => "Stopped repeating reads", Some("context_limit") => "Context limit", Some("unfinished_read") => "Reading not finished", _ => "Action limit" },
                    final_round_reason.clone().unwrap_or_default(),
                    if summary.is_empty() { "nothing".into() } else { summary.join("; ") },
                    left.join("; "),
                    continuations
                ));
            } else {
                if stop_reason == Some("continuation_limit") {
                    content.push_str(&format!("\n\n_Continuation limit: this work was continued {MAX_CONTINUATIONS} times, so I answered from what was read instead of reading more. Ask a narrower question to look at a specific part._"));
                } else if limited {
                    content.push_str(&format!("\n\n_{}: {} Everything that was read is used above._", match stop_reason { Some("repeat_reads") => "Stopped repeating reads", Some("context_limit") => "Context limit", _ => "Action limit" }, final_round_reason.clone().unwrap_or_default()));
                }
                // The work is answered, or a new request replaced it.
                if checkpoint.is_some() {
                    self.with_db(|c| progress::clear(c, project_id).map_err(dbe))?;
                }
            }
        }
        // A dispatch saved while the project isn't running starts nothing; say
        // so plainly in case the model's text implies otherwise.
        if failure.is_none() && action_log.iter().any(|a| a["ok"] == true && a["result"].as_str().map(|r| r.contains("Work begins when the user starts the project") || r.contains("when the project starts")).unwrap_or(false)) {
            let running = self.with_db(|c| Ok(db::get_project(c, project_id).map_err(dbe)?.map(|p| p.state == ProjectState::Running).unwrap_or(false)))?;
            if !running {
                content.push_str("\n\n_Bench: nothing is being built yet. Builder guidance was saved; work starts when you click **Start building** or ask the lead to start._");
            }
        }
        if stop_reason == Some("output_limit") && failure.is_none() {
            content.push_str(&format!("\n\n_Output limit: this reply reached the maximum output length ({} tokens) and may be cut off. You can raise \"Max output tokens\" in Settings._", settings.max_output_tokens));
        }
        if let (Some(p), ctx) = (last_prompt_tokens, settings.num_ctx) {
            if p as f64 >= ctx as f64 * 0.97 && failure.is_none() && stop_reason != Some("context_limit") {
                content.push_str(&format!("\n\n_Context limit: the request filled the model's context window ({ctx} tokens), so the oldest parts may have been dropped by the model._"));
                stop_reason = stop_reason.or(Some("context_limit"));
            }
        }

        if errors > MAX_ACTION_ERRORS {
            content.push_str(&format!("\n\n_{} of my actions were rejected by validation, so nothing ambiguous was executed. You can rephrase or edit the PRD/tasks directly._", errors));
        }
        // A reply cut off by an error is a failed reply (Retry is offered); its
        // partial text is kept. A reply the user stopped is still a reply.
        let role = if failure.as_deref().map(|f| f != "(stopped)").unwrap_or(false) { "error" } else { "assistant" };
        if failure.is_some() {
            // Keep what was already streamed to the user in the failed round.
            if let Some((_, streamed)) = self.streams.lk().get(project_id) {
                let streamed = strip_think(streamed);
                if streamed.trim().len() > content.trim().len() {
                    content = streamed.trim().to_string();
                }
            }
        }
        if let Some(f) = &failure {
            if f == "(stopped)" {
                content.push_str(if content.is_empty() { "_(stopped)_" } else { "\n\n_(stopped)_" });
            } else {
                content = if content.is_empty() {
                    format!("Local model error: {f}\n\nYour message is saved. Press **Retry** to try again.")
                } else {
                    format!("{content}\n\n_The reply was cut off — local model error: {f}. Press **Retry** to try again._")
                };
            }
        }
        if content.trim().is_empty() {
            content = if action_log.is_empty() { "_(no reply)_".into() } else { "Done.".into() };
        }
        let mut metrics = serde_json::to_value(&metrics_total).ok();
        if let (Some(Value::Object(m)), Some(r)) = (metrics.as_mut(), stop_reason) {
            m.insert("stop_reason".into(), json!(r));
        }
        let m = Message { id: msg_id.clone(), project_id: project_id.into(), role: role.into(), content, actions: if action_log.is_empty() { None } else { Some(Value::Array(action_log)) }, metrics, created_at: now() };
        self.streams.lk().remove(project_id);
        self.with_db(|c| db::insert_message(c, &m, None).map_err(dbe))?;
        self.emit("chat_stream", Some(project_id), json!({ "id": msg_id, "phase": "end" }));
        self.emit("chat_message", Some(project_id), serde_json::to_value(&m).unwrap());
        Ok(())
    }

    fn paused_all_check(&self) {
        if self.paused_all.load(Ordering::SeqCst) {
            self.activity(None, "warn", "All work is paused globally; click Resume all to dispatch workers.");
        }
    }

    pub fn stop_generation(&self, project_id: &str) {
        if let Some(t) = self.turn_tokens.lk().get(project_id) {
            t.cancel();
        }
    }

    // ---------------- user edits ----------------

    pub fn save_prd(self: &Arc<Self>, project_id: &str, content: &str, note: &str) -> Result<i64, String> {
        if content.trim().is_empty() {
            return Err("the PRD cannot be empty".into());
        }
        let v = self.with_db(|c| db::insert_prd(c, project_id, &truncate(content, 60_000), "user", if note.trim().is_empty() { "Edited by you" } else { note }).map_err(dbe))?;
        self.activity(Some(project_id), "info", &format!("You edited the PRD (v{v})"));
        self.changed(project_id);
        let trigger = format!("The user edited the PRD directly; it is now v{v}. Change note: {}. Compare it with the task list. If requirements changed, reconcile tasks with upsert_tasks or cancel_task (completed work that still applies stays). Then briefly tell the user what you changed.", if note.is_empty() { "(none)" } else { note });
        self.spawn_turn(project_id.into(), TurnKind::User, trigger, false, None, None);
        Ok(v)
    }

    pub fn save_task(self: &Arc<Self>, project_id: &str, spec: actions::TaskSpec) -> Result<String, String> {
        let a = actions::Action::UpsertTasks(vec![spec]);
        let (msg, fx) = self.with_db(|c| actions::apply(&ApplyCtx { conn: c, project_id, turn: TurnKind::User, latest_user_message: None, reads: None }, &a))?;
        if fx.wake_scheduler {
            self.wake.notify_one();
        }
        self.activity(Some(project_id), "info", &format!("You edited tasks: {msg}"));
        self.changed(project_id);
        Ok(msg)
    }

    pub fn cancel_task(&self, project_id: &str, task_id: &str) -> Result<(), String> {
        self.with_db(|c| {
            let mut t = db::get_task(c, task_id).map_err(dbe)?.filter(|t| t.project_id == project_id).ok_or("task not found")?;
            if task_state::is_active(t.status) {
                return Err("stop the current run before cancelling this task".into());
            }
            task_state::set_status(&mut t, TaskStatus::Cancelled)?;
            db::update_task(c, &t).map_err(dbe)
        })?;
        self.changed(project_id);
        Ok(())
    }

    /// Explicitly retry a blocked task (resets its attempt counters).
    pub fn retry_task(&self, project_id: &str, task_id: &str) -> Result<(), String> {
        self.with_db(|c| {
            let mut t = db::get_task(c, task_id).map_err(dbe)?.filter(|t| t.project_id == project_id).ok_or("task not found")?;
            if !matches!(t.status, TaskStatus::Blocked | TaskStatus::Cancelled) {
                return Err("only blocked or cancelled tasks can be retried".into());
            }
            let target = if t.status == TaskStatus::Cancelled { TaskStatus::Queued } else if t.test_phase == TestPhase::Validate && t.attempts > 0 && t.feedback.is_empty() { TaskStatus::AwaitingTesting } else if t.feedback.is_empty() { TaskStatus::Queued } else { TaskStatus::NeedsFixes };
            task_state::set_status(&mut t, target)?;
            t.attempts = 0;
            t.identical_failures = 0;
            t.interrupted = false;
            db::update_task(c, &t).map_err(dbe)?;
            let p = db::get_project(c, project_id).map_err(dbe)?.ok_or("project not found")?;
            if p.state == ProjectState::Blocked || p.state == ProjectState::Finished {
                db::set_project_state(c, project_id, ProjectState::Running, None).map_err(dbe)?;
            }
            Ok(())
        })?;
        self.wake.notify_one();
        self.changed(project_id);
        Ok(())
    }

    // ---------------- controls ----------------

    pub fn start_building(&self, project_id: &str) -> Result<(), String> {
        let n = self.with_db(|c| actions::start_project(c, project_id))?;
        self.activity(Some(project_id), "info", &format!("Started building ({n} task(s) in play)"));
        self.paused_all_check();
        self.wake.notify_one();
        self.changed(project_id);
        Ok(())
    }

    pub fn pause_project(&self, project_id: &str) -> Result<(), String> {
        self.with_db(|c| {
            let p = db::get_project(c, project_id).map_err(dbe)?.ok_or("project not found")?;
            if matches!(p.state, ProjectState::Running | ProjectState::Blocked | ProjectState::Interrupted) {
                db::set_project_state(c, project_id, ProjectState::Paused, None).map_err(dbe)?;
            }
            Ok(())
        })?;
        self.activity(Some(project_id), "info", "Project paused: no new work will be dispatched");
        self.changed(project_id);
        Ok(())
    }

    pub fn resume_project(&self, project_id: &str) -> Result<(), String> {
        self.with_db(|c| {
            let p = db::get_project(c, project_id).map_err(dbe)?.ok_or("project not found")?;
            let tasks = db::list_tasks(c, project_id).map_err(dbe)?;
            if tasks.iter().all(|t| task_state::is_terminal(t.status) || t.status == TaskStatus::Draft) && tasks.iter().any(|t| t.status == TaskStatus::Draft) && p.state == ProjectState::Idle {
                return Err("use Start building to begin this project".into());
            }
            for mut t in tasks {
                if t.status == TaskStatus::Paused {
                    task_state::unpause(&mut t);
                    db::update_task(c, &t).map_err(dbe)?;
                }
            }
            db::set_project_state(c, project_id, ProjectState::Running, None).map_err(dbe)?;
            let mut p = db::get_project(c, project_id).map_err(dbe)?.unwrap();
            p.iteration_count = 0;
            db::update_project(c, &p).map_err(dbe)
        })?;
        self.activity(Some(project_id), "info", "Project resumed");
        self.paused_all_check();
        self.wake.notify_one();
        self.changed(project_id);
        Ok(())
    }

    /// Stop the project's active worker run and orchestrator generation.
    /// The project is paused so nothing is re-dispatched until you resume.
    pub fn stop_run(&self, project_id: &str) -> Result<(), String> {
        self.with_db(|c| {
            let p = db::get_project(c, project_id).map_err(dbe)?.ok_or("project not found")?;
            if p.state == ProjectState::Running {
                db::set_project_state(c, project_id, ProjectState::Paused, None).map_err(dbe)?;
            }
            Ok(())
        })?;
        let runs = self.with_db(|c| db::active_runs(c).map_err(dbe))?;
        let tokens = self.run_tokens.lk();
        for r in runs.iter().filter(|r| r.project_id == project_id) {
            if let Some(t) = tokens.get(&r.id) {
                t.cancel();
            }
        }
        drop(tokens);
        self.stop_generation(project_id);
        self.activity(Some(project_id), "info", "Stopping current run; progress is kept and the project is paused");
        self.changed(project_id);
        Ok(())
    }

    pub fn pause_all(&self) -> Result<(), String> {
        self.paused_all.store(true, Ordering::SeqCst);
        self.with_db(|c| db::set_kv(c, "paused_all", Some("1")).map_err(dbe))?;
        self.activity(None, "info", "All projects paused: no new work will be dispatched");
        self.emit("dashboard_changed", None, Value::Null);
        Ok(())
    }

    pub fn resume_all(&self) -> Result<(), String> {
        self.paused_all.store(false, Ordering::SeqCst);
        self.with_db(|c| db::set_kv(c, "paused_all", None).map_err(dbe))?;
        self.activity(None, "info", "Global pause lifted");
        self.wake.notify_one();
        self.emit("dashboard_changed", None, Value::Null);
        Ok(())
    }

    pub fn stop_all(&self) -> Result<(), String> {
        self.pause_all()?;
        for t in self.run_tokens.lk().values() {
            t.cancel();
        }
        for t in self.turn_tokens.lk().values() {
            t.cancel();
        }
        self.activity(None, "warn", "Stopping all runs");
        Ok(())
    }

    pub fn resume_claude(&self) -> Result<(), String> {
        *self.claude_hold.lk() = None;
        self.with_db(|c| db::set_kv(c, "claude_hold", None).map_err(dbe))?;
        self.activity(None, "info", "Claude workers resumed");
        self.wake.notify_one();
        self.emit("dashboard_changed", None, Value::Null);
        Ok(())
    }

    fn set_claude_hold(&self, message: &str, resets_at: Option<i64>) {
        let h = ClaudeHold { message: message.into(), resets_at, since: now() };
        let _ = self.with_db(|c| db::set_kv(c, "claude_hold", Some(&json!({ "message": h.message, "resets_at": h.resets_at, "since": h.since }).to_string())).map_err(dbe));
        *self.claude_hold.lk() = Some(h);
        self.emit("dashboard_changed", None, Value::Null);
    }

    // ---------------- recovery ----------------

    /// Called once at startup, before the scheduler runs. Active runs from a
    /// previous process are marked interrupted (never complete); their tasks
    /// return to the queue flagged as interrupted; affected projects wait for
    /// an explicit Resume. Nothing is re-executed automatically.
    pub fn recover(&self) -> Result<usize, String> {
        self.recover_with(HashSet::new())
    }

    /// `had_work`: projects whose runs were already saved as interrupted by a
    /// graceful shutdown; they are marked Interrupted like crash-recovered ones,
    /// so nothing restarts until the user presses Resume.
    fn recover_with(&self, had_work: HashSet<String>) -> Result<usize, String> {
        let (count, projects) = self.with_db(|c| {
            let runs = db::active_runs(c).map_err(dbe)?;
            let mut projects = had_work;
            for mut r in runs.clone() {
                if let Some(pid) = r.pid {
                    // Owned orphan from a crash: only if it still looks like the CLI we started.
                    let table = crate::procs::process_table();
                    if table.iter().any(|p| p.pid as i64 == pid && p.comm.contains("claude")) {
                        let mut tr = crate::procs::Tracker::new(pid as i32);
                        tr.terminate(Duration::from_secs(3));
                    }
                }
                r.status = RunStatus::Interrupted;
                r.ended_at = Some(now());
                r.error = Some("The app closed while this run was active".into());
                db::update_run(c, &r).map_err(dbe)?;
                projects.insert(r.project_id.clone());
            }
            for p in db::list_projects(c).map_err(dbe)? {
                let mut touched = projects.contains(&p.id);
                for mut t in db::list_tasks(c, &p.id).map_err(dbe)? {
                    if task_state::is_active(t.status) {
                        task_state::return_to_queue(&mut t, true);
                        db::update_task(c, &t).map_err(dbe)?;
                        touched = true;
                    }
                }
                if touched && matches!(p.state, ProjectState::Running | ProjectState::Paused) {
                    db::set_project_state(c, &p.id, ProjectState::Interrupted, Some("Work was interrupted when the app closed. Review, then click Resume.")).map_err(dbe)?;
                    db::set_project_activity(c, &p.id, None).map_err(dbe)?;
                    let m = Message { id: new_id(), project_id: p.id.clone(), role: "event".into(), content: "Work was interrupted when the app closed. Interrupted tasks went back to the queue (nothing was marked complete). Click Resume to continue; workers will inspect the current files before continuing.".into(), actions: None, metrics: None, created_at: now() };
                    db::insert_message(c, &m, None).map_err(dbe)?;
                }
            }
            Ok((runs.len(), projects))
        })?;
        for p in &projects {
            self.activity(Some(p), "warn", "Recovered interrupted work; waiting for you to resume");
        }
        Ok(count)
    }

    /// App shutdown: cancel owned work and record it as interrupted.
    pub async fn shutdown(self: &Arc<Self>) {
        if self.shutting_down.swap(true, Ordering::SeqCst) && self.run_tokens.lk().is_empty() {
            return; // an earlier shutdown already finished
        }
        let had_work: HashSet<String> = self.with_db(|c| db::active_runs(c).map_err(dbe)).unwrap_or_default().into_iter().map(|r| r.project_id).collect();
        let tokens: Vec<CancellationToken> = self.run_tokens.lk().values().cloned().collect();
        for t in &tokens {
            t.cancel();
        }
        for t in self.turn_tokens.lk().values() {
            t.cancel();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !self.run_tokens.lk().is_empty() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let _ = self.recover_with(had_work);
    }

    // ---------------- scheduler ----------------

    pub fn start_scheduler(self: &Arc<Self>) {
        let me = self.clone();
        self.rt.spawn(async move {
            loop {
                tokio::select! {
                    _ = me.wake.notified() => {},
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {},
                }
                if me.shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                if let Err(e) = me.tick() {
                    me.activity(None, "error", &format!("Scheduler: {e}"));
                }
            }
        });
    }

    /// One scheduling round. Returns the run ids started.
    pub fn tick(self: &Arc<Self>) -> Result<Vec<String>, String> {
        let settings = self.settings();
        let held: HashSet<String> = self.review_hold.lk().clone();
        let (snaps, global) = self.with_db(|c| {
            let active = db::active_runs(c).map_err(dbe)?;
            let mut snaps = vec![];
            for p in db::list_projects(c).map_err(dbe)? {
                let mut tasks = db::list_tasks(c, &p.id).map_err(dbe)?;
                for t in tasks.iter_mut() {
                    if held.contains(&t.id) {
                        t.status = TaskStatus::Paused; // waiting for orchestrator review
                    }
                }
                snaps.push(ProjectSnapshot {
                    id: p.id.clone(),
                    path: workspace::canonical(&p.path),
                    state: p.state,
                    last_dispatch_at: p.last_dispatch_at.clone(),
                    tasks,
                    active_worker: active.iter().find(|r| r.project_id == p.id && r.role != Role::Orchestrator).map(|r| r.role),
                    runs_this_session: p.iteration_count,
                    has_open_questions: !db::open_questions(c, &p.id).map_err(dbe)?.is_empty(),
                });
            }
            let g = GlobalSnapshot {
                active_claude: active.iter().filter(|r| r.role != Role::Orchestrator).count(),
                active_testers: active.iter().filter(|r| r.role == Role::Tester).count(),
                claude_hold: self.claude_hold.lk().is_some(),
                paused_all: self.paused_all.load(Ordering::SeqCst),
            };
            Ok((snaps, g))
        })?;
        let plan = scheduler::plan(&snaps, &global, SchedLimits { max_claude: settings.max_claude_workers, max_testers: settings.max_testers, max_runs_per_project: settings.max_runs_per_project });

        let changed = *self.waiting.lk() != plan.waiting;
        *self.waiting.lk() = plan.waiting.clone();
        for (pid, w) in &plan.waiting {
            if *w == Waiting::IterationLimit {
                let _ = self.with_db(|c| db::set_project_state(c, pid, ProjectState::Blocked, Some("Reached the run limit for this session. Review progress, then Resume to allow more runs.")).map_err(dbe));
                self.activity(Some(pid), "warn", "Blocked: reached the configured run limit");
                self.changed(pid);
            }
        }
        if changed {
            self.emit("queue", None, Value::Null);
        }

        let mut started = vec![];
        for d in plan.dispatches {
            match self.claim(&d) {
                Ok(Some(run_id)) => {
                    let me = self.clone();
                    let rid = run_id.clone();
                    self.rt.spawn(async move { me.run_worker(rid).await });
                    started.push(run_id);
                }
                Ok(None) => {}
                Err(e) => self.activity(Some(&d.project_id), "error", &format!("Could not dispatch: {e}")),
            }
        }
        // Completion and regression checks for running projects with nothing active.
        for s in &snaps {
            if s.state == ProjectState::Running && s.active_worker.is_none() {
                self.check_completion(&s.id)?;
            }
        }
        Ok(started)
    }

    /// Atomically claim a dispatch: re-validate the task under the DB lock,
    /// insert the run (unique index guards duplicates), move the task.
    fn claim(&self, d: &scheduler::Dispatch) -> Result<Option<String>, String> {
        let r = self.with_db(|c| {
            let tx = c.unchecked_transaction().map_err(dbe)?;
            let p = db::get_project(c, &d.project_id).map_err(dbe)?.ok_or("project gone")?;
            if p.state != ProjectState::Running {
                return Ok(None);
            }
            let Some(mut t) = db::get_task(c, &d.task_id).map_err(dbe)? else { return Ok(None) };
            let ok = match d.role {
                Role::Builder => matches!(t.status, TaskStatus::Queued | TaskStatus::NeedsFixes),
                Role::Tester => t.status == TaskStatus::AwaitingTesting,
                Role::Orchestrator => false,
            };
            if !ok {
                return Ok(None);
            }
            let prd_v = db::prd_version_number(c, &p.id).map_err(dbe)?;
            let run = Run {
                id: new_id(), project_id: p.id.clone(), task_id: Some(t.id.clone()), role: d.role, phase: d.phase,
                status: RunStatus::Starting, session_id: None, pid: None, started_at: now(), ended_at: None,
                exit_code: None, error: None, summary: None, handoff: None, prd_version: prd_v, changed_files: vec![],
                fingerprint_before: None, fingerprint_after: None,
                activity: Some(if d.role == Role::Builder { format!("Builder starting {}", t.key) } else { format!("Tester starting {}", t.key) }),
            };
            if let Err(e) = db::insert_run(c, &run) {
                // Unique-index violation: another worker is active for this project.
                return if e.to_string().contains("UNIQUE") { Ok(None) } else { Err(dbe(e)) };
            }
            task_state::set_status(&mut t, if d.role == Role::Builder { TaskStatus::Building } else { TaskStatus::Testing })?;
            t.prd_version = prd_v.max(t.prd_version);
            db::update_task(c, &t).map_err(dbe)?;
            let mut p = p;
            p.last_dispatch_at = Some(now());
            p.iteration_count += 1;
            p.current_activity = run.activity.clone();
            db::update_project(c, &p).map_err(dbe)?;
            tx.commit().map_err(dbe)?;
            Ok(Some((run.id.clone(), t.key.clone())))
        })?;
        if let Some((rid, key)) = &r {
            let role = if d.role == Role::Builder { "Builder" } else { "Tester" };
            self.activity(Some(&d.project_id), "info", &format!("{role} dispatched on {key}"));
            self.changed(&d.project_id);
            return Ok(Some(rid.clone()));
        }
        Ok(None)
    }

    fn check_completion(self: &Arc<Self>, project_id: &str) -> Result<(), String> {
        let lead_busy = self.turns_pending.lk().get(project_id).copied().unwrap_or(0) > 0;
        let outcome = self.with_db(|c| {
            let tasks = db::list_tasks(c, project_id).map_err(dbe)?;
            let live: Vec<&Task> = tasks.iter().filter(|t| t.status != TaskStatus::Cancelled).collect();
            // Nothing can move without the user: every open task is blocked.
            let open: Vec<&Task> = live.iter().copied().filter(|t| t.status != TaskStatus::Passed).collect();
            if !lead_busy && !open.is_empty() && open.iter().all(|t| t.status == TaskStatus::Blocked) {
                let mut p = db::get_project(c, project_id).map_err(dbe)?.ok_or("project gone")?;
                let reasons: Vec<String> = open.iter().map(|t| format!("{}: {}", t.key, truncate(t.blocked_reason.as_deref().unwrap_or("needs your input"), 160))).collect();
                p.state = ProjectState::Blocked;
                p.blocked_reason = Some(format!("Waiting for you. {}", reasons.join(" · ")));
                p.current_activity = None;
                db::update_project(c, &p).map_err(dbe)?;
                return Ok(Some(format!("blocked:{}", reasons.join(" · "))));
            }
            if live.is_empty() || live.iter().any(|t| t.status != TaskStatus::Passed) {
                return Ok(None);
            }
            let stale: Vec<&Task> = live.iter().copied().filter(|t| t.validation_stale).collect();
            if !stale.is_empty() {
                // Product code changed after these passed: re-validate before finishing.
                let keys: Vec<String> = stale.iter().map(|t| t.key.clone()).collect();
                for t in stale {
                    let mut t = t.clone();
                    task_state::set_status(&mut t, TaskStatus::AwaitingTesting)?;
                    t.test_phase = TestPhase::Validate;
                    db::update_task(c, &t).map_err(dbe)?;
                }
                return Ok(Some(format!("revalidate:{}", keys.join(", "))));
            }
            let mut p = db::get_project(c, project_id).map_err(dbe)?.ok_or("project gone")?;
            p.state = ProjectState::Finished;
            p.current_activity = None;
            db::update_project(c, &p).map_err(dbe)?;
            Ok(Some(format!("finished:{}", live.len())))
        })?;
        match outcome.as_deref() {
            Some(s) if s.starts_with("blocked:") => {
                self.activity(Some(project_id), "warn", &format!("Waiting for you: every open task is blocked ({})", &s[8..]));
                self.changed(project_id);
            }
            Some(s) if s.starts_with("revalidate:") => {
                self.activity(Some(project_id), "info", &format!("Code changed after validation; re-testing {}", &s[11..]));
                self.wake.notify_one();
                self.changed(project_id);
            }
            Some(s) if s.starts_with("finished:") => {
                let text = format!("All {} tasks passed validation. The agreed scope is complete.", &s[9..]);
                self.post_event(project_id, &text);
                self.activity(Some(project_id), "info", "Finished: all tasks passed");
                self.changed(project_id);
                if self.settings().orchestrator_review {
                    self.spawn_turn(project_id.into(), TurnKind::Review, format!("{text} Summarize the outcome for the user in a few sentences and update the progress summary. Do not propose new features."), false, None, None);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn post_event(&self, project_id: &str, text: &str) {
        let m = Message { id: new_id(), project_id: project_id.into(), role: "event".into(), content: text.into(), actions: None, metrics: None, created_at: now() };
        if self.with_db(|c| db::insert_message(c, &m, None).map_err(dbe)).is_ok() {
            self.emit("chat_message", Some(project_id), serde_json::to_value(&m).unwrap());
        }
    }

    // ---------------- worker runs ----------------

    async fn run_worker(self: Arc<Self>, run_id: String) {
        let cancel = CancellationToken::new();
        self.run_tokens.lk().insert(run_id.clone(), cancel.clone());
        let r = self.clone().run_worker_inner(&run_id, cancel).await;
        if let Err(e) = r {
            // Last-resort: never leave a run "running" in the DB.
            let _ = self.with_db(|c| {
                if let Some(mut run) = db::get_run(c, &run_id).map_err(dbe)? {
                    if run.status.is_active() {
                        run.status = RunStatus::Failed;
                        run.error = Some(e.clone());
                        run.ended_at = Some(now());
                        db::update_run(c, &run).map_err(dbe)?;
                        if let Some(tid) = &run.task_id {
                            if let Some(mut t) = db::get_task(c, tid).map_err(dbe)? {
                                task_state::return_to_queue(&mut t, false);
                                db::update_task(c, &t).map_err(dbe)?;
                            }
                        }
                    }
                }
                Ok(())
            });
            if let Some(pid) = self.with_db(|c| Ok(db::get_run(c, &run_id).ok().flatten().map(|r| r.project_id))).ok().flatten() {
                self.activity(Some(&pid), "error", &format!("Worker run failed: {e}"));
                self.changed(&pid);
            }
        }
        self.run_tokens.lk().remove(&run_id);
        self.wake.notify_one();
    }

    async fn run_worker_inner(self: Arc<Self>, run_id: &str, cancel: CancellationToken) -> Result<(), String> {
        let settings = self.settings();
        let (mut run, project, task, all_tasks, prd, decisions, last_handoff) = self.with_db(|c| {
            let run = db::get_run(c, run_id).map_err(dbe)?.ok_or("run not found")?;
            let project = db::get_project(c, &run.project_id).map_err(dbe)?.ok_or("project not found")?;
            let task = db::get_task(c, run.task_id.as_deref().unwrap_or("")).map_err(dbe)?.ok_or("task not found")?;
            let all = db::list_tasks(c, &project.id).map_err(dbe)?;
            let prd = db::current_prd(c, &project.id).map_err(dbe)?;
            let decisions = db::list_decisions(c, &project.id).map_err(dbe)?;
            let last_handoff = db::list_runs(c, &project.id, 50).map_err(dbe)?.into_iter()
                .find(|r| r.role == Role::Builder && r.task_id.as_deref() == Some(task.id.as_str()) && r.handoff.is_some())
                .and_then(|r| r.handoff);
            Ok((run, project, task, all, prd, decisions, last_handoff))
        })?;
        let pid = project.id.clone();
        let role = run.role;
        let role_label = if role == Role::Builder { "Builder" } else { "Tester" };
        let phase = run.phase.unwrap_or(TestPhase::Validate);

        let exe = match self.claude_exe() {
            Ok(e) => e,
            Err(e) => {
                self.finish_setup_failure(&mut run, &task, &e)?;
                return Ok(());
            }
        };

        // Explicit per-project, per-role session. Persist a new id before starting.
        let existing = if role == Role::Builder { project.builder_session_id.clone() } else { project.tester_session_id.clone() };
        let session = match existing {
            Some(id) => SessionMode::Resume(id),
            None => {
                let id = new_id();
                self.with_db(|c| {
                    let mut p = db::get_project(c, &pid).map_err(dbe)?.unwrap();
                    if role == Role::Builder { p.builder_session_id = Some(id.clone()); } else { p.tester_session_id = Some(id.clone()); }
                    db::update_project(c, &p).map_err(dbe)
                })?;
                SessionMode::New(id)
            }
        };
        let session_id = match &session { SessionMode::New(s) | SessionMode::Resume(s) => s.clone() };

        let ws = self.workspace_summary(&project.path);
        let (att_dir, att_refs) = match self.prepare_run_attachments(run_id, &pid, &task.id) {
            Ok(x) => x,
            Err(e) => {
                self.activity(Some(&pid), "warn", &format!("Reference files could not be prepared for this run: {e}"));
                (None, vec![])
            }
        };
        let assignment = Assignment {
            project: &project, task: &task, all_tasks: &all_tasks, prd: prd.as_ref(), decisions: &decisions,
            workspace_summary: &ws, last_builder_handoff: last_handoff.as_ref(), playwright_workers: settings.playwright_workers,
            attachments: &att_refs,
        };
        let prompt = if role == Role::Builder { worker::builder_prompt(&assignment) } else { worker::tester_prompt(&assignment, phase) };
        let name = format!("{}:{}:{}", crate::config::APP_NAME.to_lowercase(), project.name, role);
        let args = worker::claude_args(role, &session, &project.allowed_commands, settings.claude_model.as_deref(), &name, att_dir.as_deref());

        let root = PathBuf::from(&project.path);
        let before = { let r = root.clone(); tokio::task::spawn_blocking(move || workspace::snapshot(&r)).await.map_err(|e| e.to_string())? };
        run.status = RunStatus::Running;
        run.session_id = Some(session_id.clone());
        run.fingerprint_before = Some(workspace::fingerprint(&before));
        self.with_db(|c| {
            db::update_run(c, &run).map_err(dbe)?;
            db::insert_run_event(c, run_id, "start", &format!("{role_label} started on {} ({})", task.key, if matches!(session, SessionMode::New(_)) { "new session" } else { "resumed session" }), Some(&format!("{} {}", exe.display(), args.iter().map(|a| if a.len() > 120 { truncate(a, 60) } else { a.clone() }).collect::<Vec<_>>().join(" ")))).map_err(dbe)
        })?;
        self.changed(&pid);

        let inv = Invocation { exe, args, cwd: root.clone(), stdin: prompt.clone(), path_env: self.tool_path.clone(), timeout: Duration::from_secs(settings.worker_timeout_minutes * 60) };
        let me = self.clone();
        let rid = run_id.to_string();
        let pid2 = pid.clone();
        let me_pid = self.clone();
        let rid_pid = run_id.to_string();
        let mut tool_count = 0usize;
        let mut last_emit = std::time::Instant::now() - Duration::from_secs(5);
        let out = runner::run(
            inv,
            cancel.clone(),
            move |os_pid| {
                let _ = me_pid.with_db(|c| { c.execute("UPDATE runs SET pid=?2 WHERE id=?1", rusqlite::params![rid_pid, os_pid as i64]).map_err(dbe) });
            },
            move |item, raw| {
                let (kind, text) = match item {
                    StreamItem::Init { model, .. } => ("init", format!("Claude session ready{}", model.as_ref().map(|m| format!(" ({m})")).unwrap_or_default())),
                    StreamItem::AssistantText(t) => ("message", truncate(t, 1200)),
                    StreamItem::ToolUse { name, input, .. } => { tool_count += 1; ("tool", describe_tool(name, input)) }
                    StreamItem::ToolResult { is_error, content, .. } => ("tool_result", if *is_error { format!("Tool error: {}", truncate(content.lines().next().unwrap_or(""), 200)) } else { truncate(content.lines().next().unwrap_or(""), 200) }),
                    StreamItem::RateLimit { status, limit_type, utilization, resets_at } => {
                        *me.rate.lk() = Some(RateInfo { status: status.clone(), limit_type: limit_type.clone(), utilization: *utilization, resets_at: *resets_at, observed_at: now() });
                        me.emit("queue", None, Value::Null);
                        ("rate_limit", format!("Claude usage status: {status}{}", utilization.map(|u| format!(" ({:.0}% of {} window)", u * 100.0, limit_type.clone().unwrap_or_default())).unwrap_or_default()))
                    }
                    StreamItem::Result(r) => ("result", if r.is_error { format!("Finished with error: {}", truncate(&r.result_text, 300)) } else { format!("Finished after {} turns", r.num_turns.unwrap_or(0)) }),
                    StreamItem::Other(k) => ("other", k.clone()),
                    StreamItem::Malformed { error, .. } => ("malformed", format!("Unparseable output line ({error})")),
                };
                let raw = Some(raw);
                let _ = me.with_db(|c| db::insert_run_event(c, &rid, kind, &text, raw).map_err(dbe));
                if kind == "tool" || kind == "message" {
                    let label = if kind == "tool" { format!("{role_label}: {text}") } else { format!("{role_label} is working") };
                    let _ = me.with_db(|c| { db::set_run_activity(c, &rid, &label).map_err(dbe)?; db::set_project_activity(c, &pid2, Some(&label)).map_err(dbe) });
                }
                if kind != "other" {
                    me.emit("run_event", Some(&pid2), json!({ "run_id": rid, "kind": kind, "text": text, "tools": tool_count }));
                    if last_emit.elapsed() > Duration::from_millis(700) {
                        last_emit = std::time::Instant::now();
                        me.changed(&pid2);
                    }
                }
            },
        )
        .await;

        let after = { let r = root.clone(); tokio::task::spawn_blocking(move || workspace::snapshot(&r)).await.map_err(|e| e.to_string())? };
        let changed = workspace::changed_files(&before, &after);
        run.changed_files = changed.iter().take(300).cloned().collect();
        run.fingerprint_after = Some(workspace::fingerprint(&after));
        run.exit_code = out.exit_code.map(|c| c as i64);
        run.ended_at = Some(now());
        if let Some(s) = &out.session_id {
            run.session_id = Some(s.clone());
        }
        let product_changes: Vec<String> = changed.iter().filter(|f| !workspace::is_test_path(f) && !workspace::is_incidental(f)).cloned().collect();
        if out.leftovers_cleaned > 0 {
            let n = out.leftovers_cleaned;
            let _ = self.with_db(|c| db::insert_run_event(c, run_id, "cleanup", &format!("Stopped {n} leftover process(es) started by the worker"), None).map_err(dbe));
        }
        let limits = Limits { max_attempts: settings.max_task_attempts, max_identical_failures: settings.max_identical_failures };
        let shutting = self.shutting_down.load(Ordering::SeqCst);

        // Decide the outcome.
        let mut task_now = self.with_db(|c| db::get_task(c, &task.id).map_err(dbe)?.ok_or_else(|| "task vanished".to_string()))?;
        let mut event_text: Option<String> = None;
        let mut review = false;
        let mut stale_others = false;
        let mut evidence_rows: Vec<worker::EvidenceDraft> = vec![];
        match &out.reason {
            EndReason::Cancelled => {
                run.status = if shutting { RunStatus::Interrupted } else { RunStatus::Cancelled };
                run.error = Some(if shutting { "App closed during the run".into() } else { "Stopped by you".into() });
                task_state::return_to_queue(&mut task_now, true);
                event_text = Some(format!("{role_label} run on {} was {}. Progress so far is kept; the task is back in the queue.", task.key, if shutting { "interrupted" } else { "stopped" }));
                stale_others = !product_changes.is_empty();
            }
            EndReason::TimedOut => {
                run.status = RunStatus::Failed;
                run.error = Some(format!("Timed out after {} minutes", settings.worker_timeout_minutes));
                if role == Role::Builder {
                    task_state::apply_builder_outcome(&mut task_now, &task_state::BuilderOutcome::Failed("timed out".into()), limits);
                } else {
                    task_state::apply_tester_verdict(&mut task_now, &task_state::TesterVerdict::Failed("timed out".into()), limits);
                }
                event_text = Some(format!("{role_label} timed out on {}.", task.key));
                stale_others = !product_changes.is_empty();
            }
            EndReason::ApiKeyRejected(src) => {
                run.status = RunStatus::Failed;
                run.error = Some(format!("Claude Code reported API-key authentication ({src}); stopped to avoid API billing"));
                task_state::return_to_queue(&mut task_now, false);
                self.set_claude_hold(&format!("Claude Code is using {src} instead of your subscription login. Run `claude auth login` and pick your Claude.ai account, then click Resume Claude."), None);
                event_text = Some("Stopped a Claude worker because it was not using your subscription login. See the banner for how to fix it.".into());
            }
            EndReason::SpawnFailed(e) => {
                run.status = RunStatus::Failed;
                run.error = Some(e.clone());
                task_state::return_to_queue(&mut task_now, false);
                self.set_claude_hold(&format!("Could not start Claude Code: {e}. Check the path in Settings."), None);
            }
            EndReason::Exited => {
                if let Some(ul) = &out.usage_limit {
                    run.status = RunStatus::UsageLimited;
                    run.error = Some(ul.message.clone());
                    task_state::return_to_queue(&mut task_now, true);
                    let when = ul.resets_at.and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| format!(" It resets around {} UTC.", d.format("%H:%M"))).unwrap_or_default();
                    self.set_claude_hold(&format!("{}.{when} Progress is saved; click Resume Claude when it has reset.", ul.message.trim_end_matches('.')), ul.resets_at);
                    event_text = Some(format!("Waiting for Claude usage to reset. {role_label} work on {} is saved and will continue after you resume.", task.key));
                } else if matches!(session, SessionMode::Resume(_)) && out.result.as_ref().map(|r| r.resume_target_missing() && r.num_turns.unwrap_or(0) == 0).unwrap_or(false) {
                    // The saved session does not exist (e.g. the run was stopped before
                    // Claude saved it): start a fresh session next time. Not a fix attempt.
                    run.status = RunStatus::Failed;
                    run.error = Some("Saved Claude session was not found; a new session will be started".into());
                    task_state::return_to_queue(&mut task_now, false);
                    self.with_db(|c| {
                        let mut p = db::get_project(c, &pid).map_err(dbe)?.ok_or("project gone")?;
                        if role == Role::Builder { p.builder_session_id = None; } else { p.tester_session_id = None; }
                        db::update_project(c, &p).map_err(dbe)
                    })?;
                    event_text = Some(format!("{role_label} session for {} could not be resumed (it was never saved); starting a fresh session.", task.key));
                } else if let Some(err) = out.result.as_ref().and_then(|r| r.startup_error()) {
                    // Claude Code could not start this session at all. That is not the
                    // task's fault, so it is not counted as a fix attempt; block with
                    // the real reason instead of retrying in a tight loop.
                    run.status = RunStatus::Failed;
                    run.error = Some(format!("Claude Code could not start: {err}"));
                    task_state::set_status(&mut task_now, TaskStatus::Blocked)?;
                    task_now.blocked_reason = Some(format!("Claude Code could not start the {role_label} session: {err}. Fix the cause, then press Retry on the task."));
                    event_text = Some(format!("{role_label} could not start on {}: {err}", task.key));
                } else if role == Role::Builder {
                    let (outcome, handoff, summary) = worker::interpret_builder(out.result.as_ref(), out.exit_code, &out.stderr_tail);
                    run.handoff = handoff;
                    run.summary = Some(summary.clone());
                    run.status = if matches!(outcome, task_state::BuilderOutcome::Failed(_)) { RunStatus::Failed } else { RunStatus::Succeeded };
                    if let task_state::BuilderOutcome::Failed(e) = &outcome { run.error = Some(e.clone()); }
                    task_state::apply_builder_outcome(&mut task_now, &outcome, limits);
                    stale_others = !product_changes.is_empty();
                    event_text = Some(match &outcome {
                        task_state::BuilderOutcome::Handoff => format!("Builder finished {} and handed off for testing. {}", task.key, truncate(&summary, 600)),
                        task_state::BuilderOutcome::Blocked(r) => format!("Builder is blocked on {}: {}", task.key, truncate(r, 500)),
                        task_state::BuilderOutcome::Failed(e) => format!("Builder run on {} failed: {}", task.key, truncate(e, 400)),
                    });
                    review = !matches!(outcome, task_state::BuilderOutcome::Handoff);
                } else {
                    let (mut verdict, ev, report, summary) = worker::interpret_tester(out.result.as_ref(), out.exit_code, &out.stderr_tail, &out.tools, phase, &project.path);
                    if verdict == task_state::TesterVerdict::Pass && !product_changes.is_empty() {
                        verdict = task_state::TesterVerdict::Fail {
                            signature: "tester-edited-product".into(),
                            feedback: format!("The tester modified product files ({}), which is not allowed. Builder: review these changes and implement any needed product fixes properly.", product_changes.iter().take(8).cloned().collect::<Vec<_>>().join(", ")),
                        };
                    }
                    run.handoff = report;
                    run.summary = Some(summary.clone());
                    run.status = if matches!(verdict, task_state::TesterVerdict::Failed(_)) { RunStatus::Failed } else { RunStatus::Succeeded };
                    if let task_state::TesterVerdict::Failed(e) = &verdict { run.error = Some(e.clone()); }
                    task_state::apply_tester_verdict(&mut task_now, &verdict, limits);
                    evidence_rows = ev;
                    let checks = evidence_rows.len();
                    event_text = Some(match &verdict {
                        task_state::TesterVerdict::Pass => format!("Tester validated {}: passed ({checks} check(s)). {}", task.key, truncate(&summary, 400)),
                        task_state::TesterVerdict::TestsWritten => format!("Tester wrote test-first tests for {}; the builder is next. {}", task.key, truncate(&summary, 400)),
                        task_state::TesterVerdict::Fail { feedback, .. } => format!("Tester found failures in {}:\n{}", task.key, truncate(feedback, 900)),
                        task_state::TesterVerdict::SetupIssue(r) => format!("Test setup issue on {}: {}", task.key, truncate(r, 500)),
                        task_state::TesterVerdict::Blocked(r) => format!("Tester is blocked on {}: {}", task.key, truncate(r, 500)),
                        task_state::TesterVerdict::Failed(e) => format!("Tester run on {} did not produce usable results: {}", task.key, truncate(e, 400)),
                    });
                    review = matches!(verdict, task_state::TesterVerdict::Fail { .. } | task_state::TesterVerdict::SetupIssue(_) | task_state::TesterVerdict::Blocked(_));
                    if !product_changes.is_empty() {
                        self.activity(Some(&pid), "warn", &format!("Tester changed product files: {}", product_changes.iter().take(5).cloned().collect::<Vec<_>>().join(", ")));
                        stale_others = true;
                    }
                }
            }
        }

        // Apply a revision deferred while the worker was running.
        if let Some(rev) = task_now.pending_revision.take() {
            let before_criteria = task_now.acceptance_criteria.clone();
            actions::apply_revision(&mut task_now, &rev);
            if before_criteria != task_now.acceptance_criteria && task_now.status == TaskStatus::Passed {
                task_now.validation_stale = true;
                task_now.status = TaskStatus::AwaitingTesting;
            }
        }
        if let Some(d) = &out.result {
            if !d.permission_denials.is_empty() {
                let cmds: Vec<String> = d.permission_denials.iter().filter_map(|p| p.pointer("/tool_input/command").and_then(|c| c.as_str()).map(|c| truncate(c, 60))).collect();
                let note = format!("{} action(s) were denied by permissions{}", d.permission_denials.len(), if cmds.is_empty() { String::new() } else { format!(": {}", cmds.join(", ")) });
                let _ = self.with_db(|c| db::insert_run_event(c, run_id, "permission", &note, None).map_err(dbe));
                run.summary = Some(format!("{} ({note})", run.summary.clone().unwrap_or_default()));
            }
        }
        if run.summary.is_none() && !out.stderr_tail.trim().is_empty() && run.status != RunStatus::Succeeded {
            run.summary = Some(truncate(out.stderr_tail.trim(), 600));
        }

        let att_note = self.finish_run_attachments(run_id, &pid, &mut task_now);
        let fingerprint = run.fingerprint_after.clone();
        let prd_v = run.prd_version;
        let task_id = task.id.clone();
        self.with_db(|c| {
            let tx = c.unchecked_transaction().map_err(dbe)?;
            if let Some(n) = &att_note {
                db::insert_run_event(c, run_id, "attachments", n, None).map_err(dbe)?;
                let m = Message { id: new_id(), project_id: pid.clone(), role: "event".into(), content: n.clone(), actions: None, metrics: None, created_at: now() };
                db::insert_message(c, &m, None).map_err(dbe)?;
            }
            db::update_run(c, &run).map_err(dbe)?;
            db::update_task(c, &task_now).map_err(dbe)?;
            for e in &evidence_rows {
                db::insert_evidence(c, &Evidence {
                    id: new_id(), project_id: pid.clone(), task_id: Some(task_id.clone()), run_id: run_id.to_string(),
                    command: e.command.clone(), cwd: e.cwd.clone(), exit_code: e.exit_code, passed: e.passed, kind: e.kind.clone(),
                    output: e.output.clone(), artifacts: e.artifacts.clone(), observed: e.observed, prd_version: prd_v,
                    fingerprint: fingerprint.clone(), stale: false, created_at: now(),
                }).map_err(dbe)?;
            }
            if stale_others {
                db::mark_evidence_stale(c, &pid, Some(&task_id)).map_err(dbe)?;
                for mut t in db::list_tasks(c, &pid).map_err(dbe)? {
                    if t.id != task_id && t.status == TaskStatus::Passed && !t.validation_stale {
                        t.validation_stale = true;
                        db::update_task(c, &t).map_err(dbe)?;
                    }
                }
            }
            db::set_project_activity(c, &pid, None).map_err(dbe)?;
            tx.commit().map_err(dbe)
        })?;
        if let Some(t) = &event_text {
            self.post_event(&pid, t);
            self.activity(Some(&pid), if run.status == RunStatus::Succeeded { "info" } else { "warn" }, &truncate(t.lines().next().unwrap_or(""), 200));
        }
        self.changed(&pid);
        if review && settings.orchestrator_review && !shutting && run.status != RunStatus::UsageLimited {
            let hold = if task_now.status == TaskStatus::NeedsFixes { Some(task_now.id.clone()) } else { None };
            if let Some(h) = &hold {
                self.review_hold.lk().insert(h.clone());
            }
            let trigger = format!("Worker result: {}\n\nDecide the next step. For failures, call dispatch_builder for {} with precise fix instructions based on the evidence (the task already returned to the builder queue; your instructions are added). If it is unclear or keeps failing, use request_clarification or mark_blocked. Then tell the user briefly what happened. Do not add new features.", event_text.clone().unwrap_or_default(), task.key);
            self.spawn_turn(pid.clone(), TurnKind::Review, trigger, false, None, hold);
        }
        Ok(())
    }

    fn finish_setup_failure(&self, run: &mut Run, task: &Task, err: &str) -> Result<(), String> {
        run.status = RunStatus::Failed;
        run.error = Some(err.into());
        run.ended_at = Some(now());
        let pid = run.project_id.clone();
        self.with_db(|c| {
            db::update_run(c, run).map_err(dbe)?;
            let mut t = db::get_task(c, &task.id).map_err(dbe)?.unwrap();
            task_state::return_to_queue(&mut t, false);
            db::update_task(c, &t).map_err(dbe)?;
            db::set_project_state(c, &pid, ProjectState::Blocked, Some(&format!("Setup: {err}"))).map_err(dbe)
        })?;
        self.activity(Some(&pid), "error", &format!("Blocked: {err}"));
        self.changed(&pid);
        Ok(())
    }

    // ---------------- snapshots ----------------

    pub fn queue_status(&self) -> Value {
        let active = self.with_db(|c| db::active_runs(c).map_err(dbe)).unwrap_or_default();
        let s = self.settings();
        let waiting: Vec<Value> = self.waiting.lk().iter().map(|(p, w)| json!({ "project_id": p, "waiting": w })).collect();
        json!({
            "inference_active": *self.inference_active.lk(),
            "inference_waiting": self.inference_waiting.load(Ordering::SeqCst),
            "claude_active": active.iter().filter(|r| r.role != Role::Orchestrator).count(),
            "tester_active": active.iter().filter(|r| r.role == Role::Tester).count(),
            "limits": { "max_inference": s.max_inference, "max_claude_workers": s.max_claude_workers, "max_testers": s.max_testers, "playwright_workers": s.playwright_workers },
            "paused_all": self.paused_all.load(Ordering::SeqCst),
            "claude_hold": *self.claude_hold.lk(),
            "rate": *self.rate.lk(),
            "waiting": waiting,
        })
    }

    pub fn dashboard(&self) -> Result<Value, String> {
        let waiting = self.waiting.lk().clone();
        let inference_active = self.inference_active.lk().clone();
        let turns = self.turns_pending.lk().clone();
        let slots = self.with_db(|c| {
            let projects = db::list_projects(c).map_err(dbe)?;
            let active = db::active_runs(c).map_err(dbe)?;
            let mut slots: Vec<Value> = vec![Value::Null, Value::Null, Value::Null];
            for p in projects {
                let tasks = db::list_tasks(c, &p.id).map_err(dbe)?;
                let mut counts: HashMap<&str, usize> = HashMap::new();
                for t in &tasks {
                    *counts.entry(t.status.as_str()).or_default() += 1;
                }
                let run = active.iter().find(|r| r.project_id == p.id);
                let current = run.and_then(|r| r.task_id.as_ref()).and_then(|id| tasks.iter().find(|t| &t.id == id))
                    .or_else(|| tasks.iter().find(|t| matches!(t.status, TaskStatus::Queued | TaskStatus::NeedsFixes | TaskStatus::AwaitingTesting)));
                let recent = db::list_activity(c, Some(&p.id), 4).map_err(dbe)?;
                let questions = db::open_questions(c, &p.id).map_err(dbe)?.len();
                let prd_v = db::prd_version_number(c, &p.id).map_err(dbe)?;
                let w = waiting.iter().find(|(id, _)| id == &p.id).map(|(_, w)| w.clone());
                let live = tasks.iter().filter(|t| t.status != TaskStatus::Cancelled).count();
                let slot = p.slot as usize;
                slots[slot] = json!({
                    "project": p,
                    "counts": counts,
                    "total_tasks": live,
                    "passed_tasks": tasks.iter().filter(|t| t.status == TaskStatus::Passed).count(),
                    "current_task": current.map(|t| json!({ "key": t.key, "title": t.title, "status": t.status })),
                    "active_run": run.map(|r| json!({ "role": r.role, "activity": r.activity, "started_at": r.started_at, "task_id": r.task_id })),
                    "orchestrator_busy": inference_active.as_deref() == Some(p.id.as_str()),
                    "orchestrator_queued": turns.get(&p.id).copied().unwrap_or(0) > 0 && inference_active.as_deref() != Some(p.id.as_str()),
                    "open_questions": questions,
                    "prd_version": prd_v,
                    "waiting": w,
                    "recent": recent,
                });
            }
            Ok(slots)
        })?;
        Ok(json!({ "app_name": crate::config::APP_NAME, "slots": slots, "queue": self.queue_status(), "activity": self.with_db(|c| db::list_activity(c, None, 40).map_err(dbe))? }))
    }

    pub fn project_detail(&self, id: &str) -> Result<Value, String> {
        let busy = self.inference_active.lk().as_deref() == Some(id);
        let pending = self.turns_pending.lk().get(id).copied().unwrap_or(0);
        let waiting = self.waiting.lk().iter().find(|(p, _)| p == id).map(|(_, w)| w.clone());
        let streaming = self.streams.lk().get(id).map(|(mid, text)| json!({ "id": mid, "text": text }));
        let lead_vision = self.settings().model.as_ref().and_then(|m| self.vision_cache.lk().get(m).copied());
        let ws = {
            let path = self.with_db(|c| Ok(db::get_project(c, id).map_err(dbe)?.map(|p| p.path)))?.ok_or("project not found")?;
            workspace::inspect(&path)
        };
        self.with_db(|c| {
            let p = db::get_project(c, id).map_err(dbe)?.ok_or("project not found")?;
            Ok(json!({
                "project": p,
                "workspace": ws,
                "messages": db::list_messages(c, id, 300).map_err(dbe)?,
                "prd": db::current_prd(c, id).map_err(dbe)?,
                "prd_versions": db::list_prd_versions(c, id).map_err(dbe)?,
                "tasks": db::list_tasks(c, id).map_err(dbe)?,
                "runs": db::list_runs(c, id, 60).map_err(dbe)?,
                "evidence": db::list_evidence(c, id, 120).map_err(dbe)?,
                "questions": db::open_questions(c, id).map_err(dbe)?,
                "decisions": db::list_decisions(c, id).map_err(dbe)?,
                "activity": db::list_activity(c, Some(id), 80).map_err(dbe)?,
                "orchestrator_busy": busy,
                "orchestrator_pending": pending,
                "waiting": waiting,
                "streaming": streaming,
                "attachments": crate::attachments::list(c, id).map_err(dbe)?,
                "task_attachments": crate::attachments::project_links(c, id).map_err(dbe)?,
                "message_attachments": crate::attachments::message_links(c, id).map_err(dbe)?,
                "lead_vision": lead_vision,
            }))
        })
    }

    /// Whether the lead model accepts images (Ollama "vision" capability). Cached.
    pub(crate) async fn model_has_vision(&self, model: &str, settings: &Settings) -> bool {
        if let Some(v) = self.vision_cache.lk().get(model).copied() {
            return v;
        }
        if self.fixed_llm {
            return false;
        }
        match Ollama::new(&settings.ollama_url).show(model).await {
            Ok(d) => {
                let v = d.capabilities.iter().any(|c| c == "vision");
                self.vision_cache.lk().insert(model.to_string(), v);
                v
            }
            Err(_) => false,
        }
    }

    #[cfg(test)]
    pub fn set_model_vision(&self, model: &str, v: bool) {
        self.vision_cache.lk().insert(model.to_string(), v);
    }

    pub fn run_events(&self, run_id: &str, include_raw: bool) -> Result<Vec<RunEvent>, String> {
        self.with_db(|c| db::list_run_events(c, run_id, include_raw, 2000).map_err(dbe))
    }

    pub fn prd_version(&self, project_id: &str, version: i64) -> Result<Option<PrdVersion>, String> {
        self.with_db(|c| db::get_prd_version(c, project_id, version).map_err(dbe))
    }

    /// Export PRD and progress to a folder outside the repo by default.
    pub fn export_project(&self, project_id: &str, dest: Option<String>) -> Result<String, String> {
        let detail = self.project_detail(project_id)?;
        let p: Project = serde_json::from_value(detail["project"].clone()).map_err(|e| e.to_string())?;
        let tasks: Vec<Task> = serde_json::from_value(detail["tasks"].clone()).map_err(|e| e.to_string())?;
        let evidence: Vec<Evidence> = serde_json::from_value(detail["evidence"].clone()).map_err(|e| e.to_string())?;
        let dir = match dest {
            Some(d) => PathBuf::from(d),
            None => self.data_dir.join("exports").join(format!("{}-{}", p.name.replace(['/', ':'], "-"), chrono::Local::now().format("%Y%m%d-%H%M%S"))),
        };
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let prd = detail["prd"]["content"].as_str().unwrap_or("No PRD yet.");
        std::fs::write(dir.join("PRD.md"), prd).map_err(|e| e.to_string())?;
        let mut prog = format!("# {} progress\n\nState: {}\n{}\n\n{}\n\n## Tasks\n", p.name, p.state, context::deterministic_progress(&tasks), p.progress_summary);
        for t in &tasks {
            prog.push_str(&format!("\n### {} {} [{}]\n{}\n\nAcceptance criteria:\n{}\n", t.key, t.title, t.status, t.description, t.acceptance_criteria.iter().map(|a| format!("- {a}")).collect::<Vec<_>>().join("\n")));
        }
        prog.push_str("\n## Test evidence (latest first)\n");
        for e in evidence.iter().take(40) {
            prog.push_str(&format!("- {} `{}` exit={:?} {}{}{}\n", e.created_at, e.command, e.exit_code, if e.passed { "passed" } else { "failed" }, if e.observed { "" } else { " (not observed)" }, if e.stale { " (stale)" } else { "" }));
        }
        std::fs::write(dir.join("PROGRESS.md"), prog).map_err(|e| e.to_string())?;
        Ok(dir.display().to_string())
    }
}

/// Removes Bench's own bracketed context notes if the model echoes them, so
/// they can't pose as a record of reads that never happened.
pub(crate) fn strip_bench_notes(s: &str) -> String {
    let kept: Vec<&str> = s.lines().filter(|l| {
        let t = l.trim();
        !(t.starts_with('[') && t.ends_with(']') && (t.starts_with("[In this reply") || t.starts_with("[Attached with this message") || t.starts_with("[Note from Bench")))
    }).collect();
    kept.join("\n").trim().to_string()
}

pub mod attach;
pub mod progress;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod live;

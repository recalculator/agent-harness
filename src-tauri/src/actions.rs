//! Structured orchestrator actions.
//!
//! The local model can only change project state through these tools,
//! offered via Ollama's native tool-calling. Text in an ordinary reply (even
//! JSON that looks like an action) is never executed. Every call is parsed
//! against a fixed schema, validated against the project's current state, and
//! applied in a single transaction, or rejected with a message the model can
//! read and correct.

use crate::db;
use crate::model::*;
use crate::ollama::ToolCall;
use crate::task_state;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

pub const MAX_TASKS_PER_PROJECT: usize = 30;
pub const MAX_TASKS_PER_CALL: usize = 12;

/// What started this orchestrator turn. Review turns (after a worker run)
/// are restricted: they cannot start a project or invent new tasks, which
/// prevents the model from expanding scope on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnKind {
    User,
    Review,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PrdFields {
    pub product_goal: String,
    #[serde(default)]
    pub intended_users: Vec<String>,
    #[serde(default)]
    pub core_workflows: Vec<String>,
    #[serde(default)]
    pub functional_requirements: Vec<String>,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub non_goals: Vec<String>,
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
    #[serde(default)]
    pub open_questions: Vec<String>,
    #[serde(default)]
    pub definition_of_done: Vec<String>,
    #[serde(default)]
    pub change_note: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TaskSpec {
    #[serde(default)]
    pub key: Option<String>,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub priority: Option<i64>,
    #[serde(default)]
    pub test_first: Option<bool>,
    /// Attached reference files this task's requirements come from ("A2" or a file name).
    #[serde(default)]
    pub attachments: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    UpdatePrd(PrdFields),
    UpsertTasks(Vec<TaskSpec>),
    CancelTask { key: String, reason: String },
    StartBuilding { confirmation_quote: String },
    DispatchBuilder { key: String, instructions: String },
    DispatchTester { key: String, mode: TestPhase, focus: String },
    RequestClarification { question: String },
    MarkBlocked { reason: String, key: Option<String> },
    ProposeCompletion { summary: String },
    RecordDecision { kind: String, text: String },
    UpdateProgressSummary { summary: String },
    ReadAttachment { file: String, page: Option<i64>, start_line: Option<i64>, end_line: Option<i64> },
    SearchAttachments { query: String, file: Option<String> },
}

impl Action {
    pub fn name(&self) -> &'static str {
        match self {
            Action::UpdatePrd(_) => "update_prd",
            Action::UpsertTasks(_) => "upsert_tasks",
            Action::CancelTask { .. } => "cancel_task",
            Action::StartBuilding { .. } => "start_building",
            Action::DispatchBuilder { .. } => "dispatch_builder",
            Action::DispatchTester { .. } => "dispatch_tester",
            Action::RequestClarification { .. } => "request_clarification",
            Action::MarkBlocked { .. } => "mark_blocked",
            Action::ProposeCompletion { .. } => "propose_completion",
            Action::RecordDecision { .. } => "record_decision",
            Action::UpdateProgressSummary { .. } => "update_progress_summary",
            Action::ReadAttachment { .. } => "read_attachment",
            Action::SearchAttachments { .. } => "search_attachments",
        }
    }
}

fn tool(name: &str, desc: &str, params: Value) -> Value {
    json!({ "type": "function", "function": { "name": name, "description": desc, "parameters": params } })
}

fn str_list(desc: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": desc })
}

pub fn tool_schemas(turn: TurnKind) -> Vec<Value> {
    let mut v = vec![
        tool("update_prd", "Replace the product requirements document with a complete new version. Include everything still true from the current PRD.", json!({
            "type": "object",
            "properties": {
                "product_goal": { "type": "string" },
                "intended_users": str_list("Who uses it"),
                "core_workflows": str_list("Main user workflows"),
                "functional_requirements": str_list("What it must do"),
                "constraints": str_list("Technical or product constraints"),
                "non_goals": str_list("Explicitly out of scope"),
                "acceptance_criteria": str_list("Verifiable product-level criteria"),
                "open_questions": str_list("Unresolved questions for the user"),
                "definition_of_done": str_list("When the project is complete"),
                "change_note": { "type": "string", "description": "What changed and why" }
            },
            "required": ["product_goal", "functional_requirements", "acceptance_criteria", "definition_of_done"]
        })),
        tool("upsert_tasks", "Create tasks or update existing ones (match by key). Each task must be small, concrete, and testable.", json!({
            "type": "object",
            "properties": { "tasks": { "type": "array", "items": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Existing key to update (e.g. T2) or a new key like T5" },
                    "title": { "type": "string" },
                    "description": { "type": "string" },
                    "acceptance_criteria": str_list("Checks the tester will verify"),
                    "depends_on": str_list("Keys of tasks that must pass first"),
                    "priority": { "type": "integer", "description": "1 high, 2 normal, 3 low" },
                    "test_first": { "type": "boolean", "description": "Tester writes failing tests before the builder implements" },
                    "attachments": str_list("Attached reference files (e.g. A2 or the file name) whose requirements apply to this task; the builder and tester receive them")
                },
                "required": ["title", "acceptance_criteria"]
            }}},
            "required": ["tasks"]
        })),
        tool("cancel_task", "Cancel a task that is no longer needed.", json!({
            "type": "object", "properties": { "key": {"type":"string"}, "reason": {"type":"string"} }, "required": ["key", "reason"]
        })),
        tool("dispatch_builder", "Queue a task for the Claude builder, with specific guidance (e.g. how to fix tester feedback).", json!({
            "type": "object", "properties": { "key": {"type":"string"}, "instructions": {"type":"string"} }, "required": ["key", "instructions"]
        })),
        tool("dispatch_tester", "Queue a task for the Claude tester: mode test_first writes tests before implementation, validate checks finished work.", json!({
            "type": "object", "properties": { "key": {"type":"string"}, "mode": {"type":"string", "enum": ["test_first", "validate"]}, "focus": {"type":"string"} }, "required": ["key", "mode"]
        })),
        tool("request_clarification", "Record a question the user must answer before work can continue.", json!({
            "type": "object", "properties": { "question": {"type":"string"} }, "required": ["question"]
        })),
        tool("mark_blocked", "Mark a task (or the whole project if no key) as blocked and explain why.", json!({
            "type": "object", "properties": { "reason": {"type":"string"}, "key": {"type":"string"} }, "required": ["reason"]
        })),
        tool("propose_completion", "Declare the agreed scope complete. Only valid when every task has passed.", json!({
            "type": "object", "properties": { "summary": {"type":"string"} }, "required": ["summary"]
        })),
        tool("record_decision", "Save a decision or constraint the team must remember.", json!({
            "type": "object", "properties": { "kind": {"type":"string", "enum": ["decision", "constraint"]}, "text": {"type":"string"} }, "required": ["kind", "text"]
        })),
        tool("read_attachment", "Read part of a file the user attached (reference material), with line numbers. Give a page (PDF) or a line range; at most 200 lines per call.", json!({
            "type": "object", "properties": {
                "file": {"type":"string", "description": "A2, or the file name"},
                "page": {"type":"integer"}, "start_line": {"type":"integer"}, "end_line": {"type":"integer"}
            }, "required": ["file"]
        })),
        tool("search_attachments", "Search the user's attached files for words; returns matching lines with file, page and line numbers.", json!({
            "type": "object", "properties": { "query": {"type":"string"}, "file": {"type":"string", "description": "Optional: limit to one file"} }, "required": ["query"]
        })),
        tool("update_progress_summary", "Replace the short running summary of project progress (kept across restarts).", json!({
            "type": "object", "properties": { "summary": {"type":"string"} }, "required": ["summary"]
        })),
    ];
    if turn == TurnKind::User {
        v.push(tool("start_building", "Start implementation. Only call this when the user explicitly told you to start/proceed in their latest message.", json!({
            "type": "object",
            "properties": { "confirmation_quote": { "type": "string", "description": "The exact words from the user's latest message that ask you to start" } },
            "required": ["confirmation_quote"]
        })));
    }
    v
}

fn req_str(a: &Value, k: &str) -> Result<String, String> {
    match a.get(k) {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.trim().to_string()),
        Some(Value::String(_)) => Err(format!("`{k}` must not be empty")),
        Some(_) => Err(format!("`{k}` must be a string")),
        None => Err(format!("missing required `{k}`")),
    }
}

/// Small models sometimes send numbers as strings.
fn opt_int(a: &Value, k: &str) -> Option<i64> {
    match a.get(k) {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
}

fn opt_str(a: &Value, k: &str) -> Option<String> {
    a.get(k).and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Parse a raw tool call against the fixed schema. Unknown tools and
/// malformed arguments are errors, never guesses.
pub fn parse(call: &ToolCall) -> Result<Action, String> {
    let a = &call.arguments;
    if !a.is_object() {
        return Err(format!("arguments for {} must be a JSON object", call.name));
    }
    Ok(match call.name.as_str() {
        "update_prd" => {
            let f: PrdFields = serde_json::from_value(a.clone()).map_err(|e| format!("update_prd: {e}"))?;
            if f.product_goal.trim().is_empty() {
                return Err("update_prd: product_goal must not be empty".into());
            }
            Action::UpdatePrd(f)
        }
        "upsert_tasks" => {
            let tasks = a.get("tasks").ok_or("upsert_tasks: missing `tasks`")?;
            let specs: Vec<TaskSpec> = serde_json::from_value(tasks.clone()).map_err(|e| format!("upsert_tasks: {e}"))?;
            if specs.is_empty() {
                return Err("upsert_tasks: `tasks` is empty".into());
            }
            if specs.len() > MAX_TASKS_PER_CALL {
                return Err(format!("upsert_tasks: at most {MAX_TASKS_PER_CALL} tasks per call"));
            }
            Action::UpsertTasks(specs)
        }
        "cancel_task" => Action::CancelTask { key: req_str(a, "key")?, reason: req_str(a, "reason")? },
        "start_building" => Action::StartBuilding { confirmation_quote: req_str(a, "confirmation_quote")? },
        "dispatch_builder" => Action::DispatchBuilder { key: req_str(a, "key")?, instructions: req_str(a, "instructions")? },
        "dispatch_tester" => {
            let mode = match req_str(a, "mode")?.as_str() {
                "test_first" => TestPhase::TestFirst,
                "validate" => TestPhase::Validate,
                m => return Err(format!("dispatch_tester: unknown mode `{m}` (use test_first or validate)")),
            };
            Action::DispatchTester { key: req_str(a, "key")?, mode, focus: opt_str(a, "focus").unwrap_or_default() }
        }
        "request_clarification" => Action::RequestClarification { question: req_str(a, "question")? },
        "mark_blocked" => Action::MarkBlocked { reason: req_str(a, "reason")?, key: opt_str(a, "key") },
        "read_attachment" => Action::ReadAttachment {
            file: req_str(a, "file")?,
            page: opt_int(a, "page"),
            start_line: opt_int(a, "start_line"),
            end_line: opt_int(a, "end_line"),
        },
        "search_attachments" => Action::SearchAttachments { query: req_str(a, "query")?, file: opt_str(a, "file") },
        "propose_completion" => Action::ProposeCompletion { summary: req_str(a, "summary")? },
        "record_decision" => {
            let kind = req_str(a, "kind")?;
            if kind != "decision" && kind != "constraint" {
                return Err("record_decision: kind must be decision or constraint".into());
            }
            Action::RecordDecision { kind, text: req_str(a, "text")? }
        }
        "update_progress_summary" => {
            let s = req_str(a, "summary")?;
            if s.len() > 2000 {
                return Err("update_progress_summary: keep it under 2000 characters".into());
            }
            Action::UpdateProgressSummary { summary: s }
        }
        other => return Err(format!("unknown action `{other}`")),
    })
}

pub fn render_prd(f: &PrdFields) -> String {
    fn section(out: &mut String, title: &str, items: &[String]) {
        out.push_str(&format!("\n## {title}\n"));
        if items.is_empty() {
            out.push_str("_None yet._\n");
        } else {
            for i in items {
                out.push_str(&format!("- {}\n", i.trim()));
            }
        }
    }
    let mut s = format!("# Product Requirements\n\n## Product goal\n{}\n", f.product_goal.trim());
    section(&mut s, "Intended users", &f.intended_users);
    section(&mut s, "Core workflows", &f.core_workflows);
    section(&mut s, "Functional requirements", &f.functional_requirements);
    section(&mut s, "Constraints", &f.constraints);
    section(&mut s, "Non-goals", &f.non_goals);
    section(&mut s, "Acceptance criteria", &f.acceptance_criteria);
    section(&mut s, "Open questions", &f.open_questions);
    section(&mut s, "Definition of done", &f.definition_of_done);
    s
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Effects {
    pub prd_version: Option<i64>,
    pub tasks_changed: bool,
    pub project_state: Option<ProjectState>,
    pub wake_scheduler: bool,
}

pub struct ApplyCtx<'a> {
    pub conn: &'a Connection,
    pub project_id: &'a str,
    pub turn: TurnKind,
    pub latest_user_message: Option<&'a str>,
    /// Progress log for file reads in the reply being generated.
    pub reads: Option<&'a std::sync::Mutex<crate::attachments::ReadLog>>,
}

fn valid_key(k: &str) -> bool {
    let k = k.trim();
    (2..=6).contains(&k.len())
        && k.chars().next().map(|c| c.is_ascii_uppercase()).unwrap_or(false)
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Words that ask for implementation work to begin.
fn build_intent(quote: &str) -> bool {
    let q = format!(" {} ", quote.to_lowercase().replace(|c: char| !c.is_alphanumeric(), " "));
    [" start", " build", " begin", " implement", " kick off", " kick it off", " launch", " go ahead", " get started", " ship it", " make it so"].iter().any(|w| q.contains(w))
}

fn normalize_quote(s: &str) -> String {
    s.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(|c: char| c.is_ascii_punctuation() || c == '"').to_string()
}

fn find_task<'t>(tasks: &'t [Task], key: &str) -> Result<&'t Task, String> {
    let k = key.trim().to_uppercase();
    tasks.iter().find(|t| t.key.to_uppercase() == k).ok_or_else(|| {
        let keys: Vec<&str> = tasks.iter().map(|t| t.key.as_str()).collect();
        format!("no task `{key}` in this project (tasks: {})", if keys.is_empty() { "none".into() } else { keys.join(", ") })
    })
}

/// Validate and apply one action atomically. Returns a short result for the
/// model and UI, plus effects for the engine to act on.
pub fn apply(ctx: &ApplyCtx, action: &Action) -> Result<(String, Effects), String> {
    let tx = ctx.conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let r = apply_inner(ctx, action);
    match r {
        Ok(v) => {
            tx.commit().map_err(|e| e.to_string())?;
            Ok(v)
        }
        Err(e) => {
            let _ = tx.rollback();
            Err(e)
        }
    }
}

fn apply_inner(ctx: &ApplyCtx, action: &Action) -> Result<(String, Effects), String> {
    let c = ctx.conn;
    let dbe = |e: rusqlite::Error| e.to_string();
    let project = db::get_project(c, ctx.project_id).map_err(dbe)?.ok_or("project not found")?;
    let mut tasks = db::list_tasks(c, &project.id).map_err(dbe)?;
    let prd_v = db::prd_version_number(c, &project.id).map_err(dbe)?;
    let mut fx = Effects::default();
    let running = project.state == ProjectState::Running;

    let msg = match action {
        Action::UpdatePrd(f) => {
            let md = render_prd(f);
            let note = f.change_note.clone().unwrap_or_else(|| if prd_v == 0 { "Initial draft".into() } else { "Updated by orchestrator".into() });
            let v = db::insert_prd(c, &project.id, &md, "orchestrator", &note).map_err(dbe)?;
            fx.prd_version = Some(v);
            if v > 1 {
                format!("PRD saved as v{v}. If requirements changed, update affected tasks with upsert_tasks.")
            } else {
                format!("PRD saved as v{v}.")
            }
        }
        Action::UpsertTasks(specs) => {
            if prd_v == 0 {
                return Err("create the PRD with update_prd before adding tasks".into());
            }
            // Build the resulting key -> deps graph and validate it first.
            let mut graph: HashMap<String, Vec<String>> = tasks.iter().map(|t| {
                let deps = t.depends_on.iter().filter_map(|d| tasks.iter().find(|x| &x.id == d).map(|x| x.key.clone())).collect();
                (t.key.clone(), deps)
            }).collect();
            let mut next_num = tasks.iter().filter_map(|t| t.key.trim_start_matches(|c: char| !c.is_ascii_digit()).parse::<i64>().ok()).max().unwrap_or(0) + 1;
            let mut resolved: Vec<(String, &TaskSpec, bool)> = Vec::new();
            for s in specs {
                if s.title.trim().is_empty() {
                    return Err("every task needs a title".into());
                }
                if s.acceptance_criteria.iter().all(|a| a.trim().is_empty()) {
                    return Err(format!("task `{}` needs at least one acceptance criterion", s.title));
                }
                if let Some(p) = s.priority {
                    if !(1..=3).contains(&p) {
                        return Err(format!("task `{}`: priority must be 1, 2 or 3", s.title));
                    }
                }
                let key = match &s.key {
                    Some(k) if !k.trim().is_empty() => {
                        let k = k.trim().to_uppercase();
                        if !valid_key(&k) {
                            return Err(format!("`{k}` is not a valid task key (use forms like T3)"));
                        }
                        k
                    }
                    _ => loop {
                        let k = format!("T{next_num}");
                        next_num += 1;
                        if !graph.contains_key(&k) {
                            break k;
                        }
                    },
                };
                let exists = tasks.iter().any(|t| t.key == key);
                if !exists && ctx.turn == TurnKind::Review {
                    return Err(format!("cannot create new task `{key}` while reviewing worker results; only update existing tasks. New scope needs the user's request."));
                }
                if resolved.iter().any(|(k, _, _)| k == &key) {
                    return Err(format!("task key `{key}` appears twice in one call"));
                }
                graph.insert(key.clone(), s.depends_on.iter().map(|d| d.trim().to_uppercase()).collect());
                resolved.push((key, s, exists));
            }
            let new_count = resolved.iter().filter(|(_, _, e)| !e).count();
            if tasks.len() + new_count > MAX_TASKS_PER_PROJECT {
                return Err(format!("a project can have at most {MAX_TASKS_PER_PROJECT} tasks"));
            }
            task_state::validate_dependency_graph(&graph)?;

            let mut created = vec![];
            let mut updated = vec![];
            let mut deferred = vec![];
            // Insert new tasks first so dependency ids resolve.
            for (key, s, exists) in &resolved {
                if *exists {
                    continue;
                }
                let mut t = Task {
                    id: new_id(),
                    project_id: project.id.clone(),
                    key: key.clone(),
                    title: s.title.trim().into(),
                    description: s.description.trim().into(),
                    acceptance_criteria: s.acceptance_criteria.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect(),
                    status: TaskStatus::Draft,
                    resume_status: None,
                    priority: s.priority.unwrap_or(2),
                    depends_on: vec![],
                    test_first: s.test_first.unwrap_or(false),
                    test_phase: if s.test_first.unwrap_or(false) { TestPhase::TestFirst } else { TestPhase::Validate },
                    prd_version: prd_v,
                    attempts: 0,
                    identical_failures: 0,
                    last_failure_sig: None,
                    notes: String::new(),
                    feedback: String::new(),
                    blocked_reason: None,
                    validation_stale: false,
                    pending_revision: None,
                    interrupted: false,
                    created_at: now(),
                    updated_at: now(),
                };
                if running {
                    t.status = task_state::initial_work_status(&t);
                }
                db::insert_task(c, &t).map_err(dbe)?;
                tasks.push(t);
                created.push(key.clone());
            }
            let id_of = |k: &str, tasks: &[Task]| tasks.iter().find(|t| t.key == k).map(|t| t.id.clone());
            for (key, s, exists) in &resolved {
                let deps: Vec<String> = s.depends_on.iter().filter_map(|d| id_of(&d.trim().to_uppercase(), &tasks)).collect();
                let idx = tasks.iter().position(|t| &t.key == key).unwrap();
                let t = &mut tasks[idx];
                if !*exists {
                    t.depends_on = deps;
                    db::update_task(c, t).map_err(dbe)?;
                    continue;
                }
                if t.status == TaskStatus::Cancelled {
                    return Err(format!("task `{key}` is cancelled; create a new task instead"));
                }
                let new_criteria: Vec<String> = s.acceptance_criteria.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
                let revision = json!({
                    "title": s.title.trim(), "description": s.description.trim(),
                    "acceptance_criteria": new_criteria, "depends_on": deps,
                    "priority": s.priority.unwrap_or(t.priority), "prd_version": prd_v,
                });
                if task_state::is_active(t.status) {
                    // Do not change instructions under a running worker; apply when it finishes.
                    t.pending_revision = Some(revision);
                    db::update_task(c, t).map_err(dbe)?;
                    deferred.push(key.clone());
                    continue;
                }
                let criteria_changed = t.acceptance_criteria != new_criteria;
                apply_revision(t, &revision);
                if criteria_changed && t.status == TaskStatus::Passed {
                    t.validation_stale = true;
                    if running {
                        t.status = TaskStatus::AwaitingTesting;
                        t.test_phase = TestPhase::Validate;
                    }
                }
                db::update_task(c, t).map_err(dbe)?;
                updated.push(key.clone());
            }
            // Link reference files: those named in `attachments`, plus any whose
            // name or ref (A2) appears in the task text.
            let active = crate::attachments::list_active(c, &project.id).map_err(dbe)?;
            let mut link_notes = vec![];
            for (key, s, _) in &resolved {
                let Some(t) = tasks.iter().find(|t| &t.key == key) else { continue };
                let mut ids: Vec<(String, String)> = vec![];
                for want in &s.attachments {
                    match crate::attachments::resolve(c, &project.id, want).map_err(dbe)? {
                        Some(a) if a.active() => ids.push((a.id.clone(), a.label())),
                        _ => link_notes.push(format!("{key}: no attached file matches `{want}`")),
                    }
                }
                let hay = format!("{} {} {}", t.title, t.description, t.acceptance_criteria.join(" ")).to_lowercase();
                for a in &active {
                    let label = a.label().to_lowercase();
                    let mentions_label = hay.split(|ch: char| !ch.is_ascii_alphanumeric()).any(|w| w == label);
                    if hay.contains(&a.name.to_lowercase()) || mentions_label {
                        ids.push((a.id.clone(), a.label()));
                    }
                }
                ids.sort();
                ids.dedup();
                for (id, _) in &ids {
                    crate::attachments::link_task(c, &t.id, id).map_err(dbe)?;
                }
                if !ids.is_empty() {
                    link_notes.push(format!("{key} linked to {}", ids.iter().map(|(_, l)| l.clone()).collect::<Vec<_>>().join(", ")));
                }
            }
            fx.tasks_changed = true;
            fx.wake_scheduler = running;
            let mut parts = vec![];
            if !created.is_empty() { parts.push(format!("created {}", created.join(", "))); }
            if !updated.is_empty() { parts.push(format!("updated {}", updated.join(", "))); }
            if !deferred.is_empty() { parts.push(format!("{} in progress; changes will apply when the current run ends", deferred.join(", "))); }
            if !link_notes.is_empty() { parts.push(link_notes.join("; ")); }
            format!("Tasks {}.", parts.join("; "))
        }
        Action::CancelTask { key, reason } => {
            let t = find_task(&tasks, key)?.clone();
            if task_state::is_active(t.status) {
                return Err(format!("task {} is in progress; ask the user to stop the current run first", t.key));
            }
            let mut t = t;
            task_state::set_status(&mut t, TaskStatus::Cancelled)?;
            t.notes = format!("{}\nCancelled: {reason}", t.notes).trim().to_string();
            db::update_task(c, &t).map_err(dbe)?;
            fx.tasks_changed = true;
            format!("Task {} cancelled.", t.key)
        }
        Action::StartBuilding { confirmation_quote } => {
            if ctx.turn != TurnKind::User {
                return Err("start_building is only allowed in response to the user".into());
            }
            let latest = ctx.latest_user_message.unwrap_or("");
            let q = normalize_quote(confirmation_quote);
            if q.len() < 2 || !normalize_quote(latest).contains(&q) {
                return Err("the user has not explicitly asked to start in their latest message. Ask them to confirm, or they can click Start building.".into());
            }
            // The quote must ask for building, not just for the reply to go on
            // ("keep going" / "continue" are about the conversation).
            if !build_intent(&q) {
                return Err(format!("\"{confirmation_quote}\" does not ask to start building (it reads as asking you to continue your reply). Answer the user; if you think it's time to build, ask them to confirm, or they can click Start building."));
            }
            start_project(c, &project.id)?;
            fx.project_state = Some(ProjectState::Running);
            fx.tasks_changed = true;
            fx.wake_scheduler = true;
            "Implementation started. Ready tasks are queued for the builder/tester.".into()
        }
        Action::DispatchBuilder { key, instructions } => {
            let mut t = find_task(&tasks, key)?.clone();
            match t.status {
                TaskStatus::Building | TaskStatus::Testing => return Err(format!("task {} is already in progress; not dispatching again", t.key)),
                TaskStatus::Passed => return Err(format!("task {} already passed; update its acceptance criteria if requirements changed", t.key)),
                TaskStatus::Cancelled => return Err(format!("task {} is cancelled", t.key)),
                TaskStatus::Blocked if ctx.turn == TurnKind::Review => return Err(format!("task {} is blocked and needs the user's input before retrying", t.key)),
                _ => {}
            }
            t.notes = crate::claude::stream::truncate(instructions, 3000);
            let target = if t.feedback.is_empty() { TaskStatus::Queued } else { TaskStatus::NeedsFixes };
            if t.status == TaskStatus::Draft && !running {
                db::update_task(c, &t).map_err(dbe)?;
                fx.tasks_changed = true;
                return Ok((format!("Saved builder guidance for {}. Work begins when the user starts the project.", t.key), fx));
            }
            if t.status == TaskStatus::Paused {
                t.resume_status = Some(target);
            } else {
                task_state::set_status(&mut t, target)?;
            }
            if t.status == TaskStatus::Blocked {
                t.attempts = 0;
                t.identical_failures = 0;
            }
            db::update_task(c, &t).map_err(dbe)?;
            fx.tasks_changed = true;
            fx.wake_scheduler = true;
            format!("Task {} queued for the builder.", t.key)
        }
        Action::DispatchTester { key, mode, focus } => {
            let mut t = find_task(&tasks, key)?.clone();
            if task_state::is_active(t.status) {
                return Err(format!("task {} is already in progress; not dispatching again", t.key));
            }
            if t.status == TaskStatus::Cancelled {
                return Err(format!("task {} is cancelled", t.key));
            }
            if *mode == TestPhase::TestFirst && !(matches!(t.status, TaskStatus::Draft | TaskStatus::Queued) && t.attempts == 0) {
                return Err(format!("task {} has already been worked on; use mode validate", t.key));
            }
            if *mode == TestPhase::Validate && matches!(t.status, TaskStatus::Draft | TaskStatus::Queued) && t.attempts == 0 && !t.test_first {
                return Err(format!("task {} has not been built yet; dispatch the builder first or use test_first", t.key));
            }
            t.test_phase = *mode;
            if !focus.is_empty() {
                t.notes = format!("Tester focus: {}", crate::claude::stream::truncate(focus, 1500));
            }
            if t.status == TaskStatus::Draft && !running {
                t.test_first = *mode == TestPhase::TestFirst;
                db::update_task(c, &t).map_err(dbe)?;
                fx.tasks_changed = true;
                return Ok((format!("Task {} will start with the tester when the project starts.", t.key), fx));
            }
            if t.status == TaskStatus::Paused {
                t.resume_status = Some(TaskStatus::AwaitingTesting);
            } else {
                task_state::set_status(&mut t, TaskStatus::AwaitingTesting)?;
            }
            db::update_task(c, &t).map_err(dbe)?;
            fx.tasks_changed = true;
            fx.wake_scheduler = true;
            format!("Task {} queued for the tester ({}).", t.key, mode)
        }
        Action::RequestClarification { question } => {
            db::insert_question(c, &project.id, question).map_err(dbe)?;
            "Question recorded; it is shown to the user.".into()
        }
        Action::MarkBlocked { reason, key } => match key {
            Some(k) => {
                let mut t = find_task(&tasks, k)?.clone();
                if task_state::is_active(t.status) {
                    return Err(format!("task {} is in progress; it cannot be blocked until the run ends", t.key));
                }
                task_state::set_status(&mut t, TaskStatus::Blocked)?;
                t.blocked_reason = Some(reason.clone());
                db::update_task(c, &t).map_err(dbe)?;
                fx.tasks_changed = true;
                format!("Task {} marked blocked.", t.key)
            }
            None => {
                db::set_project_state(c, &project.id, ProjectState::Blocked, Some(reason)).map_err(dbe)?;
                fx.project_state = Some(ProjectState::Blocked);
                "Project marked blocked.".into()
            }
        },
        Action::ProposeCompletion { summary } => {
            let live: Vec<&Task> = tasks.iter().filter(|t| t.status != TaskStatus::Cancelled).collect();
            if live.is_empty() {
                return Err("there are no tasks; nothing has been built yet".into());
            }
            let unfinished: Vec<String> = live.iter().filter(|t| t.status != TaskStatus::Passed || t.validation_stale).map(|t| format!("{} ({}{})", t.key, t.status, if t.validation_stale { ", validation stale" } else { "" })).collect();
            if !unfinished.is_empty() {
                return Err(format!("not complete: {}", unfinished.join(", ")));
            }
            let mut p = project.clone();
            p.state = ProjectState::Finished;
            p.blocked_reason = None;
            p.progress_summary = crate::claude::stream::truncate(summary, 2000);
            db::update_project(c, &p).map_err(dbe)?;
            fx.project_state = Some(ProjectState::Finished);
            "Project marked finished.".into()
        }
        Action::RecordDecision { kind, text } => {
            db::insert_decision(c, &project.id, kind, text).map_err(dbe)?;
            format!("{kind} recorded.")
        }
        Action::UpdateProgressSummary { summary } => {
            let mut p = project.clone();
            p.progress_summary = summary.clone();
            db::update_project(c, &p).map_err(dbe)?;
            "Progress summary saved.".into()
        }
        Action::ReadAttachment { file, page, start_line, end_line } => {
            let mut g = ctx.reads.map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
            crate::attachments::tool_read_tracked(c, &project.id, file, *page, *start_line, *end_line, g.as_deref_mut())?
        }
        Action::SearchAttachments { query, file } => {
            let mut g = ctx.reads.map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
            crate::attachments::tool_search_tracked(c, &project.id, query, file.as_deref(), g.as_deref_mut())?
        }
    };
    Ok((msg, fx))
}

pub fn apply_revision(t: &mut Task, rev: &Value) {
    if let Some(s) = rev.get("title").and_then(|v| v.as_str()) { if !s.is_empty() { t.title = s.into(); } }
    if let Some(s) = rev.get("description").and_then(|v| v.as_str()) { t.description = s.into(); }
    if let Some(a) = rev.get("acceptance_criteria").and_then(|v| v.as_array()) {
        let list: Vec<String> = a.iter().filter_map(|x| x.as_str().map(String::from)).collect();
        if !list.is_empty() { t.acceptance_criteria = list; }
    }
    if let Some(a) = rev.get("depends_on").and_then(|v| v.as_array()) {
        t.depends_on = a.iter().filter_map(|x| x.as_str().map(String::from)).collect();
    }
    if let Some(p) = rev.get("priority").and_then(|v| v.as_i64()) { t.priority = p; }
    if let Some(v) = rev.get("prd_version").and_then(|v| v.as_i64()) { t.prd_version = v; }
}

/// Explicit start (button or confirmed chat request). Idempotent.
pub fn start_project(c: &Connection, project_id: &str) -> Result<usize, String> {
    let dbe = |e: rusqlite::Error| e.to_string();
    let mut p = db::get_project(c, project_id).map_err(dbe)?.ok_or("project not found")?;
    if db::prd_version_number(c, project_id).map_err(dbe)? == 0 {
        return Err("there is no PRD yet; describe the product to the orchestrator first".into());
    }
    let tasks = db::list_tasks(c, project_id).map_err(dbe)?;
    // A passed task whose requirements changed (validation stale) is work too:
    // it goes back to the tester for re-validation.
    let restale = |t: &Task| t.status == TaskStatus::Passed && t.validation_stale;
    let workable = tasks.iter().filter(|t| !task_state::is_terminal(t.status) || restale(t)).count();
    if workable == 0 {
        return Err("there are no open tasks to work on".into());
    }
    let mut moved = 0;
    for mut t in tasks {
        let target = match t.status {
            TaskStatus::Draft => Some(task_state::initial_work_status(&t)),
            TaskStatus::Passed if t.validation_stale => {
                t.test_phase = TestPhase::Validate;
                Some(TaskStatus::AwaitingTesting)
            }
            TaskStatus::Paused => { task_state::unpause(&mut t); None }
            _ => None,
        };
        if let Some(s) = target {
            task_state::set_status(&mut t, s)?;
        }
        db::update_task(c, &t).map_err(dbe)?;
        moved += 1;
    }
    p.state = ProjectState::Running;
    p.blocked_reason = None;
    p.iteration_count = 0;
    db::update_project(c, &p).map_err(dbe)?;
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String) {
        let c = db::open_memory().unwrap();
        let p = Project {
            id: new_id(), slot: 0, name: "A".into(), path: "/tmp/a".into(), state: ProjectState::Idle,
            blocked_reason: None, instructions: String::new(), progress_summary: String::new(),
            builder_session_id: None, tester_session_id: None, allowed_commands: vec![], iteration_count: 0,
            last_dispatch_at: None, current_activity: None, created_at: now(),
        };
        db::insert_project(&c, &p).unwrap();
        (c, p.id)
    }

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall { name: name.into(), arguments: args }
    }

    fn run(c: &Connection, pid: &str, turn: TurnKind, user: Option<&str>, name: &str, args: Value) -> Result<(String, Effects), String> {
        let a = parse(&call(name, args))?;
        apply(&ApplyCtx { conn: c, project_id: pid, turn, latest_user_message: user, reads: None }, &a)
    }

    fn prd() -> Value {
        json!({"product_goal":"Track todos","functional_requirements":["add todo"],"acceptance_criteria":["can add"],"definition_of_done":["tests pass"]})
    }

    #[test]
    fn schema_rejects_malformed_calls() {
        assert!(parse(&call("update_prd", json!({"functional_requirements": []}))).unwrap_err().contains("product_goal"));
        assert!(parse(&call("update_prd", json!({"product_goal":"x","bogus":1}))).is_err(), "unknown fields rejected");
        assert!(parse(&call("dispatch_tester", json!({"key":"T1","mode":"yolo"}))).is_err());
        assert!(parse(&call("launch_missiles", json!({}))).unwrap_err().contains("unknown action"));
        assert!(parse(&call("upsert_tasks", json!("not an object"))).is_err());
        assert!(parse(&call("dispatch_builder", json!({"key":"T1","instructions":""}))).is_err());
    }

    #[test]
    fn prd_render_has_all_sections_and_versions() {
        let (c, pid) = setup();
        let (_, fx) = run(&c, &pid, TurnKind::User, None, "update_prd", prd()).unwrap();
        assert_eq!(fx.prd_version, Some(1));
        let md = db::current_prd(&c, &pid).unwrap().unwrap().content;
        for s in ["Product goal", "Intended users", "Core workflows", "Functional requirements", "Constraints", "Non-goals", "Acceptance criteria", "Open questions", "Definition of done"] {
            assert!(md.contains(s), "missing {s}");
        }
        let (_, fx) = run(&c, &pid, TurnKind::User, None, "update_prd", prd()).unwrap();
        assert_eq!(fx.prd_version, Some(2));
    }

    #[test]
    fn tasks_require_prd_and_valid_deps() {
        let (c, pid) = setup();
        let t = json!({"tasks":[{"title":"A","acceptance_criteria":["x"]}]});
        assert!(run(&c, &pid, TurnKind::User, None, "upsert_tasks", t.clone()).unwrap_err().contains("PRD"));
        run(&c, &pid, TurnKind::User, None, "update_prd", prd()).unwrap();
        let cyc = json!({"tasks":[{"key":"T1","title":"A","acceptance_criteria":["x"],"depends_on":["T2"]},{"key":"T2","title":"B","acceptance_criteria":["y"],"depends_on":["T1"]}]});
        assert!(run(&c, &pid, TurnKind::User, None, "upsert_tasks", cyc).unwrap_err().contains("cycle"));
        assert!(db::list_tasks(&c, &pid).unwrap().is_empty(), "rejected call wrote nothing");
        let no_criteria = json!({"tasks":[{"title":"A","acceptance_criteria":[]}]});
        assert!(run(&c, &pid, TurnKind::User, None, "upsert_tasks", no_criteria).is_err());
        let ok = json!({"tasks":[{"key":"T1","title":"A","acceptance_criteria":["x"]},{"key":"T2","title":"B","acceptance_criteria":["y"],"depends_on":["T1"]}]});
        run(&c, &pid, TurnKind::User, None, "upsert_tasks", ok).unwrap();
        let tasks = db::list_tasks(&c, &pid).unwrap();
        assert_eq!(tasks.len(), 2);
        let t2 = tasks.iter().find(|t| t.key == "T2").unwrap();
        let t1 = tasks.iter().find(|t| t.key == "T1").unwrap();
        assert_eq!(t2.depends_on, vec![t1.id.clone()]);
        assert!(tasks.iter().all(|t| t.status == TaskStatus::Draft), "not started until user says so");
    }

    #[test]
    fn review_turn_cannot_add_scope_or_start() {
        let (c, pid) = setup();
        run(&c, &pid, TurnKind::User, None, "update_prd", prd()).unwrap();
        run(&c, &pid, TurnKind::User, None, "upsert_tasks", json!({"tasks":[{"key":"T1","title":"A","acceptance_criteria":["x"]}]})).unwrap();
        let err = run(&c, &pid, TurnKind::Review, None, "upsert_tasks", json!({"tasks":[{"title":"Shiny extra","acceptance_criteria":["x"]}]})).unwrap_err();
        assert!(err.contains("cannot create new task"));
        assert!(!tool_schemas(TurnKind::Review).iter().any(|t| t["function"]["name"] == "start_building"));
    }

    #[test]
    fn start_requires_explicit_user_words() {
        let (c, pid) = setup();
        run(&c, &pid, TurnKind::User, None, "update_prd", prd()).unwrap();
        run(&c, &pid, TurnKind::User, None, "upsert_tasks", json!({"tasks":[{"key":"T1","title":"A","acceptance_criteria":["x"]}]})).unwrap();
        let e = run(&c, &pid, TurnKind::User, Some("what do you think of the plan?"), "start_building", json!({"confirmation_quote":"go ahead"})).unwrap_err();
        assert!(e.contains("not explicitly asked"));
        assert_eq!(db::get_project(&c, &pid).unwrap().unwrap().state, ProjectState::Idle);
        // A request to continue the reply is not a request to build.
        let e = run(&c, &pid, TurnKind::User, Some("Okay, can you keep going?"), "start_building", json!({"confirmation_quote":"Okay, can you keep going?"})).unwrap_err();
        assert!(e.contains("does not ask to start building"), "{e}");
        let e = run(&c, &pid, TurnKind::User, Some("continue"), "start_building", json!({"confirmation_quote":"continue"})).unwrap_err();
        assert!(e.contains("does not ask to start building"), "{e}");
        let (_, fx) = run(&c, &pid, TurnKind::User, Some("Looks good. Go ahead and start building!"), "start_building", json!({"confirmation_quote":"go ahead and start building"})).unwrap();
        assert_eq!(fx.project_state, Some(ProjectState::Running));
        assert_eq!(db::list_tasks(&c, &pid).unwrap()[0].status, TaskStatus::Queued);
    }

    #[test]
    fn repeated_dispatch_of_in_progress_task_rejected() {
        let (c, pid) = setup();
        run(&c, &pid, TurnKind::User, None, "update_prd", prd()).unwrap();
        run(&c, &pid, TurnKind::User, None, "upsert_tasks", json!({"tasks":[{"key":"T1","title":"A","acceptance_criteria":["x"]}]})).unwrap();
        start_project(&c, &pid).unwrap();
        let mut t = db::list_tasks(&c, &pid).unwrap().remove(0);
        t.status = TaskStatus::Building;
        db::update_task(&c, &t).unwrap();
        let e = run(&c, &pid, TurnKind::Review, None, "dispatch_builder", json!({"key":"T1","instructions":"again"})).unwrap_err();
        assert!(e.contains("already in progress"));
        let e = run(&c, &pid, TurnKind::Review, None, "dispatch_tester", json!({"key":"T1","mode":"validate"})).unwrap_err();
        assert!(e.contains("already in progress"));
    }

    #[test]
    fn edits_to_in_progress_task_are_deferred() {
        let (c, pid) = setup();
        run(&c, &pid, TurnKind::User, None, "update_prd", prd()).unwrap();
        run(&c, &pid, TurnKind::User, None, "upsert_tasks", json!({"tasks":[{"key":"T1","title":"A","acceptance_criteria":["x"]}]})).unwrap();
        start_project(&c, &pid).unwrap();
        let mut t = db::list_tasks(&c, &pid).unwrap().remove(0);
        t.status = TaskStatus::Building;
        db::update_task(&c, &t).unwrap();
        let (msg, _) = run(&c, &pid, TurnKind::User, None, "upsert_tasks", json!({"tasks":[{"key":"T1","title":"A2","acceptance_criteria":["x","y"]}]})).unwrap();
        assert!(msg.contains("in progress"));
        let t = db::list_tasks(&c, &pid).unwrap().remove(0);
        assert_eq!(t.title, "A", "running worker's instructions unchanged");
        assert!(t.pending_revision.is_some());
    }

    #[test]
    fn changed_criteria_on_passed_task_marks_stale() {
        let (c, pid) = setup();
        run(&c, &pid, TurnKind::User, None, "update_prd", prd()).unwrap();
        run(&c, &pid, TurnKind::User, None, "upsert_tasks", json!({"tasks":[{"key":"T1","title":"A","acceptance_criteria":["x"]}]})).unwrap();
        start_project(&c, &pid).unwrap();
        let mut t = db::list_tasks(&c, &pid).unwrap().remove(0);
        t.status = TaskStatus::Passed;
        db::update_task(&c, &t).unwrap();
        run(&c, &pid, TurnKind::User, None, "upsert_tasks", json!({"tasks":[{"key":"T1","title":"A","acceptance_criteria":["x","dark mode"]}]})).unwrap();
        let t = db::list_tasks(&c, &pid).unwrap().remove(0);
        assert!(t.validation_stale);
        assert_eq!(t.status, TaskStatus::AwaitingTesting, "re-validation queued while running");
    }

    #[test]
    fn completion_requires_all_passed() {
        let (c, pid) = setup();
        run(&c, &pid, TurnKind::User, None, "update_prd", prd()).unwrap();
        assert!(run(&c, &pid, TurnKind::Review, None, "propose_completion", json!({"summary":"done"})).is_err());
        run(&c, &pid, TurnKind::User, None, "upsert_tasks", json!({"tasks":[{"key":"T1","title":"A","acceptance_criteria":["x"]}]})).unwrap();
        assert!(run(&c, &pid, TurnKind::Review, None, "propose_completion", json!({"summary":"done"})).unwrap_err().contains("T1"));
        let mut t = db::list_tasks(&c, &pid).unwrap().remove(0);
        t.status = TaskStatus::Passed;
        db::update_task(&c, &t).unwrap();
        let (_, fx) = run(&c, &pid, TurnKind::Review, None, "propose_completion", json!({"summary":"done"})).unwrap();
        assert_eq!(fx.project_state, Some(ProjectState::Finished));
    }

    #[test]
    fn actions_are_scoped_to_their_project() {
        let (c, pid_a) = setup();
        let pb = Project { id: new_id(), slot: 1, path: "/tmp/b".into(), ..db::get_project(&c, &pid_a).unwrap().unwrap() };
        db::insert_project(&c, &pb).unwrap();
        run(&c, &pid_a, TurnKind::User, None, "update_prd", prd()).unwrap();
        run(&c, &pid_a, TurnKind::User, None, "upsert_tasks", json!({"tasks":[{"key":"T1","title":"A","acceptance_criteria":["x"]}]})).unwrap();
        // Project B cannot touch A's task even with the same key.
        let e = run(&c, &pb.id, TurnKind::User, None, "cancel_task", json!({"key":"T1","reason":"x"})).unwrap_err();
        assert!(e.contains("no task"));
        assert_eq!(db::list_tasks(&c, &pid_a).unwrap()[0].status, TaskStatus::Draft);
    }
}

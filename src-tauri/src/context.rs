//! Builds the bounded prompt for one project's orchestrator turn.
//! Only data belonging to that project is read. The budget is derived from
//! the configured num_ctx (not the model's advertised maximum).

use crate::config::APP_NAME;
use crate::db;
use crate::model::*;
use crate::ollama::ChatMsg;
use rusqlite::Connection;

pub fn est_tokens(s: &str) -> usize {
    s.len() / 3 + 1
}

fn clip(s: &str, max_tokens: usize) -> String {
    crate::claude::stream::truncate(s, max_tokens * 3)
}

pub const ORCHESTRATOR_BASE: &str = r#"You are the project lead for one software project inside {APP}. You talk with the user (the product owner) and coordinate two Claude Code workers: a builder who implements code and a tester who writes and runs tests.

How to work:
- Talk naturally and briefly. Understand the user's idea; ask at most a few focused questions when something important is genuinely unclear. Otherwise make reasonable assumptions and state them.
- Keep the PRD current with the update_prd tool. Break it into small, concrete, testable tasks with upsert_tasks (each with acceptance criteria and dependencies). Prefer 3-8 tasks for a small product.
- Never claim you assigned, built, or tested something unless a tool call did it. Actions only happen through tools. Do not write tool calls as JSON in your reply text.
- Implementation starts only when the user explicitly asks (or clicks Start building). If they ask you to start, call start_building quoting their words.
- Your reply must match the tool results you got this turn. If start_building succeeded, say that building has started; do not ask the user to start again. Do not repeat a dispatch for a task that is already in progress.
- After a worker run, read the result. Failures go back to the builder through dispatch_builder with precise fix guidance. Use dispatch_tester with mode test_first when tests should be written before implementation.
- Stay within the agreed scope. Do not invent new features after the scope is done; call propose_completion when every task has passed.
- If requirements are unclear or work keeps failing, use request_clarification or mark_blocked and tell the user what you need.
- Record important decisions and constraints with record_decision. Keep update_progress_summary short and current.
- Your replies may use Markdown. Do not output HTML."#;

pub struct ContextInput<'a> {
    pub project: &'a Project,
    pub workspace_summary: &'a str,
    pub settings: &'a Settings,
    /// The new user message or event text that triggered this turn.
    pub trigger: &'a str,
    /// Whether the trigger is already stored in history (user messages are).
    pub trigger_in_history: bool,
}

pub fn task_table(tasks: &[Task]) -> String {
    if tasks.is_empty() {
        return "No tasks yet.".into();
    }
    let key_of = |id: &str| tasks.iter().find(|t| t.id == id).map(|t| t.key.clone()).unwrap_or_else(|| "?".into());
    tasks
        .iter()
        .map(|t| {
            let deps: Vec<String> = t.depends_on.iter().map(|d| key_of(d)).collect();
            let mut line = format!("- {} [{}] P{} {}", t.key, t.status, t.priority, t.title);
            if !deps.is_empty() {
                line.push_str(&format!(" (after {})", deps.join(", ")));
            }
            if t.attempts > 0 {
                line.push_str(&format!(" attempts={}", t.attempts));
            }
            if t.validation_stale {
                line.push_str(" validation-stale");
            }
            if let Some(r) = &t.blocked_reason {
                line.push_str(&format!(" blocked: {}", crate::claude::stream::truncate(r, 120)));
            }
            if !t.acceptance_criteria.is_empty() {
                line.push_str(&format!("\n    criteria: {}", crate::claude::stream::truncate(&t.acceptance_criteria.join("; "), 300)));
            }
            if !t.feedback.is_empty() && matches!(t.status, TaskStatus::NeedsFixes | TaskStatus::Blocked) {
                line.push_str(&format!("\n    latest tester feedback: {}", crate::claude::stream::truncate(&t.feedback, 400)));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn deterministic_progress(tasks: &[Task]) -> String {
    let live: Vec<&Task> = tasks.iter().filter(|t| t.status != TaskStatus::Cancelled).collect();
    let passed = live.iter().filter(|t| t.status == TaskStatus::Passed).count();
    let blocked = live.iter().filter(|t| t.status == TaskStatus::Blocked).count();
    format!("{passed}/{} tasks passed{}", live.len(), if blocked > 0 { format!(", {blocked} blocked") } else { String::new() })
}

/// Assemble messages within budget: system + project state + history + trigger.
pub fn build(conn: &Connection, input: &ContextInput) -> Result<Vec<ChatMsg>, String> {
    let dbe = |e: rusqlite::Error| e.to_string();
    let p = input.project;
    let s = input.settings;
    let reserve_output = s.max_output_tokens as usize;
    let tools_estimate = 1800usize;
    let total = (s.num_ctx as usize).saturating_sub(reserve_output + tools_estimate).max(1024);

    let tasks = db::list_tasks(conn, &p.id).map_err(dbe)?;
    let prd = db::current_prd(conn, &p.id).map_err(dbe)?;
    let decisions = db::list_decisions(conn, &p.id).map_err(dbe)?;
    let questions = db::open_questions(conn, &p.id).map_err(dbe)?;
    let evidence = db::list_evidence(conn, &p.id, 6).map_err(dbe)?;

    let mut system = ORCHESTRATOR_BASE.replace("{APP}", APP_NAME);
    if !p.instructions.trim().is_empty() {
        system.push_str(&format!("\n\nProject-specific instructions from the user:\n{}", clip(&p.instructions, 500)));
    }
    let mut state = format!(
        "PROJECT: {}\nFolder: {}\nState: {}{}\n",
        p.name,
        p.path,
        p.state,
        p.blocked_reason.as_ref().map(|r| format!(" ({r})")).unwrap_or_default()
    );
    state.push_str(&format!("Workspace: {}\n", clip(input.workspace_summary, 300)));
    state.push_str(&format!("Progress: {}\n", deterministic_progress(&tasks)));
    if !p.progress_summary.is_empty() {
        state.push_str(&format!("Progress summary: {}\n", clip(&p.progress_summary, 300)));
    }
    if !decisions.is_empty() {
        let d: Vec<String> = decisions.iter().rev().take(10).map(|d| format!("- ({}) {}", d.kind, d.text)).collect();
        state.push_str(&format!("Decisions and constraints:\n{}\n", clip(&d.join("\n"), 350)));
    }
    if !questions.is_empty() {
        let q: Vec<String> = questions.iter().map(|q| format!("- {}", q.question)).collect();
        state.push_str(&format!("Open questions for the user:\n{}\n", clip(&q.join("\n"), 250)));
    }
    state.push_str(&format!("\nTASKS:\n{}\n", clip(&task_table(&tasks), 1200)));
    if !evidence.is_empty() {
        let key_of = |id: &Option<String>| id.as_ref().and_then(|i| tasks.iter().find(|t| &t.id == i)).map(|t| t.key.clone()).unwrap_or_else(|| "-".into());
        let e: Vec<String> = evidence.iter().take(5).map(|e| format!("- {} `{}` exit={} {}{}", key_of(&e.task_id), crate::claude::stream::truncate(&e.command, 80), e.exit_code.map(|x| x.to_string()).unwrap_or_else(|| "?".into()), if e.passed { "passed" } else { "FAILED" }, if e.stale { " (stale)" } else { "" })).collect();
        state.push_str(&format!("\nRecent test evidence:\n{}\n", e.join("\n")));
    }

    let used_fixed = est_tokens(&system) + est_tokens(&state) + est_tokens(input.trigger);
    let mut remaining = total.saturating_sub(used_fixed);
    // PRD gets up to ~40% of what's left.
    let prd_text = match &prd {
        Some(v) => {
            let budget = (remaining * 2 / 5).max(200);
            let t = clip(&v.content, budget);
            remaining = remaining.saturating_sub(est_tokens(&t));
            format!("\nCURRENT PRD (v{}):\n{}", v.version, t)
        }
        None => "\nNo PRD yet.".to_string(),
    };
    system.push_str("\n\n");
    system.push_str(&state);
    system.push_str(&prd_text);

    // Recent history of THIS project only, newest first until budget is spent.
    let history = db::list_messages(conn, &p.id, s.history_messages + 1).map_err(dbe)?;
    let mut picked: Vec<ChatMsg> = Vec::new();
    let mut hist: Vec<&Message> = history.iter().collect();
    if input.trigger_in_history {
        // The newest user message is the trigger itself; it is appended last.
        if let Some(pos) = hist.iter().rposition(|m| m.role == "user") {
            hist.remove(pos);
        }
    }
    for m in hist.iter().rev() {
        let role = match m.role.as_str() {
            "user" => "user",
            "assistant" => "assistant",
            "event" => "user",
            _ => continue,
        };
        let content = if m.role == "event" { format!("[{} event] {}", APP_NAME, m.content) } else { m.content.clone() };
        let content = clip(&content, 600);
        let cost = est_tokens(&content);
        if cost > remaining {
            break;
        }
        remaining -= cost;
        picked.push(ChatMsg::new(role, content));
    }
    picked.reverse();

    let mut msgs = vec![ChatMsg::new("system", system)];
    msgs.extend(picked);
    msgs.push(ChatMsg::new("user", input.trigger.to_string()));
    Ok(msgs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proj(c: &Connection, slot: i64, name: &str) -> Project {
        let p = Project {
            id: new_id(), slot, name: name.into(), path: format!("/tmp/{name}"), state: ProjectState::Idle,
            blocked_reason: None, instructions: format!("{name}-instructions"), progress_summary: format!("{name}-summary"),
            builder_session_id: None, tester_session_id: None, allowed_commands: vec![], iteration_count: 0,
            last_dispatch_at: None, current_activity: None, created_at: now(),
        };
        db::insert_project(c, &p).unwrap();
        p
    }

    fn msg(c: &Connection, p: &Project, role: &str, text: &str) {
        db::insert_message(c, &Message { id: new_id(), project_id: p.id.clone(), role: role.into(), content: text.into(), actions: None, metrics: None, created_at: now() }, None).unwrap();
    }

    #[test]
    fn contexts_are_isolated_per_project() {
        let c = db::open_memory().unwrap();
        let a = proj(&c, 0, "alpha");
        let b = proj(&c, 1, "bravo");
        msg(&c, &a, "user", "ALPHA-SECRET idea about recipes");
        msg(&c, &b, "user", "BRAVO-SECRET idea about trains");
        db::insert_prd(&c, &a.id, "ALPHA-PRD", "orchestrator", "").unwrap();
        db::insert_prd(&c, &b.id, "BRAVO-PRD", "orchestrator", "").unwrap();
        db::insert_decision(&c, &b.id, "constraint", "BRAVO-CONSTRAINT").unwrap();
        let s = Settings::default();
        let msgs = build(&c, &ContextInput { project: &a, workspace_summary: "ws", settings: &s, trigger: "next?", trigger_in_history: false }).unwrap();
        let all: String = msgs.iter().map(|m| m.content.clone()).collect::<Vec<_>>().join("\n");
        assert!(all.contains("ALPHA-SECRET") && all.contains("ALPHA-PRD") && all.contains("alpha-instructions"));
        assert!(!all.contains("BRAVO"), "project B content leaked into A: {all}");
        assert!(!all.contains("bravo"));
    }

    #[test]
    fn budget_bounds_history() {
        let c = db::open_memory().unwrap();
        let a = proj(&c, 0, "alpha");
        for i in 0..200 {
            msg(&c, &a, if i % 2 == 0 { "user" } else { "assistant" }, &format!("message {i} {}", "lorem ipsum ".repeat(60)));
        }
        let s = Settings { num_ctx: 4096, history_messages: 80, ..Settings::default() };
        let msgs = build(&c, &ContextInput { project: &a, workspace_summary: "ws", settings: &s, trigger: "hello", trigger_in_history: false }).unwrap();
        let tokens: usize = msgs.iter().map(|m| est_tokens(&m.content)).sum();
        assert!(tokens <= 4096, "context {tokens} exceeds num_ctx");
        assert!(msgs.len() < 80);
        assert_eq!(msgs.last().unwrap().content, "hello");
        assert!(msgs[msgs.len() - 2].content.contains("message 199"), "newest history kept");
    }

    #[test]
    fn trigger_not_duplicated_when_in_history() {
        let c = db::open_memory().unwrap();
        let a = proj(&c, 0, "alpha");
        msg(&c, &a, "user", "build me a todo app");
        let s = Settings::default();
        let msgs = build(&c, &ContextInput { project: &a, workspace_summary: "", settings: &s, trigger: "build me a todo app", trigger_in_history: true }).unwrap();
        assert_eq!(msgs.iter().filter(|m| m.content == "build me a todo app").count(), 1);
    }
}

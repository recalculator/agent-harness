//! Progress for the lead's file reading across one reply and across
//! "continue" messages: a saved checkpoint, continuation detection, the
//! final-answer instruction and a grounded fallback when the model gives none.

use crate::attachments::{ReadLog, ReadSpan};
use crate::db;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// Tool rounds per reply, including the reserved final round in which tools
/// are switched off and the model must answer.
pub const MAX_TOOL_ROUNDS: usize = 6;
/// No-progress calls (identical read or search) before the reply moves
/// straight to its final answer.
pub const STALL_REPEATS: usize = 2;
/// "Continue" messages that may resume one piece of work.
pub const MAX_CONTINUATIONS: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Checkpoint {
    /// The user's original request, word for word.
    pub goal: String,
    pub reads: Vec<ReadSpan>,
    /// What the reply that stopped had concluded so far.
    pub findings: String,
    /// Unread parts, e.g. `A1 "x.pdf" v1 lines 401-587`.
    pub remaining: Vec<String>,
    pub continuations: u32,
    pub created_at: String,
    /// Ranges asked for explicitly that are still owed.
    #[serde(default)]
    pub requested: Vec<ReadSpan>,
}

/// Times per reply Bench sends the model back to finish a range it asked for.
pub const MAX_READ_NUDGES: usize = 2;

/// Sent when the model answers while part of a range it asked for is unread.
pub fn unread_nudge(log: &ReadLog) -> Option<String> {
    let owed = log.requested_unread();
    let (s, gaps) = owed.first()?;
    let r: Vec<String> = gaps.iter().map(|(f, t)| if f == t { f.to_string() } else { format!("{f}-{t}") }).collect();
    Some(format!(
        "[Note from Bench, not from the user: lines {} of {} \"{}\" that this request covers have NOT been read, so your answer is not complete yet. Call read_attachment with file=\"{}\" and start_line={} to keep reading. Do not describe lines you have not read.]",
        r.join(", "), s.label, s.name, s.label, gaps[0].0
    ))
}

fn key(project_id: &str) -> String {
    format!("lead_checkpoint:{project_id}")
}

pub fn load(c: &Connection, project_id: &str) -> Option<Checkpoint> {
    db::get_kv(c, &key(project_id)).ok().flatten().and_then(|s| serde_json::from_str(&s).ok())
}

pub fn save(c: &Connection, project_id: &str, cp: &Checkpoint) -> rusqlite::Result<()> {
    db::set_kv(c, &key(project_id), Some(&serde_json::to_string(cp).unwrap_or_default()))
}

pub fn clear(c: &Connection, project_id: &str) -> rusqlite::Result<()> {
    db::set_kv(c, &key(project_id), None)
}

/// A short message that only asks to carry on ("keep going", "continue?").
pub fn is_continue(text: &str) -> bool {
    let t: String = text.to_lowercase().chars().map(|ch| if ch.is_alphanumeric() || ch == ' ' || ch == '\'' { ch } else { ' ' }).collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() || t.len() > 60 {
        return false;
    }
    const PHRASES: &[&str] = &["continue", "keep going", "go on", "carry on", "proceed", "resume", "keep reading", "finish it", "finish up", "next part", "don't stop", "dont stop"];
    PHRASES.iter().any(|p| t == *p || t.starts_with(&format!("{p} ")) || t.ends_with(&format!(" {p}")) || t.contains(&format!(" {p} ")))
}

/// What is left to read: the unread parts of ranges the model asked for, or
/// else every unread part of the files it read.
pub fn remaining(log: &ReadLog) -> Vec<String> {
    let owed = log.requested_unread();
    let source = if owed.is_empty() { log.unread() } else { owed };
    source
        .into_iter()
        .filter(|(_, gaps)| !gaps.is_empty())
        .map(|(s, gaps)| {
            let r: Vec<String> = gaps.iter().map(|(f, t)| if f == t { f.to_string() } else { format!("{f}-{t}") }).collect();
            format!("{} \"{}\" v{} lines {}", s.label, s.name, s.version, r.join(", "))
        })
        .collect()
}

/// Added to the system prompt when a "continue" message resumes saved work.
pub fn resume_section(cp: &Checkpoint) -> String {
    let read: Vec<String> = ReadLog::with_prior(cp.reads.clone()).summary();
    format!(
        "\n\nRESUMING EARLIER WORK (the user's latest message asks you to continue it):\nOriginal request: \"{}\"\nAlready read (do not read these again): {}\nFindings so far: {}\nNot read yet: {}\nContinue from the unread parts only if they are needed, then answer the original request. Cite file and lines or pages.",
        cp.goal.trim(),
        if read.is_empty() { "nothing".into() } else { read.join("; ") },
        if cp.findings.trim().is_empty() { "none recorded".into() } else { crate::claude::stream::truncate(cp.findings.trim(), 1500) },
        if cp.remaining.is_empty() { "nothing".into() } else { cp.remaining.join("; ") },
    )
}

/// Sent (as a user-role note, because the qwen3 template drops later system
/// messages) for the final round, in which tools are switched off.
pub fn final_answer_note(goal: &str, log: &ReadLog, why: &str) -> String {
    let read = log.summary();
    let left = remaining(log);
    format!(
        "[Note from Bench, not from the user: {why} File actions are finished for this reply.]\nNow answer the user's request: \"{}\"\nUse only what was actually read above{}. Cite the file and the lines or pages you used. If what was read does not settle part of the request, say exactly which part is unresolved{}. Do not guess at content you have not read. Speak to the user: never ask them to call tools; they can say \"continue\" for more.",
        goal.trim(),
        if read.is_empty() { String::new() } else { format!(" ({})", read.join("; ")) },
        if left.is_empty() { String::new() } else { format!(" and that these parts are still unread: {}", left.join("; ")) },
    )
}

/// Used only when the final round produced no text: states what was read and
/// what is left, and never invents an answer.
pub fn fallback_answer(goal: &str, log: &ReadLog) -> String {
    let read = log.summary();
    let left = remaining(log);
    let mut s = format!("I couldn't produce an answer to \"{}\" in this reply.", crate::claude::stream::truncate(goal.trim(), 200));
    if read.is_empty() {
        s.push_str(" Nothing was read from your files.");
    } else {
        s.push_str(&format!(" I read: {}.", read.join("; ")));
    }
    if !left.is_empty() {
        s.push_str(&format!(" Not read yet: {}.", left.join("; ")));
    }
    s
}

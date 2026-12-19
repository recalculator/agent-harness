//! Parser for `claude -p --output-format stream-json --verbose` output.
//! Each stdout line is one JSON event. Lines can arrive split across reads,
//! can be malformed, and the stream can end mid-line; all are handled.
//! Thinking blocks are deliberately dropped: we never display private reasoning.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct ResultInfo {
    pub subtype: String,
    pub is_error: bool,
    pub result_text: String,
    pub structured: Option<Value>,
    pub session_id: Option<String>,
    pub permission_denials: Vec<Value>,
    pub api_error_status: Option<Value>,
    pub num_turns: Option<i64>,
    pub duration_ms: Option<i64>,
    pub terminal_reason: Option<String>,
    /// Error strings Claude Code reports with a result (e.g. a missing session).
    pub errors: Vec<String>,
    /// Why the session could not start, e.g. "resume_target_not_found".
    pub startup_failure: Option<String>,
}

impl ResultInfo {
    /// `--resume` named a session Claude Code no longer has (for example the
    /// run was stopped before the conversation was first saved).
    pub fn resume_target_missing(&self) -> bool {
        self.startup_failure.as_deref() == Some("resume_target_not_found")
            || self.errors.iter().chain(std::iter::once(&self.result_text)).any(|e| e.contains("No conversation found"))
    }
    /// The session never started working (no turns) and Claude reported why.
    pub fn startup_error(&self) -> Option<String> {
        if !self.is_error || self.num_turns.unwrap_or(0) > 0 {
            return None;
        }
        let msg = self.errors.join("; ");
        match (&self.startup_failure, msg.is_empty()) {
            (Some(r), true) => Some(r.clone()),
            (Some(r), false) => Some(format!("{msg} ({r})")),
            (None, false) => Some(msg),
            (None, true) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamItem {
    Init {
        session_id: Option<String>,
        model: Option<String>,
        api_key_source: Option<String>,
        permission_mode: Option<String>,
    },
    AssistantText(String),
    ToolUse { id: String, name: String, input: Value },
    ToolResult { tool_use_id: String, is_error: bool, content: String },
    RateLimit {
        status: String,
        resets_at: Option<i64>,
        limit_type: Option<String>,
        utilization: Option<f64>,
    },
    Result(ResultInfo),
    /// Hooks, compaction notices and other events we record but do not act on.
    Other(String),
    Malformed { line: String, error: String },
}

/// Splits a byte stream into complete lines. Keeps a trailing partial line
/// until more data (or EOF) arrives.
#[derive(Default)]
pub struct LineBuffer {
    buf: Vec<u8>,
}

impl LineBuffer {
    pub fn push(&mut self, data: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(data);
        let mut lines = Vec::new();
        while let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let s = String::from_utf8_lossy(&line[..line.len() - 1]).trim().to_string();
            if !s.is_empty() {
                lines.push(s);
            }
        }
        lines
    }

    /// Flush whatever is left at EOF (a final line without newline).
    pub fn finish(&mut self) -> Option<String> {
        let s = String::from_utf8_lossy(&self.buf).trim().to_string();
        self.buf.clear();
        if s.is_empty() { None } else { Some(s) }
    }
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(String::from)
}

fn content_to_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|i| i.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

pub fn parse_line(line: &str) -> Vec<StreamItem> {
    let v: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return vec![StreamItem::Malformed { line: truncate(line, 2000), error: e.to_string() }]
        }
    };
    let typ = s(&v, "type").unwrap_or_default();
    match typ.as_str() {
        "system" => {
            let sub = s(&v, "subtype").unwrap_or_default();
            if sub == "init" {
                vec![StreamItem::Init {
                    session_id: s(&v, "session_id"),
                    model: s(&v, "model"),
                    api_key_source: s(&v, "apiKeySource"),
                    permission_mode: s(&v, "permissionMode"),
                }]
            } else {
                vec![StreamItem::Other(format!("system:{sub}"))]
            }
        }
        "assistant" => {
            let mut out = Vec::new();
            if let Some(blocks) = v.pointer("/message/content").and_then(|c| c.as_array()) {
                for b in blocks {
                    match b.get("type").and_then(|t| t.as_str()) {
                        Some("text") => {
                            let t = b.get("text").and_then(|t| t.as_str()).unwrap_or("").trim();
                            if !t.is_empty() {
                                out.push(StreamItem::AssistantText(t.to_string()));
                            }
                        }
                        Some("tool_use") => out.push(StreamItem::ToolUse {
                            id: s(b, "id").unwrap_or_default(),
                            name: s(b, "name").unwrap_or_default(),
                            input: b.get("input").cloned().unwrap_or(Value::Null),
                        }),
                        // thinking / redacted_thinking: intentionally not surfaced
                        _ => {}
                    }
                }
            }
            if out.is_empty() {
                out.push(StreamItem::Other("assistant".into()));
            }
            out
        }
        "user" => {
            let mut out = Vec::new();
            if let Some(blocks) = v.pointer("/message/content").and_then(|c| c.as_array()) {
                for b in blocks {
                    if b.get("type").and_then(|t| t.as_str()) == Some("tool_result") {
                        out.push(StreamItem::ToolResult {
                            tool_use_id: s(b, "tool_use_id").unwrap_or_default(),
                            is_error: b.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false),
                            content: truncate(&content_to_text(b.get("content").unwrap_or(&Value::Null)), 8000),
                        });
                    }
                }
            }
            if out.is_empty() {
                out.push(StreamItem::Other("user".into()));
            }
            out
        }
        "rate_limit_event" => {
            let info = v.get("rate_limit_info").cloned().unwrap_or(Value::Null);
            let limit_type = s(&info, "rateLimitType");
            let utilization = limit_type
                .as_ref()
                .and_then(|lt| info.pointer(&format!("/unifiedWindows/{lt}/utilization")))
                .and_then(|u| u.as_f64());
            vec![StreamItem::RateLimit {
                status: s(&info, "status").unwrap_or_else(|| "unknown".into()),
                resets_at: info.get("resetsAt").and_then(|r| r.as_i64()),
                limit_type,
                utilization,
            }]
        }
        "result" => vec![StreamItem::Result(ResultInfo {
            subtype: s(&v, "subtype").unwrap_or_default(),
            is_error: v.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false),
            result_text: s(&v, "result").unwrap_or_default(),
            structured: v.get("structured_output").filter(|x| !x.is_null()).cloned(),
            session_id: s(&v, "session_id"),
            permission_denials: v.get("permission_denials").and_then(|p| p.as_array()).cloned().unwrap_or_default(),
            api_error_status: v.get("api_error_status").filter(|x| !x.is_null()).cloned(),
            num_turns: v.get("num_turns").and_then(|n| n.as_i64()),
            duration_ms: v.get("duration_ms").and_then(|n| n.as_i64()),
            terminal_reason: s(&v, "terminal_reason"),
            errors: v.get("errors").and_then(|e| e.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
            startup_failure: s(&v, "startup_failure_reason"),
        })],
        other => vec![StreamItem::Other(if other.is_empty() { "unknown".into() } else { other.to_string() })],
    }
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut cut = max;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &s[..cut])
}

fn short_path(p: &str) -> String {
    let parts: Vec<&str> = p.split('/').filter(|x| !x.is_empty()).collect();
    if parts.len() <= 3 {
        parts.join("/")
    } else {
        format!("…/{}", parts[parts.len() - 3..].join("/"))
    }
}

/// Human-readable description of a tool call for the activity feed.
pub fn describe_tool(name: &str, input: &Value) -> String {
    let path = input
        .get("file_path")
        .or_else(|| input.get("path"))
        .and_then(|p| p.as_str())
        .map(short_path);
    match name {
        "Edit" | "MultiEdit" | "NotebookEdit" => format!("Editing {}", path.unwrap_or_else(|| "a file".into())),
        "Write" => format!("Writing {}", path.unwrap_or_else(|| "a file".into())),
        "Read" => format!("Reading {}", path.unwrap_or_else(|| "a file".into())),
        "Glob" | "Grep" | "LS" => "Searching the codebase".into(),
        "Bash" => {
            let cmd = input.get("command").and_then(|c| c.as_str()).unwrap_or("");
            format!("Running `{}`", truncate(cmd.lines().next().unwrap_or(""), 80))
        }
        "TodoWrite" => "Updating its checklist".into(),
        "WebFetch" | "WebSearch" => "Looking something up on the web".into(),
        "StructuredOutput" => "Writing its handoff report".into(),
        other => format!("Using {other}"),
    }
}

/// Text that indicates the subscription usage limit was reached.
pub fn looks_like_usage_limit(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("usage limit")
        || t.contains("limit reached")
        || t.contains("rate limit")
        || t.contains("rate_limit")
        || t.contains("out of extra usage")
        || t.contains("hit your limit")
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageLimit {
    pub resets_at: Option<i64>,
    pub message: String,
}

/// Decide whether a stream item signals that Claude usage is exhausted.
pub fn usage_limit_signal(item: &StreamItem) -> Option<UsageLimit> {
    match item {
        StreamItem::RateLimit { status, resets_at, limit_type, .. } if status == "rejected" => Some(UsageLimit {
            resets_at: *resets_at,
            message: format!(
                "Claude usage limit reached{}",
                limit_type.as_ref().map(|l| format!(" ({l} window)")).unwrap_or_default()
            ),
        }),
        StreamItem::Result(r) if r.is_error => {
            let status_429 = r.api_error_status.as_ref().map(|v| v.as_i64() == Some(429) || v.as_str() == Some("429")).unwrap_or(false);
            if status_429 || looks_like_usage_limit(&r.result_text) {
                Some(UsageLimit { resets_at: None, message: truncate(&r.result_text, 300) })
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INIT: &str = r#"{"type":"system","subtype":"init","cwd":"/x","session_id":"abc","tools":[],"model":"claude-haiku-5-5","permissionMode":"acceptEdits","apiKeySource":"none"}"#;
    const ASSIST: &str = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"secret"},{"type":"text","text":"I'll fix it"},{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"/repo/src/app/settings.tsx"}}]},"session_id":"abc"}"#;
    const RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"abc","structured_output":{"summary":"ok"},"permission_denials":[],"api_error_status":null,"num_turns":3,"duration_ms":1200}"#;

    #[test]
    fn parses_init_assistant_result() {
        match &parse_line(INIT)[0] {
            StreamItem::Init { session_id, api_key_source, .. } => {
                assert_eq!(session_id.as_deref(), Some("abc"));
                assert_eq!(api_key_source.as_deref(), Some("none"));
            }
            o => panic!("{o:?}"),
        }
        let items = parse_line(ASSIST);
        assert_eq!(items.len(), 2, "thinking dropped: {items:?}");
        assert_eq!(items[0], StreamItem::AssistantText("I'll fix it".into()));
        if let StreamItem::ToolUse { name, input, .. } = &items[1] {
            assert_eq!(describe_tool(name, input), "Editing …/src/app/settings.tsx");
        } else {
            panic!()
        }
        match &parse_line(RESULT)[0] {
            StreamItem::Result(r) => {
                assert!(!r.is_error);
                assert_eq!(r.structured.as_ref().unwrap()["summary"], "ok");
                assert_eq!(r.num_turns, Some(3));
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn line_buffer_handles_split_and_partial_lines() {
        let mut lb = LineBuffer::default();
        let whole = format!("{INIT}\n{RESULT}");
        let (a, b) = whole.as_bytes().split_at(17);
        assert!(lb.push(a).is_empty());
        let lines = lb.push(b);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0], INIT);
        // RESULT had no trailing newline: only available at EOF.
        assert_eq!(lb.finish().as_deref(), Some(RESULT));
        assert_eq!(lb.finish(), None);
    }

    #[test]
    fn malformed_lines_do_not_panic() {
        let items = parse_line("{not json");
        assert!(matches!(items[0], StreamItem::Malformed { .. }));
        let items = parse_line(r#"{"type":"assistant"}"#);
        assert_eq!(items, vec![StreamItem::Other("assistant".into())]);
        let items = parse_line(r#"{"no_type":1}"#);
        assert!(matches!(items[0], StreamItem::Other(_)));
    }

    #[test]
    fn tool_results_and_errors() {
        let l = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"Exit code 1\nFAIL"}]}]}}"#;
        assert_eq!(
            parse_line(l)[0],
            StreamItem::ToolResult { tool_use_id: "t1".into(), is_error: true, content: "Exit code 1\nFAIL".into() }
        );
    }

    #[test]
    fn usage_limit_detection() {
        let rejected = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1797665400,"rateLimitType":"five_hour","unifiedWindows":{"five_hour":{"utilization":1.0}}}}"#;
        let item = &parse_line(rejected)[0];
        let sig = usage_limit_signal(item).expect("limit");
        assert_eq!(sig.resets_at, Some(1797665400));
        let allowed = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1,"rateLimitType":"five_hour","unifiedWindows":{"five_hour":{"utilization":0.01}}}}"#;
        let item = &parse_line(allowed)[0];
        assert!(usage_limit_signal(item).is_none());
        if let StreamItem::RateLimit { utilization, .. } = item {
            assert_eq!(*utilization, Some(0.01));
        }
        let res = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"Claude AI usage limit reached|1797665400","api_error_status":429}"#;
        assert!(usage_limit_signal(&parse_line(res)[0]).is_some());
        let other_err = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"TypeError: boom"}"#;
        assert!(usage_limit_signal(&parse_line(other_err)[0]).is_none());
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    fn result(line: &str) -> ResultInfo {
        match parse_line(line).into_iter().next() {
            Some(StreamItem::Result(r)) => r,
            other => panic!("not a result: {other:?}"),
        }
    }

    #[test]
    fn missing_resume_session_is_recognized_from_errors_field() {
        // Verbatim shape observed from Claude Code 2.1.353 after a stopped run.
        let r = result(r#"{"type":"result","subtype":"error_during_execution","duration_ms":0,"is_error":true,"num_turns":0,"session_id":"a8cfce4a","permission_denials":[],"errors":["No conversation found with session ID: a8cfce4a"],"startup_failure_reason":"resume_target_not_found"}"#);
        assert!(r.result_text.is_empty());
        assert!(r.resume_target_missing());
        assert!(r.startup_error().unwrap().contains("No conversation found"));
    }

    #[test]
    fn ordinary_error_after_work_is_not_a_startup_failure() {
        let r = result(r#"{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":12,"result":"","errors":[]}"#);
        assert!(!r.resume_target_missing());
        assert!(r.startup_error().is_none());
    }
}

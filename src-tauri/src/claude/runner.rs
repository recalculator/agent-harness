//! Spawns one Claude Code worker process and streams its events.
//! Arguments are passed as an argv vector (no shell), so paths with spaces
//! and quotes are safe. The prompt goes over stdin.

use super::stream::{parse_line, usage_limit_signal, LineBuffer, ResultInfo, StreamItem, UsageLimit};
use crate::procs::Tracker;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct Invocation {
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub stdin: String,
    pub path_env: String,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EndReason {
    Exited,
    Cancelled,
    TimedOut,
    /// The CLI reported an API-key auth source; we stopped it to protect the subscription-only policy.
    ApiKeyRejected(String),
    SpawnFailed(String),
}

#[derive(Debug, Clone, Default)]
pub struct ObservedTool {
    pub id: String,
    pub name: String,
    pub input: serde_json::Value,
    pub is_error: Option<bool>,
    pub output: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RunOutput {
    pub reason: EndReason,
    pub exit_code: Option<i32>,
    pub stderr_tail: String,
    pub result: Option<ResultInfo>,
    pub session_id: Option<String>,
    pub usage_limit: Option<UsageLimit>,
    pub api_key_source: Option<String>,
    pub tools: Vec<ObservedTool>,
    pub malformed_lines: usize,
    pub leftovers_cleaned: usize,
}

const STDERR_TAIL: usize = 16 * 1024;

pub async fn run<F, P>(inv: Invocation, cancel: CancellationToken, on_pid: P, mut on_item: F) -> RunOutput
where
    F: FnMut(&StreamItem, &str) + Send,
    P: FnOnce(u32) + Send,
{
    let mut out = RunOutput {
        reason: EndReason::Exited,
        exit_code: None,
        stderr_tail: String::new(),
        result: None,
        session_id: None,
        usage_limit: None,
        api_key_source: None,
        tools: vec![],
        malformed_lines: 0,
        leftovers_cleaned: 0,
    };

    let mut cmd = tokio::process::Command::new(&inv.exe);
    cmd.args(&inv.args)
        .current_dir(&inv.cwd)
        .env("PATH", &inv.path_env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(false);
    for k in super::STRIPPED_ENV {
        cmd.env_remove(k);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            out.reason = EndReason::SpawnFailed(format!("{}: {e}", inv.exe.display()));
            return out;
        }
    };
    let pid = child.id().unwrap_or(0);
    on_pid(pid);
    let tracker = Arc::new(Mutex::new(Tracker::new(pid as i32)));

    // Prompt over stdin, then close it so the CLI starts.
    if let Some(mut stdin) = child.stdin.take() {
        let data = inv.stdin.clone();
        tokio::spawn(async move {
            let _ = stdin.write_all(data.as_bytes()).await;
            let _ = stdin.shutdown().await;
        });
    }

    // stderr: read continuously into a bounded tail so the pipe never fills.
    let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stderr_task = child.stderr.take().map(|mut se| {
        let buf = stderr_buf.clone();
        tokio::spawn(async move {
            let mut chunk = [0u8; 4096];
            loop {
                match se.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut b = buf.lock().unwrap();
                        b.extend_from_slice(&chunk[..n]);
                        if b.len() > STDERR_TAIL {
                            let drop = b.len() - STDERR_TAIL;
                            b.drain(..drop);
                        }
                    }
                }
            }
        })
    });

    // Descendant tracking loop.
    let track_stop = CancellationToken::new();
    {
        let tracker = tracker.clone();
        let stop = track_stop.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_millis(1500)) => {
                        let t = tracker.clone();
                        let _ = tokio::task::spawn_blocking(move || t.lock().unwrap().refresh()).await;
                    }
                }
            }
        });
    }

    let mut stdout = child.stdout.take().expect("stdout piped");
    let mut lines = LineBuffer::default();
    let mut chunk = vec![0u8; 16 * 1024];
    let deadline = tokio::time::sleep(inv.timeout);
    tokio::pin!(deadline);
    let mut stop_reason: Option<EndReason> = None;

    let mut handle_line = |line: &str, out: &mut RunOutput| -> Option<EndReason> {
        let mut stop = None;
        for item in parse_line(line) {
            match &item {
                StreamItem::Init { session_id, api_key_source, .. } => {
                    out.session_id = session_id.clone().or(out.session_id.take());
                    out.api_key_source = api_key_source.clone();
                    if let Some(src) = api_key_source {
                        if src != "none" {
                            stop = Some(EndReason::ApiKeyRejected(src.clone()));
                        }
                    }
                }
                StreamItem::ToolUse { id, name, input } => out.tools.push(ObservedTool {
                    id: id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                    ..Default::default()
                }),
                StreamItem::ToolResult { tool_use_id, is_error, content } => {
                    if let Some(t) = out.tools.iter_mut().find(|t| &t.id == tool_use_id) {
                        t.is_error = Some(*is_error);
                        t.output = Some(content.clone());
                    }
                }
                StreamItem::Result(r) => {
                    if r.session_id.is_some() {
                        out.session_id = r.session_id.clone();
                    }
                    out.result = Some(r.clone());
                }
                StreamItem::Malformed { .. } => out.malformed_lines += 1,
                _ => {}
            }
            if let Some(sig) = usage_limit_signal(&item) {
                // Keep the earliest signal's reset time if a later one lacks it.
                let resets_at = sig.resets_at.or(out.usage_limit.as_ref().and_then(|u| u.resets_at));
                out.usage_limit = Some(super::stream::UsageLimit { resets_at, message: sig.message });
            }
            on_item(&item, line);
        }
        stop
    };

    loop {
        tokio::select! {
            _ = cancel.cancelled() => { stop_reason = Some(EndReason::Cancelled); break; }
            _ = &mut deadline => { stop_reason = Some(EndReason::TimedOut); break; }
            r = stdout.read(&mut chunk) => {
                match r {
                    Ok(0) | Err(_) => {
                        if let Some(last) = lines.finish() {
                            if let Some(s) = handle_line(&last, &mut out) { stop_reason = Some(s); }
                        }
                        break;
                    }
                    Ok(n) => {
                        for l in lines.push(&chunk[..n]) {
                            if let Some(s) = handle_line(&l, &mut out) { stop_reason = Some(s); }
                        }
                        if stop_reason.is_some() { break; }
                    }
                }
            }
        }
    }

    track_stop.cancel();
    if let Some(reason) = stop_reason {
        // Stop the whole tree we own.
        let t = tracker.clone();
        let _ = tokio::task::spawn_blocking(move || t.lock().unwrap().terminate(Duration::from_secs(4))).await;
        out.reason = reason;
    }
    let status = match tokio::time::timeout(Duration::from_secs(10), child.wait()).await {
        Ok(Ok(s)) => s.code(),
        _ => {
            let _ = child.start_kill();
            None
        }
    };
    out.exit_code = status;
    if let Some(t) = stderr_task {
        let _ = tokio::time::timeout(Duration::from_secs(2), t).await;
    }
    out.stderr_tail = String::from_utf8_lossy(&stderr_buf.lock().unwrap()).to_string();
    // Clean up recorded descendants left running after a normal exit.
    let t = tracker.clone();
    out.leftovers_cleaned = tokio::task::spawn_blocking(move || t.lock().unwrap().cleanup_leftovers(Duration::from_secs(3)))
        .await
        .unwrap_or(0);
    // Errors that only appear on stderr (e.g. auth failures before any event).
    if out.usage_limit.is_none() && super::stream::looks_like_usage_limit(&out.stderr_tail) && out.result.is_none() {
        out.usage_limit = Some(UsageLimit { resets_at: None, message: super::stream::truncate(out.stderr_tail.trim(), 300) });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    /// A fake `claude` executable driven by FAKE_MODE env set in the script itself.
    fn fake_claude(dir: &std::path::Path, body: &str) -> PathBuf {
        let p = dir.join("fake claude");
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(f, "#!/bin/sh\n{body}").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn inv(exe: PathBuf, cwd: &std::path::Path) -> Invocation {
        Invocation {
            exe,
            args: vec!["-p".into(), "--output-format".into(), "stream-json".into()],
            cwd: cwd.to_path_buf(),
            stdin: "do the thing".into(),
            path_env: "/usr/bin:/bin".into(),
            timeout: Duration::from_secs(20),
        }
    }

    #[tokio::test]
    async fn streams_events_and_result_from_fake_cli() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("my project");
        std::fs::create_dir(&cwd).unwrap();
        let exe = fake_claude(dir.path(), r#"
cat > /dev/null
echo '{"type":"system","subtype":"init","session_id":"s-1","apiKeySource":"none"}'
printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"npm test"}}]}}\n'
echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":false,"content":"3 passed"}]}}'
echo 'garbage line'
echo 'warning on stderr' >&2
printf '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"s-1","structured_output":{"verdict":"pass"}}'
"#);
        let mut seen = 0;
        let out = run(inv(exe, &cwd), CancellationToken::new(), |_| {}, |_, _| seen += 1).await;
        assert_eq!(out.reason, EndReason::Exited);
        assert_eq!(out.exit_code, Some(0));
        assert_eq!(out.session_id.as_deref(), Some("s-1"));
        assert_eq!(out.malformed_lines, 1);
        assert!(out.stderr_tail.contains("warning on stderr"));
        assert_eq!(out.result.unwrap().structured.unwrap()["verdict"], "pass");
        assert_eq!(out.tools.len(), 1);
        assert_eq!(out.tools[0].output.as_deref(), Some("3 passed"));
        assert!(seen >= 5);
    }

    #[tokio::test]
    async fn nonzero_exit_without_result() {
        let dir = tempfile::tempdir().unwrap();
        let exe = fake_claude(dir.path(), "cat >/dev/null; echo 'Error: not logged in' >&2; exit 3");
        let out = run(inv(exe, dir.path()), CancellationToken::new(), |_| {}, |_, _| {}).await;
        assert_eq!(out.exit_code, Some(3));
        assert!(out.result.is_none());
        assert!(out.stderr_tail.contains("not logged in"));
    }

    #[tokio::test]
    async fn cancellation_kills_process_tree() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("still-writing");
        let body = format!(
            "cat >/dev/null\necho '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\",\"apiKeySource\":\"none\"}}'\n(while true; do date >> '{}'; sleep 0.2; done) &\nwait",
            marker.display()
        );
        let exe = fake_claude(dir.path(), &body);
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            c2.cancel();
        });
        let out = run(inv(exe, dir.path()), cancel, |_| {}, |_, _| {}).await;
        assert_eq!(out.reason, EndReason::Cancelled);
        let len1 = std::fs::metadata(&marker).map(|m| m.len()).unwrap_or(0);
        tokio::time::sleep(Duration::from_millis(800)).await;
        let len2 = std::fs::metadata(&marker).map(|m| m.len()).unwrap_or(0);
        assert_eq!(len1, len2, "a stopped worker must not keep modifying files");
    }

    #[tokio::test]
    async fn api_key_auth_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let exe = fake_claude(dir.path(), "cat >/dev/null\necho '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\",\"apiKeySource\":\"ANTHROPIC_API_KEY\"}'\nsleep 30");
        let out = run(inv(exe, dir.path()), CancellationToken::new(), |_| {}, |_, _| {}).await;
        assert_eq!(out.reason, EndReason::ApiKeyRejected("ANTHROPIC_API_KEY".into()));
    }

    #[tokio::test]
    async fn usage_limit_event_detected() {
        let dir = tempfile::tempdir().unwrap();
        let exe = fake_claude(dir.path(), r#"cat >/dev/null
echo '{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1797665400,"rateLimitType":"five_hour"}}'
echo '{"type":"result","subtype":"error_during_execution","is_error":true,"result":"Claude AI usage limit reached"}'
exit 1"#);
        let out = run(inv(exe, dir.path()), CancellationToken::new(), |_| {}, |_, _| {}).await;
        let ul = out.usage_limit.expect("usage limit");
        assert_eq!(ul.resets_at, Some(1797665400));
    }

    #[tokio::test]
    async fn timeout_stops_worker() {
        let dir = tempfile::tempdir().unwrap();
        let exe = fake_claude(dir.path(), "cat >/dev/null; sleep 30");
        let mut i = inv(exe, dir.path());
        i.timeout = Duration::from_millis(500);
        let out = run(i, CancellationToken::new(), |_| {}, |_, _| {}).await;
        assert_eq!(out.reason, EndReason::TimedOut);
    }

    #[tokio::test]
    async fn api_key_env_is_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let exe = fake_claude(dir.path(), r#"cat >/dev/null
printf '{"type":"result","subtype":"success","is_error":false,"result":"key=%s"}\n' "${ANTHROPIC_API_KEY:-unset}""#);
        std::env::set_var("ANTHROPIC_API_KEY", "sk-test-should-not-leak");
        let out = run(inv(exe, dir.path()), CancellationToken::new(), |_| {}, |_, _| {}).await;
        std::env::remove_var("ANTHROPIC_API_KEY");
        assert_eq!(out.result.unwrap().result_text, "key=unset");
    }
}

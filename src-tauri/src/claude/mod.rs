//! Claude Code CLI integration: discovery, diagnostics, and invocation.
//!
//! Subscription-only policy: worker processes run the locally installed
//! `claude` CLI with its existing login. We strip API-key and third-party
//! provider variables from the child environment so a stray ANTHROPIC_API_KEY
//! cannot silently move work onto paid API billing, and we abort a run whose
//! init event reports an API-key source. We never read or copy credentials.

pub mod runner;
pub mod stream;

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Environment variables removed from worker processes.
pub const STRIPPED_ENV: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
];

const FALLBACK_DIRS: &[&str] = &[
    "~/.local/bin",
    "~/.claude/local",
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "~/.npm-global/bin",
    "~/.bun/bin",
    "~/.volta/bin",
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
];

pub fn expand_home(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return format!("{home}/{rest}");
        }
    }
    p.to_string()
}

/// Apps launched from Finder get a minimal PATH. Ask the user's login shell
/// for its PATH once, then append well-known tool locations.
pub fn resolve_tool_path() -> String {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let mut parts: Vec<String> = Vec::new();
    if let Some(out) = run_with_timeout(
        Command::new(&shell).args(["-l", "-c", "printf '%s' \"$PATH\""]),
        Duration::from_secs(6),
    ) {
        for p in out.split(':') {
            if !p.is_empty() {
                parts.push(p.to_string());
            }
        }
    }
    if let Ok(cur) = std::env::var("PATH") {
        parts.extend(cur.split(':').map(String::from));
    }
    parts.extend(FALLBACK_DIRS.iter().map(|d| expand_home(d)));
    let mut seen = std::collections::HashSet::new();
    parts.retain(|p| seen.insert(p.clone()));
    parts.join(":")
}

fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Option<String> {
    use std::process::Stdio;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return None,
        }
    }
    let out = child.wait_with_output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

pub fn find_in_path(name: &str, path_env: &str) -> Option<PathBuf> {
    path_env
        .split(':')
        .map(|d| Path::new(d).join(name))
        .find(|p| is_executable(p))
}

/// Explicit path from settings wins; otherwise search the resolved PATH.
pub fn find_claude(explicit: Option<&str>, path_env: &str) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        let p = PathBuf::from(expand_home(p));
        return if is_executable(&p) {
            Ok(p)
        } else {
            Err(format!("The Claude Code path in Settings ({}) is not an executable file.", p.display()))
        };
    }
    find_in_path("claude", path_env).ok_or_else(|| {
        "Claude Code CLI not found. Install it (https://code.claude.com/docs), run `claude` once in Terminal to sign in, or set its full path in Settings.".to_string()
    })
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ClaudeDiagnosis {
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub logged_in: Option<bool>,
    /// e.g. "claude.ai" (subscription) or "api_key"
    pub auth_method: Option<String>,
    pub subscription_type: Option<String>,
    pub api_provider: Option<String>,
    pub uses_subscription: bool,
    pub api_key_in_env: bool,
    pub problems: Vec<String>,
}

pub fn worker_command(exe: &Path, path_env: &str) -> Command {
    let mut c = Command::new(exe);
    c.env("PATH", path_env);
    for k in STRIPPED_ENV {
        c.env_remove(k);
    }
    c
}

/// Diagnose availability and authentication using only documented CLI
/// commands (`--version`, `auth status --json`). The account email is never
/// read into the app.
pub fn diagnose(explicit: Option<&str>, path_env: &str) -> ClaudeDiagnosis {
    let mut d = ClaudeDiagnosis {
        api_key_in_env: std::env::var("ANTHROPIC_API_KEY").map(|v| !v.is_empty()).unwrap_or(false),
        ..Default::default()
    };
    let exe = match find_claude(explicit, path_env) {
        Ok(p) => p,
        Err(e) => {
            d.problems.push(e);
            return d;
        }
    };
    d.found = true;
    d.path = Some(exe.display().to_string());
    d.version = run_with_timeout(worker_command(&exe, path_env).arg("--version"), Duration::from_secs(15));
    match run_with_timeout(worker_command(&exe, path_env).args(["auth", "status", "--json"]), Duration::from_secs(15)) {
        Some(out) => match serde_json::from_str::<serde_json::Value>(&out) {
            Ok(v) => {
                d.logged_in = v.get("loggedIn").and_then(|x| x.as_bool());
                d.auth_method = v.get("authMethod").and_then(|x| x.as_str()).map(String::from);
                d.subscription_type = v.get("subscriptionType").and_then(|x| x.as_str()).map(String::from);
                d.api_provider = v.get("apiProvider").and_then(|x| x.as_str()).map(String::from);
            }
            Err(_) => d.problems.push("Could not read `claude auth status --json` output; your Claude Code version may be too old. Run `claude update`.".into()),
        },
        None => d.problems.push("`claude auth status` did not respond.".into()),
    }
    d.uses_subscription = d.logged_in == Some(true)
        && d.auth_method.as_deref() == Some("claude.ai")
        && d.api_provider.as_deref().map(|p| p == "firstParty").unwrap_or(true);
    if d.logged_in == Some(false) {
        d.problems.push("Claude Code is not signed in. Open Terminal and run `claude`, then follow the sign-in prompt (choose your Claude subscription).".into());
    } else if d.logged_in == Some(true) && !d.uses_subscription {
        d.problems.push(format!(
            "Claude Code is signed in with `{}`, not a Claude subscription. Workers will refuse to run. Run `claude auth login` and choose your Claude.ai account.",
            d.auth_method.clone().unwrap_or_else(|| "unknown".into())
        ));
    }
    if d.api_key_in_env {
        d.problems.push("ANTHROPIC_API_KEY is set in this app's environment. It is removed from worker processes so they use your subscription login.".into());
    }
    d
}

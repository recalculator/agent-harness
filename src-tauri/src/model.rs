//! Domain types shared by the database, engine, and frontend (serialized as JSON).

use serde::{Deserialize, Serialize};

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

macro_rules! string_enum {
    ($name:ident { $($variant:ident => $s:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name { $(#[serde(rename = $s)] $variant),+ }
        impl $name {
            pub fn as_str(&self) -> &'static str { match self { $(Self::$variant => $s),+ } }
            pub fn parse(s: &str) -> Option<Self> { match s { $($s => Some(Self::$variant),)+ _ => None } }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.as_str()) }
        }
    };
}

string_enum!(ProjectState {
    Idle => "idle",
    Running => "running",
    Paused => "paused",
    Blocked => "blocked",
    Finished => "finished",
    Interrupted => "interrupted",
});

string_enum!(TaskStatus {
    Draft => "draft",
    Queued => "queued",
    Building => "building",
    AwaitingTesting => "awaiting_testing",
    Testing => "testing",
    NeedsFixes => "needs_fixes",
    Passed => "passed",
    Blocked => "blocked",
    Paused => "paused",
    Cancelled => "cancelled",
});

string_enum!(RunStatus {
    Starting => "starting",
    Running => "running",
    Succeeded => "succeeded",
    Failed => "failed",
    Cancelled => "cancelled",
    Interrupted => "interrupted",
    UsageLimited => "usage_limited",
});

string_enum!(Role {
    Orchestrator => "orchestrator",
    Builder => "builder",
    Tester => "tester",
});

string_enum!(TestPhase {
    TestFirst => "test_first",
    Validate => "validate",
});

impl RunStatus {
    pub fn is_active(&self) -> bool {
        matches!(self, RunStatus::Starting | RunStatus::Running)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Project {
    pub id: String,
    pub slot: i64,
    pub name: String,
    pub path: String,
    pub state: ProjectState,
    pub blocked_reason: Option<String>,
    pub instructions: String,
    pub progress_summary: String,
    pub builder_session_id: Option<String>,
    pub tester_session_id: Option<String>,
    pub allowed_commands: Vec<String>,
    pub iteration_count: i64,
    pub last_dispatch_at: Option<String>,
    pub current_activity: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Task {
    pub id: String,
    pub project_id: String,
    pub key: String,
    pub title: String,
    pub description: String,
    pub acceptance_criteria: Vec<String>,
    pub status: TaskStatus,
    /// Status to return to when a paused/interrupted task is resumed.
    pub resume_status: Option<TaskStatus>,
    pub priority: i64,
    pub depends_on: Vec<String>,
    pub test_first: bool,
    pub test_phase: TestPhase,
    pub prd_version: i64,
    pub attempts: i64,
    pub identical_failures: i64,
    pub last_failure_sig: Option<String>,
    pub notes: String,
    pub feedback: String,
    pub blocked_reason: Option<String>,
    pub validation_stale: bool,
    pub pending_revision: Option<serde_json::Value>,
    pub interrupted: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Run {
    pub id: String,
    pub project_id: String,
    pub task_id: Option<String>,
    pub role: Role,
    pub phase: Option<TestPhase>,
    pub status: RunStatus,
    pub session_id: Option<String>,
    pub pid: Option<i64>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub exit_code: Option<i64>,
    pub error: Option<String>,
    pub summary: Option<String>,
    pub handoff: Option<serde_json::Value>,
    pub prd_version: i64,
    pub changed_files: Vec<String>,
    pub fingerprint_before: Option<String>,
    pub fingerprint_after: Option<String>,
    pub activity: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub id: String,
    pub project_id: String,
    /// user | assistant | event | error
    pub role: String,
    pub content: String,
    pub actions: Option<serde_json::Value>,
    pub metrics: Option<serde_json::Value>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PrdVersion {
    pub project_id: String,
    pub version: i64,
    pub content: String,
    pub author: String,
    pub change_note: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Evidence {
    pub id: String,
    pub project_id: String,
    pub task_id: Option<String>,
    pub run_id: String,
    pub command: String,
    pub cwd: String,
    pub exit_code: Option<i64>,
    pub passed: bool,
    pub kind: String,
    pub output: String,
    pub artifacts: Vec<String>,
    /// Whether the command was actually observed in the worker's tool stream.
    pub observed: bool,
    pub prd_version: i64,
    pub fingerprint: Option<String>,
    pub stale: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Question {
    pub id: String,
    pub project_id: String,
    pub question: String,
    pub status: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Decision {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub text: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunEvent {
    pub id: i64,
    pub run_id: String,
    pub ts: String,
    pub kind: String,
    pub text: String,
    pub raw: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Activity {
    pub id: i64,
    pub project_id: Option<String>,
    pub ts: String,
    pub level: String,
    pub text: String,
}

/// User-adjustable settings, persisted as JSON.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub ollama_url: String,
    pub model: Option<String>,
    /// Context window passed to Ollama as num_ctx. Kept conservative for 16GB.
    pub num_ctx: u32,
    pub keep_alive: String,
    pub think: bool,
    pub max_output_tokens: u32,
    pub history_messages: usize,
    pub max_inference: usize,
    pub max_claude_workers: usize,
    pub max_testers: usize,
    pub playwright_workers: usize,
    pub max_task_attempts: i64,
    pub max_identical_failures: i64,
    pub max_runs_per_project: i64,
    pub claude_path: Option<String>,
    pub claude_model: Option<String>,
    pub orchestrator_review: bool,
    pub worker_timeout_minutes: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            ollama_url: "http://127.0.0.1:11434".into(),
            model: None,
            num_ctx: 8192,
            keep_alive: "15m".into(),
            think: false,
            max_output_tokens: 1536,
            history_messages: 16,
            max_inference: 1,
            max_claude_workers: 2,
            max_testers: 1,
            playwright_workers: 1,
            max_task_attempts: 3,
            max_identical_failures: 2,
            max_runs_per_project: 40,
            claude_path: None,
            claude_model: None,
            orchestrator_review: true,
            worker_timeout_minutes: 45,
        }
    }
}

impl Settings {
    /// Clamp to safe ranges so a bad edit cannot create unlimited workers.
    pub fn sanitized(mut self) -> Self {
        self.num_ctx = self.num_ctx.clamp(2048, 65536);
        self.max_output_tokens = self.max_output_tokens.clamp(256, 8192);
        self.history_messages = self.history_messages.clamp(2, 80);
        self.max_inference = self.max_inference.clamp(1, 2);
        self.max_claude_workers = self.max_claude_workers.clamp(1, 3);
        self.max_testers = self.max_testers.clamp(1, self.max_claude_workers);
        self.playwright_workers = self.playwright_workers.clamp(1, 2);
        self.max_task_attempts = self.max_task_attempts.clamp(1, 10);
        self.max_identical_failures = self.max_identical_failures.clamp(1, 10);
        self.max_runs_per_project = self.max_runs_per_project.clamp(1, 500);
        self.worker_timeout_minutes = self.worker_timeout_minutes.clamp(5, 240);
        if let Some(p) = &self.claude_path {
            if p.trim().is_empty() {
                self.claude_path = None;
            }
        }
        if let Some(m) = &self.claude_model {
            if m.trim().is_empty() {
                self.claude_model = None;
            }
        }
        self
    }
}

pub fn default_allowed_commands() -> Vec<String> {
    [
        "npm", "npx", "pnpm", "yarn", "bun", "node", "python3", "python", "pytest", "pip",
        "uv", "cargo", "go", "swift", "xcodebuild", "make", "ls", "cat", "head", "tail",
        "wc", "grep", "find", "mkdir", "touch", "cp", "mv", "echo", "pwd", "which",
        "git status", "git diff", "git log", "git show", "git add",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

//! SQLite persistence: versioned migrations and small repository functions.
//! All durable state lives here; nothing important is kept only in memory.

use crate::model::*;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::Path;

pub type DbResult<T> = Result<T, rusqlite::Error>;

const MIGRATIONS: &[(i64, &str)] = &[(
    1,
    r#"
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);

CREATE TABLE projects (
  id TEXT PRIMARY KEY,
  slot INTEGER NOT NULL UNIQUE CHECK (slot BETWEEN 0 AND 2),
  name TEXT NOT NULL,
  path TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'idle',
  blocked_reason TEXT,
  instructions TEXT NOT NULL DEFAULT '',
  progress_summary TEXT NOT NULL DEFAULT '',
  builder_session_id TEXT,
  tester_session_id TEXT,
  allowed_commands TEXT NOT NULL DEFAULT '[]',
  iteration_count INTEGER NOT NULL DEFAULT 0,
  last_dispatch_at TEXT,
  current_activity TEXT,
  created_at TEXT NOT NULL
);

CREATE TABLE messages (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  id TEXT NOT NULL UNIQUE,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  role TEXT NOT NULL,
  content TEXT NOT NULL,
  actions TEXT,
  metrics TEXT,
  client_id TEXT,
  created_at TEXT NOT NULL
);
CREATE UNIQUE INDEX messages_client_id ON messages(project_id, client_id) WHERE client_id IS NOT NULL;
CREATE INDEX messages_project ON messages(project_id, seq);

CREATE TABLE prd_versions (
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  version INTEGER NOT NULL,
  content TEXT NOT NULL,
  author TEXT NOT NULL,
  change_note TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  PRIMARY KEY (project_id, version)
);

CREATE TABLE tasks (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  key TEXT NOT NULL,
  title TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  acceptance_criteria TEXT NOT NULL DEFAULT '[]',
  status TEXT NOT NULL,
  resume_status TEXT,
  priority INTEGER NOT NULL DEFAULT 2,
  depends_on TEXT NOT NULL DEFAULT '[]',
  test_first INTEGER NOT NULL DEFAULT 0,
  test_phase TEXT NOT NULL DEFAULT 'validate',
  prd_version INTEGER NOT NULL DEFAULT 0,
  attempts INTEGER NOT NULL DEFAULT 0,
  identical_failures INTEGER NOT NULL DEFAULT 0,
  last_failure_sig TEXT,
  notes TEXT NOT NULL DEFAULT '',
  feedback TEXT NOT NULL DEFAULT '',
  blocked_reason TEXT,
  validation_stale INTEGER NOT NULL DEFAULT 0,
  pending_revision TEXT,
  interrupted INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  UNIQUE (project_id, key)
);

CREATE TABLE runs (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  task_id TEXT,
  role TEXT NOT NULL,
  phase TEXT,
  status TEXT NOT NULL,
  session_id TEXT,
  pid INTEGER,
  started_at TEXT NOT NULL,
  ended_at TEXT,
  exit_code INTEGER,
  error TEXT,
  summary TEXT,
  handoff TEXT,
  prd_version INTEGER NOT NULL DEFAULT 0,
  changed_files TEXT NOT NULL DEFAULT '[]',
  fingerprint_before TEXT,
  fingerprint_after TEXT,
  activity TEXT
);
-- Duplicate-dispatch guard: at most one active Claude worker per project.
CREATE UNIQUE INDEX runs_one_active_worker ON runs(project_id)
  WHERE status IN ('starting','running') AND role IN ('builder','tester');
CREATE INDEX runs_project ON runs(project_id, started_at);

CREATE TABLE run_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  ts TEXT NOT NULL,
  kind TEXT NOT NULL,
  text TEXT NOT NULL,
  raw TEXT
);
CREATE INDEX run_events_run ON run_events(run_id, id);

CREATE TABLE evidence (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  task_id TEXT,
  run_id TEXT NOT NULL,
  command TEXT NOT NULL,
  cwd TEXT NOT NULL,
  exit_code INTEGER,
  passed INTEGER NOT NULL,
  kind TEXT NOT NULL,
  output TEXT NOT NULL,
  artifacts TEXT NOT NULL DEFAULT '[]',
  observed INTEGER NOT NULL DEFAULT 0,
  prd_version INTEGER NOT NULL,
  fingerprint TEXT,
  stale INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);

CREATE TABLE questions (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  question TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'open',
  created_at TEXT NOT NULL
);

CREATE TABLE decisions (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  text TEXT NOT NULL,
  created_at TEXT NOT NULL
);

CREATE TABLE activity (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id TEXT,
  ts TEXT NOT NULL,
  level TEXT NOT NULL,
  text TEXT NOT NULL
);
"#,
), (
    2,
    r#"
CREATE TABLE attachments (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  ref_no INTEGER NOT NULL,
  name TEXT NOT NULL,
  kind TEXT NOT NULL,
  mime TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  sha256 TEXT NOT NULL,
  version INTEGER NOT NULL DEFAULT 1,
  supersedes TEXT,
  superseded_by TEXT,
  status TEXT NOT NULL,
  status_detail TEXT,
  source_path TEXT NOT NULL,
  stored_path TEXT NOT NULL,
  text_path TEXT,
  pages INTEGER,
  lines INTEGER,
  chars INTEGER,
  truncated INTEGER NOT NULL DEFAULT 0,
  outline TEXT NOT NULL DEFAULT '',
  page_starts TEXT NOT NULL DEFAULT '[]',
  in_context INTEGER NOT NULL DEFAULT 1,
  message_id TEXT,
  lead_read TEXT NOT NULL DEFAULT 'none',
  lead_read_detail TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  UNIQUE (project_id, ref_no)
);
CREATE INDEX attachments_project ON attachments(project_id, ref_no);
CREATE INDEX attachments_message ON attachments(message_id);
CREATE TABLE task_attachments (
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  attachment_id TEXT NOT NULL REFERENCES attachments(id) ON DELETE CASCADE,
  PRIMARY KEY (task_id, attachment_id)
);
CREATE TABLE run_attachments (
  run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  attachment_id TEXT NOT NULL,
  name TEXT NOT NULL,
  ref_no INTEGER NOT NULL,
  version INTEGER NOT NULL,
  sha256 TEXT NOT NULL,
  linked INTEGER NOT NULL,
  PRIMARY KEY (run_id, attachment_id)
);
"#,
), (
    3,
    r#"
CREATE TABLE message_attachments (
  message_id TEXT NOT NULL,
  attachment_id TEXT NOT NULL REFERENCES attachments(id) ON DELETE CASCADE,
  PRIMARY KEY (message_id, attachment_id)
);
INSERT OR IGNORE INTO message_attachments (message_id, attachment_id)
  SELECT message_id, id FROM attachments WHERE message_id IS NOT NULL;
"#,
)];

pub fn open(path: &Path) -> DbResult<Connection> {
    let conn = Connection::open(path)?;
    init(&conn)?;
    Ok(conn)
}

pub fn open_memory() -> DbResult<Connection> {
    let conn = Connection::open_in_memory()?;
    init(&conn)?;
    Ok(conn)
}

fn init(conn: &Connection) -> DbResult<()> {
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;",
    )?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
    )?;
    for (version, sql) in MIGRATIONS {
        let done: Option<i64> = conn
            .query_row(
                "SELECT version FROM schema_migrations WHERE version = ?1",
                [version],
                |r| r.get(0),
            )
            .optional()?;
        if done.is_none() {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(sql)?;
            tx.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                params![version, now()],
            )?;
            tx.commit()?;
        }
    }
    Ok(())
}

pub fn schema_version(conn: &Connection) -> DbResult<i64> {
    conn.query_row("SELECT COALESCE(MAX(version),0) FROM schema_migrations", [], |r| r.get(0))
}

fn json_vec(s: String) -> Vec<String> {
    serde_json::from_str(&s).unwrap_or_default()
}
fn json_val(s: Option<String>) -> Option<serde_json::Value> {
    s.and_then(|s| serde_json::from_str(&s).ok())
}
fn to_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

// ---------- settings ----------

pub fn load_settings(conn: &Connection) -> DbResult<Settings> {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = 'settings'", [], |r| r.get(0))
        .optional()?;
    Ok(raw
        .and_then(|r| serde_json::from_str::<Settings>(&r).ok())
        .unwrap_or_default()
        .sanitized())
}

pub fn save_settings(conn: &Connection, s: &Settings) -> DbResult<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('settings', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [to_json(s)],
    )?;
    Ok(())
}

pub fn get_kv(conn: &Connection, key: &str) -> DbResult<Option<String>> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()
}

pub fn set_kv(conn: &Connection, key: &str, value: Option<&str>) -> DbResult<()> {
    match value {
        Some(v) => conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, v],
        )?,
        None => conn.execute("DELETE FROM settings WHERE key = ?1", [key])?,
    };
    Ok(())
}

// ---------- projects ----------

const PROJECT_COLS: &str = "id, slot, name, path, state, blocked_reason, instructions, progress_summary,
  builder_session_id, tester_session_id, allowed_commands, iteration_count, last_dispatch_at,
  current_activity, created_at";

fn row_project(r: &Row) -> DbResult<Project> {
    Ok(Project {
        id: r.get(0)?,
        slot: r.get(1)?,
        name: r.get(2)?,
        path: r.get(3)?,
        state: ProjectState::parse(&r.get::<_, String>(4)?).unwrap_or(ProjectState::Idle),
        blocked_reason: r.get(5)?,
        instructions: r.get(6)?,
        progress_summary: r.get(7)?,
        builder_session_id: r.get(8)?,
        tester_session_id: r.get(9)?,
        allowed_commands: json_vec(r.get(10)?),
        iteration_count: r.get(11)?,
        last_dispatch_at: r.get(12)?,
        current_activity: r.get(13)?,
        created_at: r.get(14)?,
    })
}

pub fn insert_project(conn: &Connection, p: &Project) -> DbResult<()> {
    conn.execute(
        &format!("INSERT INTO projects ({PROJECT_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)"),
        params![
            p.id, p.slot, p.name, p.path, p.state.as_str(), p.blocked_reason, p.instructions,
            p.progress_summary, p.builder_session_id, p.tester_session_id,
            to_json(&p.allowed_commands), p.iteration_count, p.last_dispatch_at,
            p.current_activity, p.created_at
        ],
    )?;
    Ok(())
}

pub fn update_project(conn: &Connection, p: &Project) -> DbResult<()> {
    conn.execute(
        "UPDATE projects SET name=?2, path=?3, state=?4, blocked_reason=?5, instructions=?6,
           progress_summary=?7, builder_session_id=?8, tester_session_id=?9, allowed_commands=?10,
           iteration_count=?11, last_dispatch_at=?12, current_activity=?13
         WHERE id=?1",
        params![
            p.id, p.name, p.path, p.state.as_str(), p.blocked_reason, p.instructions,
            p.progress_summary, p.builder_session_id, p.tester_session_id,
            to_json(&p.allowed_commands), p.iteration_count, p.last_dispatch_at,
            p.current_activity
        ],
    )?;
    Ok(())
}

pub fn set_project_state(
    conn: &Connection,
    id: &str,
    state: ProjectState,
    reason: Option<&str>,
) -> DbResult<()> {
    conn.execute(
        "UPDATE projects SET state=?2, blocked_reason=?3 WHERE id=?1",
        params![id, state.as_str(), reason],
    )?;
    Ok(())
}

pub fn set_project_activity(conn: &Connection, id: &str, activity: Option<&str>) -> DbResult<()> {
    conn.execute("UPDATE projects SET current_activity=?2 WHERE id=?1", params![id, activity])?;
    Ok(())
}

pub fn get_project(conn: &Connection, id: &str) -> DbResult<Option<Project>> {
    conn.query_row(
        &format!("SELECT {PROJECT_COLS} FROM projects WHERE id = ?1"),
        [id],
        row_project,
    )
    .optional()
}

pub fn list_projects(conn: &Connection) -> DbResult<Vec<Project>> {
    let mut st = conn.prepare(&format!("SELECT {PROJECT_COLS} FROM projects ORDER BY slot"))?;
    let rows = st.query_map([], row_project)?;
    rows.collect()
}

pub fn delete_project(conn: &Connection, id: &str) -> DbResult<()> {
    conn.execute("DELETE FROM projects WHERE id = ?1", [id])?;
    Ok(())
}

// ---------- messages ----------

fn row_message(r: &Row) -> DbResult<Message> {
    Ok(Message {
        id: r.get(0)?,
        project_id: r.get(1)?,
        role: r.get(2)?,
        content: r.get(3)?,
        actions: json_val(r.get(4)?),
        metrics: json_val(r.get(5)?),
        created_at: r.get(6)?,
    })
}

/// Insert a message. Returns false if a message with the same client id
/// already exists (duplicate submit), in which case nothing is written.
pub fn insert_message(conn: &Connection, m: &Message, client_id: Option<&str>) -> DbResult<bool> {
    let n = conn.execute(
        "INSERT OR IGNORE INTO messages (id, project_id, role, content, actions, metrics, client_id, created_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            m.id, m.project_id, m.role, m.content,
            m.actions.as_ref().map(to_json), m.metrics.as_ref().map(to_json),
            client_id, m.created_at
        ],
    )?;
    Ok(n == 1)
}

pub fn update_message(conn: &Connection, m: &Message) -> DbResult<()> {
    conn.execute(
        "UPDATE messages SET content=?2, actions=?3, metrics=?4 WHERE id=?1",
        params![m.id, m.content, m.actions.as_ref().map(to_json), m.metrics.as_ref().map(to_json)],
    )?;
    Ok(())
}

pub fn list_messages(conn: &Connection, project_id: &str, limit: usize) -> DbResult<Vec<Message>> {
    let mut st = conn.prepare(
        "SELECT id, project_id, role, content, actions, metrics, created_at FROM
           (SELECT * FROM messages WHERE project_id = ?1 ORDER BY seq DESC LIMIT ?2)
         ORDER BY seq ASC",
    )?;
    let rows = st.query_map(params![project_id, limit as i64], row_message)?;
    rows.collect()
}

// ---------- PRD ----------

pub fn current_prd(conn: &Connection, project_id: &str) -> DbResult<Option<PrdVersion>> {
    conn.query_row(
        "SELECT project_id, version, content, author, change_note, created_at FROM prd_versions
         WHERE project_id = ?1 ORDER BY version DESC LIMIT 1",
        [project_id],
        |r| {
            Ok(PrdVersion {
                project_id: r.get(0)?,
                version: r.get(1)?,
                content: r.get(2)?,
                author: r.get(3)?,
                change_note: r.get(4)?,
                created_at: r.get(5)?,
            })
        },
    )
    .optional()
}

pub fn prd_version_number(conn: &Connection, project_id: &str) -> DbResult<i64> {
    conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM prd_versions WHERE project_id = ?1",
        [project_id],
        |r| r.get(0),
    )
}

pub fn list_prd_versions(conn: &Connection, project_id: &str) -> DbResult<Vec<PrdVersion>> {
    let mut st = conn.prepare(
        "SELECT project_id, version, '' , author, change_note, created_at FROM prd_versions
         WHERE project_id = ?1 ORDER BY version DESC",
    )?;
    let rows = st.query_map([project_id], |r| {
        Ok(PrdVersion {
            project_id: r.get(0)?,
            version: r.get(1)?,
            content: r.get(2)?,
            author: r.get(3)?,
            change_note: r.get(4)?,
            created_at: r.get(5)?,
        })
    })?;
    rows.collect()
}

pub fn get_prd_version(conn: &Connection, project_id: &str, version: i64) -> DbResult<Option<PrdVersion>> {
    conn.query_row(
        "SELECT project_id, version, content, author, change_note, created_at FROM prd_versions
         WHERE project_id = ?1 AND version = ?2",
        params![project_id, version],
        |r| {
            Ok(PrdVersion {
                project_id: r.get(0)?,
                version: r.get(1)?,
                content: r.get(2)?,
                author: r.get(3)?,
                change_note: r.get(4)?,
                created_at: r.get(5)?,
            })
        },
    )
    .optional()
}

/// Append a new PRD version; returns the new version number.
pub fn insert_prd(conn: &Connection, project_id: &str, content: &str, author: &str, note: &str) -> DbResult<i64> {
    let v = prd_version_number(conn, project_id)? + 1;
    conn.execute(
        "INSERT INTO prd_versions (project_id, version, content, author, change_note, created_at)
         VALUES (?1,?2,?3,?4,?5,?6)",
        params![project_id, v, content, author, note, now()],
    )?;
    Ok(v)
}

// ---------- tasks ----------

const TASK_COLS: &str = "id, project_id, key, title, description, acceptance_criteria, status, resume_status,
  priority, depends_on, test_first, test_phase, prd_version, attempts, identical_failures,
  last_failure_sig, notes, feedback, blocked_reason, validation_stale, pending_revision,
  interrupted, created_at, updated_at";

fn row_task(r: &Row) -> DbResult<Task> {
    Ok(Task {
        id: r.get(0)?,
        project_id: r.get(1)?,
        key: r.get(2)?,
        title: r.get(3)?,
        description: r.get(4)?,
        acceptance_criteria: json_vec(r.get(5)?),
        status: TaskStatus::parse(&r.get::<_, String>(6)?).unwrap_or(TaskStatus::Draft),
        resume_status: r.get::<_, Option<String>>(7)?.and_then(|s| TaskStatus::parse(&s)),
        priority: r.get(8)?,
        depends_on: json_vec(r.get(9)?),
        test_first: r.get::<_, i64>(10)? != 0,
        test_phase: TestPhase::parse(&r.get::<_, String>(11)?).unwrap_or(TestPhase::Validate),
        prd_version: r.get(12)?,
        attempts: r.get(13)?,
        identical_failures: r.get(14)?,
        last_failure_sig: r.get(15)?,
        notes: r.get(16)?,
        feedback: r.get(17)?,
        blocked_reason: r.get(18)?,
        validation_stale: r.get::<_, i64>(19)? != 0,
        pending_revision: json_val(r.get(20)?),
        interrupted: r.get::<_, i64>(21)? != 0,
        created_at: r.get(22)?,
        updated_at: r.get(23)?,
    })
}

pub fn insert_task(conn: &Connection, t: &Task) -> DbResult<()> {
    conn.execute(
        &format!("INSERT INTO tasks ({TASK_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24)"),
        params![
            t.id, t.project_id, t.key, t.title, t.description, to_json(&t.acceptance_criteria),
            t.status.as_str(), t.resume_status.map(|s| s.as_str()), t.priority, to_json(&t.depends_on),
            t.test_first as i64, t.test_phase.as_str(), t.prd_version, t.attempts, t.identical_failures,
            t.last_failure_sig, t.notes, t.feedback, t.blocked_reason, t.validation_stale as i64,
            t.pending_revision.as_ref().map(to_json), t.interrupted as i64, t.created_at, t.updated_at
        ],
    )?;
    Ok(())
}

pub fn update_task(conn: &Connection, t: &Task) -> DbResult<()> {
    conn.execute(
        "UPDATE tasks SET title=?2, description=?3, acceptance_criteria=?4, status=?5, resume_status=?6,
           priority=?7, depends_on=?8, test_first=?9, test_phase=?10, prd_version=?11, attempts=?12,
           identical_failures=?13, last_failure_sig=?14, notes=?15, feedback=?16, blocked_reason=?17,
           validation_stale=?18, pending_revision=?19, interrupted=?20, updated_at=?21
         WHERE id=?1",
        params![
            t.id, t.title, t.description, to_json(&t.acceptance_criteria), t.status.as_str(),
            t.resume_status.map(|s| s.as_str()), t.priority, to_json(&t.depends_on),
            t.test_first as i64, t.test_phase.as_str(), t.prd_version, t.attempts,
            t.identical_failures, t.last_failure_sig, t.notes, t.feedback, t.blocked_reason,
            t.validation_stale as i64, t.pending_revision.as_ref().map(to_json),
            t.interrupted as i64, now()
        ],
    )?;
    Ok(())
}

pub fn list_tasks(conn: &Connection, project_id: &str) -> DbResult<Vec<Task>> {
    let mut st = conn.prepare(&format!(
        "SELECT {TASK_COLS} FROM tasks WHERE project_id = ?1 ORDER BY priority ASC, created_at ASC, key ASC"
    ))?;
    let rows = st.query_map([project_id], row_task)?;
    rows.collect()
}

pub fn get_task(conn: &Connection, id: &str) -> DbResult<Option<Task>> {
    conn.query_row(&format!("SELECT {TASK_COLS} FROM tasks WHERE id = ?1"), [id], row_task).optional()
}

// ---------- runs ----------

const RUN_COLS: &str = "id, project_id, task_id, role, phase, status, session_id, pid, started_at, ended_at,
  exit_code, error, summary, handoff, prd_version, changed_files, fingerprint_before,
  fingerprint_after, activity";

fn row_run(r: &Row) -> DbResult<Run> {
    Ok(Run {
        id: r.get(0)?,
        project_id: r.get(1)?,
        task_id: r.get(2)?,
        role: Role::parse(&r.get::<_, String>(3)?).unwrap_or(Role::Builder),
        phase: r.get::<_, Option<String>>(4)?.and_then(|s| TestPhase::parse(&s)),
        status: RunStatus::parse(&r.get::<_, String>(5)?).unwrap_or(RunStatus::Failed),
        session_id: r.get(6)?,
        pid: r.get(7)?,
        started_at: r.get(8)?,
        ended_at: r.get(9)?,
        exit_code: r.get(10)?,
        error: r.get(11)?,
        summary: r.get(12)?,
        handoff: json_val(r.get(13)?),
        prd_version: r.get(14)?,
        changed_files: json_vec(r.get(15)?),
        fingerprint_before: r.get(16)?,
        fingerprint_after: r.get(17)?,
        activity: r.get(18)?,
    })
}

/// Claim a worker slot by inserting a run in `starting`. The partial unique
/// index rejects a second active worker for the same project, which is the
/// last line of defence against duplicate dispatches.
pub fn insert_run(conn: &Connection, r: &Run) -> DbResult<()> {
    conn.execute(
        &format!("INSERT INTO runs ({RUN_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)"),
        params![
            r.id, r.project_id, r.task_id, r.role.as_str(), r.phase.map(|p| p.as_str()),
            r.status.as_str(), r.session_id, r.pid, r.started_at, r.ended_at, r.exit_code, r.error,
            r.summary, r.handoff.as_ref().map(to_json), r.prd_version, to_json(&r.changed_files),
            r.fingerprint_before, r.fingerprint_after, r.activity
        ],
    )?;
    Ok(())
}

pub fn update_run(conn: &Connection, r: &Run) -> DbResult<()> {
    conn.execute(
        "UPDATE runs SET status=?2, session_id=?3, pid=?4, ended_at=?5, exit_code=?6, error=?7,
           summary=?8, handoff=?9, changed_files=?10, fingerprint_before=?11, fingerprint_after=?12,
           activity=?13
         WHERE id=?1",
        params![
            r.id, r.status.as_str(), r.session_id, r.pid, r.ended_at, r.exit_code, r.error,
            r.summary, r.handoff.as_ref().map(to_json), to_json(&r.changed_files),
            r.fingerprint_before, r.fingerprint_after, r.activity
        ],
    )?;
    Ok(())
}

pub fn set_run_activity(conn: &Connection, run_id: &str, activity: &str) -> DbResult<()> {
    conn.execute("UPDATE runs SET activity=?2 WHERE id=?1", params![run_id, activity])?;
    Ok(())
}

pub fn get_run(conn: &Connection, id: &str) -> DbResult<Option<Run>> {
    conn.query_row(&format!("SELECT {RUN_COLS} FROM runs WHERE id = ?1"), [id], row_run).optional()
}

pub fn list_runs(conn: &Connection, project_id: &str, limit: usize) -> DbResult<Vec<Run>> {
    let mut st = conn.prepare(&format!(
        "SELECT {RUN_COLS} FROM runs WHERE project_id = ?1 ORDER BY started_at DESC LIMIT ?2"
    ))?;
    let rows = st.query_map(params![project_id, limit as i64], row_run)?;
    rows.collect()
}

pub fn active_runs(conn: &Connection) -> DbResult<Vec<Run>> {
    let mut st = conn.prepare(&format!(
        "SELECT {RUN_COLS} FROM runs WHERE status IN ('starting','running') ORDER BY started_at"
    ))?;
    let rows = st.query_map([], row_run)?;
    rows.collect()
}

pub fn count_worker_runs_since(conn: &Connection, project_id: &str, since: &str) -> DbResult<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM runs WHERE project_id=?1 AND role IN ('builder','tester') AND started_at >= ?2",
        params![project_id, since],
        |r| r.get(0),
    )
}

// ---------- run events ----------

pub fn insert_run_event(conn: &Connection, run_id: &str, kind: &str, text: &str, raw: Option<&str>) -> DbResult<i64> {
    const MAX_RAW: usize = 64 * 1024;
    let raw = raw.map(|r| {
        if r.len() > MAX_RAW {
            let mut cut = MAX_RAW;
            while !r.is_char_boundary(cut) {
                cut -= 1;
            }
            format!("{}…[truncated {} bytes]", &r[..cut], r.len() - cut)
        } else {
            r.to_string()
        }
    });
    conn.execute(
        "INSERT INTO run_events (run_id, ts, kind, text, raw) VALUES (?1,?2,?3,?4,?5)",
        params![run_id, now(), kind, text, raw],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn list_run_events(conn: &Connection, run_id: &str, include_raw: bool, limit: usize) -> DbResult<Vec<RunEvent>> {
    let sql = if include_raw {
        "SELECT id, run_id, ts, kind, text, raw FROM (SELECT * FROM run_events WHERE run_id=?1 ORDER BY id DESC LIMIT ?2) ORDER BY id"
    } else {
        "SELECT id, run_id, ts, kind, text, NULL FROM (SELECT * FROM run_events WHERE run_id=?1 ORDER BY id DESC LIMIT ?2) ORDER BY id"
    };
    let mut st = conn.prepare(sql)?;
    let rows = st.query_map(params![run_id, limit as i64], |r| {
        Ok(RunEvent { id: r.get(0)?, run_id: r.get(1)?, ts: r.get(2)?, kind: r.get(3)?, text: r.get(4)?, raw: r.get(5)? })
    })?;
    rows.collect()
}

// ---------- evidence ----------

fn row_evidence(r: &Row) -> DbResult<Evidence> {
    Ok(Evidence {
        id: r.get(0)?,
        project_id: r.get(1)?,
        task_id: r.get(2)?,
        run_id: r.get(3)?,
        command: r.get(4)?,
        cwd: r.get(5)?,
        exit_code: r.get(6)?,
        passed: r.get::<_, i64>(7)? != 0,
        kind: r.get(8)?,
        output: r.get(9)?,
        artifacts: json_vec(r.get(10)?),
        observed: r.get::<_, i64>(11)? != 0,
        prd_version: r.get(12)?,
        fingerprint: r.get(13)?,
        stale: r.get::<_, i64>(14)? != 0,
        created_at: r.get(15)?,
    })
}

pub fn insert_evidence(conn: &Connection, e: &Evidence) -> DbResult<()> {
    conn.execute(
        "INSERT INTO evidence (id, project_id, task_id, run_id, command, cwd, exit_code, passed, kind, output,
           artifacts, observed, prd_version, fingerprint, stale, created_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
        params![
            e.id, e.project_id, e.task_id, e.run_id, e.command, e.cwd, e.exit_code, e.passed as i64,
            e.kind, e.output, to_json(&e.artifacts), e.observed as i64, e.prd_version, e.fingerprint,
            e.stale as i64, e.created_at
        ],
    )?;
    Ok(())
}

pub fn list_evidence(conn: &Connection, project_id: &str, limit: usize) -> DbResult<Vec<Evidence>> {
    let mut st = conn.prepare(
        "SELECT id, project_id, task_id, run_id, command, cwd, exit_code, passed, kind, output, artifacts,
           observed, prd_version, fingerprint, stale, created_at
         FROM evidence WHERE project_id = ?1 ORDER BY created_at DESC LIMIT ?2",
    )?;
    let rows = st.query_map(params![project_id, limit as i64], row_evidence)?;
    rows.collect()
}

/// Mark all non-stale evidence for a project stale (product code changed).
/// Returns how many rows changed.
pub fn mark_evidence_stale(conn: &Connection, project_id: &str, except_task: Option<&str>) -> DbResult<usize> {
    conn.execute(
        "UPDATE evidence SET stale = 1 WHERE project_id = ?1 AND stale = 0 AND (?2 IS NULL OR task_id IS NOT ?2)",
        params![project_id, except_task],
    )
}

// ---------- questions / decisions ----------

pub fn insert_question(conn: &Connection, project_id: &str, q: &str) -> DbResult<String> {
    let id = new_id();
    conn.execute(
        "INSERT INTO questions (id, project_id, question, status, created_at) VALUES (?1,?2,?3,'open',?4)",
        params![id, project_id, q, now()],
    )?;
    Ok(id)
}

pub fn open_questions(conn: &Connection, project_id: &str) -> DbResult<Vec<Question>> {
    let mut st = conn.prepare(
        "SELECT id, project_id, question, status, created_at FROM questions
         WHERE project_id = ?1 AND status = 'open' ORDER BY created_at",
    )?;
    let rows = st.query_map([project_id], |r| {
        Ok(Question { id: r.get(0)?, project_id: r.get(1)?, question: r.get(2)?, status: r.get(3)?, created_at: r.get(4)? })
    })?;
    rows.collect()
}

pub fn answer_all_questions(conn: &Connection, project_id: &str) -> DbResult<usize> {
    conn.execute("UPDATE questions SET status='answered' WHERE project_id=?1 AND status='open'", [project_id])
}

pub fn insert_decision(conn: &Connection, project_id: &str, kind: &str, text: &str) -> DbResult<()> {
    conn.execute(
        "INSERT INTO decisions (id, project_id, kind, text, created_at) VALUES (?1,?2,?3,?4,?5)",
        params![new_id(), project_id, kind, text, now()],
    )?;
    Ok(())
}

pub fn list_decisions(conn: &Connection, project_id: &str) -> DbResult<Vec<Decision>> {
    let mut st = conn.prepare(
        "SELECT id, project_id, kind, text, created_at FROM decisions WHERE project_id = ?1 ORDER BY created_at",
    )?;
    let rows = st.query_map([project_id], |r| {
        Ok(Decision { id: r.get(0)?, project_id: r.get(1)?, kind: r.get(2)?, text: r.get(3)?, created_at: r.get(4)? })
    })?;
    rows.collect()
}

// ---------- activity ----------

pub fn insert_activity(conn: &Connection, project_id: Option<&str>, level: &str, text: &str) -> DbResult<Activity> {
    let ts = now();
    conn.execute(
        "INSERT INTO activity (project_id, ts, level, text) VALUES (?1,?2,?3,?4)",
        params![project_id, ts, level, text],
    )?;
    Ok(Activity { id: conn.last_insert_rowid(), project_id: project_id.map(String::from), ts, level: level.into(), text: text.into() })
}

pub fn list_activity(conn: &Connection, project_id: Option<&str>, limit: usize) -> DbResult<Vec<Activity>> {
    let mut st = conn.prepare(
        "SELECT id, project_id, ts, level, text FROM
           (SELECT * FROM activity WHERE (?1 IS NULL OR project_id = ?1) ORDER BY id DESC LIMIT ?2)
         ORDER BY id",
    )?;
    let rows = st.query_map(params![project_id, limit as i64], |r| {
        Ok(Activity { id: r.get(0)?, project_id: r.get(1)?, ts: r.get(2)?, level: r.get(3)?, text: r.get(4)? })
    })?;
    rows.collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample_project(slot: i64, path: &str) -> Project {
        Project {
            id: new_id(),
            slot,
            name: format!("P{slot}"),
            path: path.into(),
            state: ProjectState::Idle,
            blocked_reason: None,
            instructions: String::new(),
            progress_summary: String::new(),
            builder_session_id: None,
            tester_session_id: None,
            allowed_commands: vec![],
            iteration_count: 0,
            last_dispatch_at: None,
            current_activity: None,
            created_at: now(),
        }
    }

    #[test]
    fn migrations_are_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.db");
        let c = open(&p).unwrap();
        assert_eq!(schema_version(&c).unwrap(), 3);
        drop(c);
        let c = open(&p).unwrap();
        assert_eq!(schema_version(&c).unwrap(), 3);
    }

    #[test]
    fn only_three_slots() {
        let c = open_memory().unwrap();
        for s in 0..3 {
            insert_project(&c, &sample_project(s, &format!("/tmp/p{s}"))).unwrap();
        }
        assert!(insert_project(&c, &sample_project(3, "/tmp/p3")).is_err());
        assert!(insert_project(&c, &sample_project(1, "/tmp/dup")).is_err(), "slot reuse rejected");
    }

    #[test]
    fn duplicate_client_message_ignored() {
        let c = open_memory().unwrap();
        let p = sample_project(0, "/tmp/a");
        insert_project(&c, &p).unwrap();
        let m = Message { id: new_id(), project_id: p.id.clone(), role: "user".into(), content: "hi".into(), actions: None, metrics: None, created_at: now() };
        assert!(insert_message(&c, &m, Some("c1")).unwrap());
        let m2 = Message { id: new_id(), ..m.clone() };
        assert!(!insert_message(&c, &m2, Some("c1")).unwrap());
        assert_eq!(list_messages(&c, &p.id, 50).unwrap().len(), 1);
    }

    #[test]
    fn one_active_worker_per_project_enforced_by_index() {
        let c = open_memory().unwrap();
        let p = sample_project(0, "/tmp/a");
        insert_project(&c, &p).unwrap();
        let mk = |role: Role| Run {
            id: new_id(), project_id: p.id.clone(), task_id: None, role, phase: None,
            status: RunStatus::Starting, session_id: None, pid: None, started_at: now(), ended_at: None,
            exit_code: None, error: None, summary: None, handoff: None, prd_version: 1,
            changed_files: vec![], fingerprint_before: None, fingerprint_after: None, activity: None,
        };
        insert_run(&c, &mk(Role::Builder)).unwrap();
        assert!(insert_run(&c, &mk(Role::Tester)).is_err(), "second active worker must be rejected");
    }

    #[test]
    fn prd_versions_increment() {
        let c = open_memory().unwrap();
        let p = sample_project(0, "/tmp/a");
        insert_project(&c, &p).unwrap();
        assert_eq!(insert_prd(&c, &p.id, "a", "orchestrator", "").unwrap(), 1);
        assert_eq!(insert_prd(&c, &p.id, "b", "user", "edit").unwrap(), 2);
        assert_eq!(current_prd(&c, &p.id).unwrap().unwrap().content, "b");
        assert_eq!(get_prd_version(&c, &p.id, 1).unwrap().unwrap().content, "a");
    }
}

/// Opt-in: BENCH_DB_COPY=<path to a COPY> cargo test migrate_a_copy -- --ignored --nocapture
#[cfg(test)]
#[test]
#[ignore]
fn migrate_a_copy() {
    let p = std::env::var("BENCH_DB_COPY").expect("set BENCH_DB_COPY");
    let c = open(std::path::Path::new(&p)).unwrap();
    let n = |sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap() };
    println!("schema={} projects={} messages={} attachments={}", n("SELECT max(version) FROM schema_migrations"), n("SELECT count(*) FROM projects"), n("SELECT count(*) FROM messages"), n("SELECT count(*) FROM attachments"));
}

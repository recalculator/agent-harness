//! Backend-owned task state machine. Pure functions over `Task` values so the
//! rules can be tested without a database or processes.

use crate::model::{Task, TaskStatus as S, TestPhase};
use std::collections::{HashMap, HashSet};

/// Allowed edges. Anything else is a bug or an invalid request.
pub fn can_transition(from: S, to: S) -> bool {
    use S::*;
    if from == to {
        return true;
    }
    match from {
        Draft => matches!(to, Queued | AwaitingTesting | Cancelled | Paused | Blocked),
        Queued => matches!(to, Building | Paused | Cancelled | Blocked | Draft | AwaitingTesting),
        Building => matches!(to, AwaitingTesting | NeedsFixes | Queued | Blocked | Paused | Cancelled),
        AwaitingTesting => matches!(to, Testing | Queued | Paused | Cancelled | Blocked | Draft),
        Testing => matches!(to, Passed | NeedsFixes | Queued | AwaitingTesting | Blocked | Paused | Cancelled),
        NeedsFixes => matches!(to, Building | Blocked | Paused | Cancelled | Queued),
        Passed => matches!(to, AwaitingTesting | Queued | Cancelled),
        Blocked => matches!(to, Queued | AwaitingTesting | NeedsFixes | Cancelled | Paused | Draft),
        Paused => matches!(to, Queued | AwaitingTesting | NeedsFixes | Cancelled | Draft | Blocked),
        Cancelled => matches!(to, Draft | Queued),
    }
}

pub fn set_status(task: &mut Task, to: S) -> Result<(), String> {
    if !can_transition(task.status, to) {
        return Err(format!(
            "task {} cannot move from {} to {}",
            task.key, task.status, to
        ));
    }
    task.status = to;
    if to != S::Blocked {
        task.blocked_reason = None;
    }
    Ok(())
}

/// The status a task enters when work starts on it.
pub fn initial_work_status(task: &Task) -> S {
    if task.test_first && task.test_phase == TestPhase::TestFirst {
        S::AwaitingTesting
    } else {
        S::Queued
    }
}

pub fn is_terminal(s: S) -> bool {
    matches!(s, S::Passed | S::Cancelled)
}

pub fn is_active(s: S) -> bool {
    matches!(s, S::Building | S::Testing)
}

pub fn deps_satisfied(task: &Task, all: &[Task]) -> bool {
    let by_id: HashMap<&str, &Task> = all.iter().map(|t| (t.id.as_str(), t)).collect();
    task.depends_on.iter().all(|d| {
        by_id
            .get(d.as_str())
            .map(|t| t.status == S::Passed || t.status == S::Cancelled)
            .unwrap_or(true)
    })
}

/// Work a scheduler may pick for this task, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkKind {
    Build,
    Test(TestPhase),
}

pub fn ready_work(task: &Task, all: &[Task]) -> Option<WorkKind> {
    if !deps_satisfied(task, all) {
        return None;
    }
    match task.status {
        S::Queued | S::NeedsFixes => Some(WorkKind::Build),
        S::AwaitingTesting => Some(WorkKind::Test(task.test_phase)),
        _ => None,
    }
}

/// Detect missing references and cycles. `deps` maps task key -> dependency keys.
pub fn validate_dependency_graph(deps: &HashMap<String, Vec<String>>) -> Result<(), String> {
    for (k, ds) in deps {
        for d in ds {
            if d == k {
                return Err(format!("task {k} depends on itself"));
            }
            if !deps.contains_key(d) {
                return Err(format!("task {k} depends on unknown task {d}"));
            }
        }
    }
    // DFS cycle detection.
    fn visit<'a>(
        k: &'a str,
        deps: &'a HashMap<String, Vec<String>>,
        stack: &mut Vec<&'a str>,
        done: &mut HashSet<&'a str>,
    ) -> Result<(), String> {
        if done.contains(k) {
            return Ok(());
        }
        if let Some(pos) = stack.iter().position(|s| *s == k) {
            let mut cyc: Vec<&str> = stack[pos..].to_vec();
            cyc.push(k);
            return Err(format!("dependency cycle: {}", cyc.join(" -> ")));
        }
        stack.push(k);
        for d in deps.get(k).into_iter().flatten() {
            visit(d, deps, stack, done)?;
        }
        stack.pop();
        done.insert(k);
        Ok(())
    }
    let mut done = HashSet::new();
    let mut keys: Vec<&String> = deps.keys().collect();
    keys.sort();
    for k in keys {
        visit(k, deps, &mut Vec::new(), &mut done)?;
    }
    Ok(())
}

// ---------- outcomes ----------

#[derive(Debug, Clone, PartialEq)]
pub enum BuilderOutcome {
    /// Builder finished a pass and handed off for testing.
    Handoff,
    /// Builder reported it cannot proceed.
    Blocked(String),
    /// The process failed (crash, nonzero exit without a usable handoff).
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum TesterVerdict {
    Pass,
    /// failure signature (stable hash of failures) + human feedback
    Fail { signature: String, feedback: String },
    /// Missing browsers, dependencies, credentials: not a product failure.
    SetupIssue(String),
    Blocked(String),
    /// Tester finished writing test-first tests.
    TestsWritten,
    Failed(String),
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_attempts: i64,
    pub max_identical_failures: i64,
}

pub fn apply_builder_outcome(task: &mut Task, outcome: &BuilderOutcome, limits: Limits) {
    match outcome {
        BuilderOutcome::Handoff => {
            task.test_phase = TestPhase::Validate;
            task.status = S::AwaitingTesting;
            task.interrupted = false;
        }
        BuilderOutcome::Blocked(reason) => {
            task.status = S::Blocked;
            task.blocked_reason = Some(format!("Builder blocked: {reason}"));
        }
        BuilderOutcome::Failed(err) => {
            task.attempts += 1;
            if task.attempts >= limits.max_attempts {
                task.status = S::Blocked;
                task.blocked_reason = Some(format!(
                    "Builder failed {} times; last error: {err}",
                    task.attempts
                ));
            } else {
                task.status = if task.feedback.is_empty() { S::Queued } else { S::NeedsFixes };
            }
        }
    }
}

pub fn apply_tester_verdict(task: &mut Task, verdict: &TesterVerdict, limits: Limits) {
    match verdict {
        TesterVerdict::Pass => {
            task.status = S::Passed;
            task.validation_stale = false;
            task.feedback.clear();
            task.identical_failures = 0;
            task.last_failure_sig = None;
            task.interrupted = false;
        }
        TesterVerdict::TestsWritten => {
            task.test_phase = TestPhase::Validate;
            task.status = S::Queued;
            task.interrupted = false;
        }
        TesterVerdict::Fail { signature, feedback } => {
            task.attempts += 1;
            if task.last_failure_sig.as_deref() == Some(signature.as_str()) {
                task.identical_failures += 1;
            } else {
                task.identical_failures = 1;
            }
            task.last_failure_sig = Some(signature.clone());
            task.feedback = feedback.clone();
            if task.identical_failures >= limits.max_identical_failures + 1 {
                task.status = S::Blocked;
                task.blocked_reason = Some(format!(
                    "Same test failure repeated {} times. Needs your input.",
                    task.identical_failures
                ));
            } else if task.attempts >= limits.max_attempts {
                task.status = S::Blocked;
                task.blocked_reason = Some(format!(
                    "Still failing after {} fix attempts. Needs your input.",
                    task.attempts
                ));
            } else {
                task.status = S::NeedsFixes;
            }
        }
        TesterVerdict::SetupIssue(reason) => {
            task.status = S::Blocked;
            task.blocked_reason = Some(format!("Test setup issue: {reason}"));
        }
        TesterVerdict::Blocked(reason) => {
            task.status = S::Blocked;
            task.blocked_reason = Some(format!("Tester blocked: {reason}"));
        }
        TesterVerdict::Failed(err) => {
            task.attempts += 1;
            if task.attempts >= limits.max_attempts {
                task.status = S::Blocked;
                task.blocked_reason = Some(format!("Tester run failed repeatedly: {err}"));
            } else {
                task.status = S::AwaitingTesting;
            }
        }
    }
}

/// Return a task whose run was stopped, interrupted, or usage-limited to the
/// queue it came from. Never marks anything as complete.
pub fn return_to_queue(task: &mut Task, mark_interrupted: bool) {
    task.status = match task.status {
        S::Building => {
            if task.feedback.is_empty() { S::Queued } else { S::NeedsFixes }
        }
        S::Testing => S::AwaitingTesting,
        other => other,
    };
    if mark_interrupted {
        task.interrupted = true;
    }
}

pub fn pause(task: &mut Task) {
    if matches!(task.status, S::Queued | S::AwaitingTesting | S::NeedsFixes) {
        task.resume_status = Some(task.status);
        task.status = S::Paused;
    }
}

pub fn unpause(task: &mut Task) {
    if task.status == S::Paused {
        task.status = task.resume_status.take().unwrap_or(S::Queued);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::model::now;

    pub fn task(key: &str, status: S) -> Task {
        Task {
            id: format!("id-{key}"),
            project_id: "p".into(),
            key: key.into(),
            title: key.into(),
            description: String::new(),
            acceptance_criteria: vec![],
            status,
            resume_status: None,
            priority: 2,
            depends_on: vec![],
            test_first: false,
            test_phase: TestPhase::Validate,
            prd_version: 1,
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
        }
    }

    const L: Limits = Limits { max_attempts: 3, max_identical_failures: 2 };

    #[test]
    fn invalid_transitions_rejected() {
        let mut t = task("T1", S::Draft);
        assert!(set_status(&mut t, S::Passed).is_err(), "draft cannot jump to passed");
        assert!(set_status(&mut t, S::Testing).is_err());
        assert!(set_status(&mut t, S::Queued).is_ok());
        assert!(set_status(&mut t, S::Building).is_ok());
        assert!(set_status(&mut t, S::Passed).is_err(), "building must go through testing");
    }

    #[test]
    fn dependencies_gate_work() {
        let a = task("A", S::Building);
        let mut b = task("B", S::Queued);
        b.depends_on = vec![a.id.clone()];
        let all = vec![a.clone(), b.clone()];
        assert_eq!(ready_work(&b, &all), None);
        let mut a2 = a.clone();
        a2.status = S::Passed;
        let all = vec![a2, b.clone()];
        assert_eq!(ready_work(&b, &all), Some(WorkKind::Build));
    }

    #[test]
    fn cycle_detection() {
        let mut g = HashMap::new();
        g.insert("A".to_string(), vec!["B".to_string()]);
        g.insert("B".to_string(), vec!["C".to_string()]);
        g.insert("C".to_string(), vec!["A".to_string()]);
        assert!(validate_dependency_graph(&g).unwrap_err().contains("cycle"));
        g.insert("C".to_string(), vec![]);
        assert!(validate_dependency_graph(&g).is_ok());
        g.insert("D".to_string(), vec!["Z".to_string()]);
        assert!(validate_dependency_graph(&g).unwrap_err().contains("unknown"));
    }

    #[test]
    fn test_first_flow() {
        let mut t = task("T", S::Draft);
        t.test_first = true;
        t.test_phase = TestPhase::TestFirst;
        assert_eq!(initial_work_status(&t), S::AwaitingTesting);
        t.status = S::Testing;
        apply_tester_verdict(&mut t, &TesterVerdict::TestsWritten, L);
        assert_eq!(t.status, S::Queued);
        assert_eq!(t.test_phase, TestPhase::Validate);
    }

    #[test]
    fn repeated_identical_failure_blocks_without_infinite_loop() {
        let mut t = task("T", S::Testing);
        let lim = Limits { max_attempts: 10, max_identical_failures: 2 };
        let fail = TesterVerdict::Fail { signature: "sig".into(), feedback: "x fails".into() };
        apply_tester_verdict(&mut t, &fail, lim);
        assert_eq!(t.status, S::NeedsFixes);
        t.status = S::Testing;
        apply_tester_verdict(&mut t, &fail, lim);
        assert_eq!(t.status, S::NeedsFixes);
        t.status = S::Testing;
        apply_tester_verdict(&mut t, &fail, lim);
        assert_eq!(t.status, S::Blocked, "third identical failure blocks");
        assert!(t.blocked_reason.unwrap().contains("Same test failure"));
    }

    #[test]
    fn attempt_limit_blocks() {
        let mut t = task("T", S::Testing);
        for i in 0..3 {
            t.status = S::Testing;
            let v = TesterVerdict::Fail { signature: format!("s{i}"), feedback: "f".into() };
            apply_tester_verdict(&mut t, &v, L);
        }
        assert_eq!(t.status, S::Blocked);
    }

    #[test]
    fn pass_clears_feedback_and_stale() {
        let mut t = task("T", S::Testing);
        t.feedback = "old".into();
        t.validation_stale = true;
        apply_tester_verdict(&mut t, &TesterVerdict::Pass, L);
        assert_eq!(t.status, S::Passed);
        assert!(t.feedback.is_empty() && !t.validation_stale);
    }

    #[test]
    fn interrupted_work_returns_to_queue_not_done() {
        let mut t = task("T", S::Building);
        return_to_queue(&mut t, true);
        assert_eq!(t.status, S::Queued);
        assert!(t.interrupted);
        let mut t = task("T", S::Testing);
        return_to_queue(&mut t, true);
        assert_eq!(t.status, S::AwaitingTesting);
        let mut t = task("T", S::Building);
        t.feedback = "fix it".into();
        return_to_queue(&mut t, false);
        assert_eq!(t.status, S::NeedsFixes);
    }

    #[test]
    fn pause_and_resume_preserve_queue() {
        let mut t = task("T", S::AwaitingTesting);
        pause(&mut t);
        assert_eq!(t.status, S::Paused);
        unpause(&mut t);
        assert_eq!(t.status, S::AwaitingTesting);
    }

    #[test]
    fn setup_issue_is_not_a_pass() {
        let mut t = task("T", S::Testing);
        apply_tester_verdict(&mut t, &TesterVerdict::SetupIssue("browsers missing".into()), L);
        assert_eq!(t.status, S::Blocked);
    }
}

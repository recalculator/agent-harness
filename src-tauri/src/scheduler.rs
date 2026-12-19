//! Global scheduling across the three project slots. `plan` is a pure
//! function: given a snapshot it decides which worker runs to start now and
//! why each project is waiting. The engine loop applies the decisions.

use crate::model::{ProjectState, Role, Task, TestPhase};
use crate::task_state::{ready_work, WorkKind};
use serde::Serialize;
use std::path::{Component, Path};

#[derive(Debug, Clone)]
pub struct ProjectSnapshot {
    pub id: String,
    pub path: String,
    pub state: ProjectState,
    pub last_dispatch_at: Option<String>,
    pub tasks: Vec<Task>,
    /// Role of the project's active Claude worker, if any.
    pub active_worker: Option<Role>,
    pub runs_this_session: i64,
    pub has_open_questions: bool,
}

#[derive(Debug, Clone, Default)]
pub struct GlobalSnapshot {
    pub active_claude: usize,
    pub active_testers: usize,
    pub claude_hold: bool,
    pub paused_all: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct SchedLimits {
    pub max_claude: usize,
    pub max_testers: usize,
    pub max_runs_per_project: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dispatch {
    pub project_id: String,
    pub task_id: String,
    pub role: Role,
    pub phase: Option<TestPhase>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "detail")]
pub enum Waiting {
    /// Project has an active worker.
    Working,
    ClaudeSlot,
    TesterSlot,
    ClaudeUsage,
    Dependencies,
    Clarification,
    WorkspaceOverlap(String),
    IterationLimit,
    Paused,
    NothingQueued,
}

#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub dispatches: Vec<Dispatch>,
    pub waiting: Vec<(String, Waiting)>,
}

/// Component-wise path containment check: `/a/b` overlaps `/a/b/c` but not `/a/bc`.
pub fn paths_overlap(a: &str, b: &str) -> bool {
    let ca: Vec<Component> = Path::new(a).components().collect();
    let cb: Vec<Component> = Path::new(b).components().collect();
    let n = ca.len().min(cb.len());
    ca[..n] == cb[..n]
}

pub fn plan(projects: &[ProjectSnapshot], global: &GlobalSnapshot, limits: SchedLimits) -> Plan {
    let mut out = Plan::default();
    let mut claude_free = limits.max_claude.saturating_sub(global.active_claude);
    let mut tester_free = limits.max_testers.saturating_sub(global.active_testers);

    // Paths that are busy (active worker) or newly claimed in this plan.
    let mut busy_paths: Vec<(String, String)> = projects
        .iter()
        .filter(|p| p.active_worker.is_some())
        .map(|p| (p.id.clone(), p.path.clone()))
        .collect();

    // Fairness: least recently dispatched first; never-dispatched first of all.
    let mut order: Vec<&ProjectSnapshot> = projects.iter().collect();
    order.sort_by(|a, b| match (&a.last_dispatch_at, &b.last_dispatch_at) {
        (None, None) => a.id.cmp(&b.id),
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (Some(x), Some(y)) => x.cmp(y).then(a.id.cmp(&b.id)),
    });

    for p in order {
        if p.active_worker.is_some() {
            out.waiting.push((p.id.clone(), Waiting::Working));
            continue;
        }
        if p.state != ProjectState::Running {
            if p.state == ProjectState::Paused {
                out.waiting.push((p.id.clone(), Waiting::Paused));
            }
            continue;
        }
        if global.paused_all {
            out.waiting.push((p.id.clone(), Waiting::Paused));
            continue;
        }

        // Candidate work, best first: priority, then key order.
        let mut candidates: Vec<(&Task, WorkKind)> = p
            .tasks
            .iter()
            .filter_map(|t| ready_work(t, &p.tasks).map(|w| (t, w)))
            .collect();
        candidates.sort_by(|(a, _), (b, _)| a.priority.cmp(&b.priority).then(a.created_at.cmp(&b.created_at)).then(a.key.cmp(&b.key)));

        if candidates.is_empty() {
            let pending = p.tasks.iter().any(|t| {
                matches!(
                    t.status,
                    crate::model::TaskStatus::Queued
                        | crate::model::TaskStatus::NeedsFixes
                        | crate::model::TaskStatus::AwaitingTesting
                )
            });
            let reason = if pending {
                Waiting::Dependencies
            } else if p.has_open_questions {
                Waiting::Clarification
            } else {
                Waiting::NothingQueued
            };
            out.waiting.push((p.id.clone(), reason));
            continue;
        }
        if p.runs_this_session >= limits.max_runs_per_project {
            out.waiting.push((p.id.clone(), Waiting::IterationLimit));
            continue;
        }
        if global.claude_hold {
            out.waiting.push((p.id.clone(), Waiting::ClaudeUsage));
            continue;
        }
        if let Some((other, _)) = busy_paths.iter().find(|(id, path)| id != &p.id && paths_overlap(path, &p.path)) {
            out.waiting.push((p.id.clone(), Waiting::WorkspaceOverlap(other.clone())));
            continue;
        }
        if claude_free == 0 {
            out.waiting.push((p.id.clone(), Waiting::ClaudeSlot));
            continue;
        }

        let mut chosen = None;
        let mut blocked_on_tester = false;
        for (t, w) in &candidates {
            match w {
                WorkKind::Build => {
                    chosen = Some(Dispatch { project_id: p.id.clone(), task_id: t.id.clone(), role: Role::Builder, phase: None });
                    break;
                }
                WorkKind::Test(phase) => {
                    if tester_free > 0 {
                        chosen = Some(Dispatch { project_id: p.id.clone(), task_id: t.id.clone(), role: Role::Tester, phase: Some(*phase) });
                        break;
                    }
                    blocked_on_tester = true;
                }
            }
        }
        match chosen {
            Some(d) => {
                claude_free -= 1;
                if d.role == Role::Tester {
                    tester_free -= 1;
                }
                busy_paths.push((p.id.clone(), p.path.clone()));
                out.dispatches.push(d);
            }
            None if blocked_on_tester => out.waiting.push((p.id.clone(), Waiting::TesterSlot)),
            None => out.waiting.push((p.id.clone(), Waiting::NothingQueued)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TaskStatus as S;
    use crate::task_state::tests::task;

    fn proj(id: &str, path: &str, tasks: Vec<Task>) -> ProjectSnapshot {
        ProjectSnapshot {
            id: id.into(),
            path: path.into(),
            state: ProjectState::Running,
            last_dispatch_at: None,
            tasks,
            active_worker: None,
            runs_this_session: 0,
            has_open_questions: false,
        }
    }

    const LIM: SchedLimits = SchedLimits { max_claude: 2, max_testers: 1, max_runs_per_project: 40 };

    #[test]
    fn global_claude_limit_respected() {
        let ps = vec![
            proj("a", "/w/a", vec![task("A1", S::Queued)]),
            proj("b", "/w/b", vec![task("B1", S::Queued)]),
            proj("c", "/w/c", vec![task("C1", S::Queued)]),
        ];
        let p = plan(&ps, &GlobalSnapshot::default(), LIM);
        assert_eq!(p.dispatches.len(), 2);
        assert!(p.waiting.iter().any(|(_, w)| *w == Waiting::ClaudeSlot));
    }

    #[test]
    fn only_one_tester_globally() {
        let ps = vec![
            proj("a", "/w/a", vec![task("A1", S::AwaitingTesting)]),
            proj("b", "/w/b", vec![task("B1", S::AwaitingTesting)]),
        ];
        let p = plan(&ps, &GlobalSnapshot::default(), LIM);
        assert_eq!(p.dispatches.len(), 1);
        assert_eq!(p.dispatches[0].role, Role::Tester);
        assert!(p.waiting.iter().any(|(_, w)| *w == Waiting::TesterSlot));
    }

    #[test]
    fn tester_busy_falls_back_to_build_work() {
        let ps = vec![proj("a", "/w/a", vec![task("A1", S::AwaitingTesting), task("A2", S::Queued)])];
        let g = GlobalSnapshot { active_testers: 1, active_claude: 1, ..Default::default() };
        let p = plan(&ps, &g, LIM);
        assert_eq!(p.dispatches.len(), 1);
        assert_eq!(p.dispatches[0].role, Role::Builder);
    }

    #[test]
    fn no_two_workers_in_one_project() {
        let mut a = proj("a", "/w/a", vec![task("A1", S::Queued), task("A2", S::Queued)]);
        a.active_worker = Some(Role::Builder);
        let p = plan(&[a], &GlobalSnapshot { active_claude: 1, ..Default::default() }, LIM);
        assert!(p.dispatches.is_empty());
        let a = proj("a", "/w/a", vec![task("A1", S::Queued), task("A2", S::AwaitingTesting)]);
        let p = plan(&[a], &GlobalSnapshot::default(), LIM);
        assert_eq!(p.dispatches.len(), 1, "one dispatch per project per round");
    }

    #[test]
    fn paused_project_does_not_block_others() {
        let mut a = proj("a", "/w/a", vec![task("A1", S::Queued)]);
        a.state = ProjectState::Paused;
        let b = proj("b", "/w/b", vec![task("B1", S::Queued)]);
        let p = plan(&[a, b], &GlobalSnapshot::default(), LIM);
        assert_eq!(p.dispatches.len(), 1);
        assert_eq!(p.dispatches[0].project_id, "b");
    }

    #[test]
    fn fairness_prefers_least_recently_dispatched() {
        let mut a = proj("a", "/w/a", vec![task("A1", S::Queued)]);
        a.last_dispatch_at = Some("2026-01-01T00:00:02Z".into());
        let mut b = proj("b", "/w/b", vec![task("B1", S::Queued)]);
        b.last_dispatch_at = Some("2026-01-01T00:00:01Z".into());
        let lim = SchedLimits { max_claude: 1, ..LIM };
        let p = plan(&[a, b], &GlobalSnapshot::default(), lim);
        assert_eq!(p.dispatches[0].project_id, "b");
    }

    #[test]
    fn overlapping_workspaces_never_run_together() {
        let mut a = proj("a", "/w/app", vec![task("A1", S::Queued)]);
        a.active_worker = Some(Role::Builder);
        let b = proj("b", "/w/app/packages/ui", vec![task("B1", S::Queued)]);
        let p = plan(&[a, b], &GlobalSnapshot { active_claude: 1, ..Default::default() }, LIM);
        assert!(p.dispatches.is_empty());
        assert!(matches!(p.waiting.iter().find(|(id, _)| id == "b").unwrap().1, Waiting::WorkspaceOverlap(_)));
        // Two new overlapping projects in the same round: only one starts.
        let a = proj("a", "/w/app", vec![task("A1", S::Queued)]);
        let b = proj("b", "/w/app", vec![task("B1", S::Queued)]);
        assert_eq!(plan(&[a, b], &GlobalSnapshot::default(), LIM).dispatches.len(), 1);
    }

    #[test]
    fn path_overlap_is_component_wise() {
        assert!(paths_overlap("/a/b", "/a/b/c"));
        assert!(paths_overlap("/a/b", "/a/b"));
        assert!(!paths_overlap("/a/b", "/a/bc"));
        assert!(!paths_overlap("/a/b c", "/a/b"));
    }

    #[test]
    fn usage_hold_stops_claude_dispatch() {
        let ps = vec![proj("a", "/w/a", vec![task("A1", S::Queued)])];
        let p = plan(&ps, &GlobalSnapshot { claude_hold: true, ..Default::default() }, LIM);
        assert!(p.dispatches.is_empty());
        assert_eq!(p.waiting[0].1, Waiting::ClaudeUsage);
    }

    #[test]
    fn iteration_limit_stops_dispatch() {
        let mut a = proj("a", "/w/a", vec![task("A1", S::Queued)]);
        a.runs_this_session = 40;
        let p = plan(&[a], &GlobalSnapshot::default(), LIM);
        assert!(p.dispatches.is_empty());
        assert_eq!(p.waiting[0].1, Waiting::IterationLimit);
    }

    #[test]
    fn dependency_wait_reported() {
        let a1 = task("A1", S::Blocked);
        let mut a2 = task("A2", S::Queued);
        a2.depends_on = vec![a1.id.clone()];
        let p = plan(&[proj("a", "/w/a", vec![a1, a2])], &GlobalSnapshot::default(), LIM);
        assert!(p.dispatches.is_empty());
        assert_eq!(p.waiting[0].1, Waiting::Dependencies);
    }
}

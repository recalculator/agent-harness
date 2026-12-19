//! Ownership tracking and termination of child processes.
//!
//! Every worker is spawned in its own process group. While it runs we
//! periodically record its descendants (tools such as dev servers sometimes
//! start their own groups or detach). On stop we signal the worker's group and
//! every recorded descendant; after a normal exit we clean up recorded
//! descendants that are still alive. We only ever signal PIDs we recorded as
//! descendants of a process we spawned, and we re-check the command name
//! before signalling to avoid hitting a reused PID.

use std::collections::HashMap;
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub pid: i32,
    pub ppid: i32,
    pub pgid: i32,
    pub comm: String,
}

pub fn parse_ps(output: &str) -> Vec<ProcInfo> {
    output
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let pid = it.next()?.parse().ok()?;
            let ppid = it.next()?.parse().ok()?;
            let pgid = it.next()?.parse().ok()?;
            let comm: String = it.collect::<Vec<_>>().join(" ");
            Some(ProcInfo { pid, ppid, pgid, comm })
        })
        .collect()
}

pub fn process_table() -> Vec<ProcInfo> {
    match Command::new("/bin/ps").args(["-A", "-o", "pid=,ppid=,pgid=,comm="]).output() {
        Ok(o) => parse_ps(&String::from_utf8_lossy(&o.stdout)),
        Err(_) => vec![],
    }
}

pub fn descendants(root: i32, table: &[ProcInfo]) -> Vec<ProcInfo> {
    let mut children: HashMap<i32, Vec<&ProcInfo>> = HashMap::new();
    for p in table {
        children.entry(p.ppid).or_default().push(p);
    }
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(pid) = stack.pop() {
        if let Some(kids) = children.get(&pid) {
            for k in kids {
                if k.pid != root && !out.iter().any(|o: &ProcInfo| o.pid == k.pid) {
                    out.push((*k).clone());
                    stack.push(k.pid);
                }
            }
        }
    }
    out
}

fn own_pgid() -> i32 {
    unsafe { libc::getpgrp() }
}

pub fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Tracks one spawned worker and everything it starts.
#[derive(Debug, Clone)]
pub struct Tracker {
    pub root: i32,
    pub known: HashMap<i32, String>,
}

impl Tracker {
    pub fn new(root: i32) -> Self {
        Tracker { root, known: HashMap::new() }
    }

    pub fn refresh_from(&mut self, table: &[ProcInfo]) {
        for d in descendants(self.root, table) {
            self.known.entry(d.pid).or_insert(d.comm);
        }
    }

    pub fn refresh(&mut self) {
        let t = process_table();
        self.refresh_from(&t);
    }

    /// PIDs we recorded that are still alive and still run the same command.
    pub fn live_known(&self) -> Vec<i32> {
        let table = process_table();
        self.known
            .iter()
            .filter(|(pid, comm)| table.iter().any(|p| p.pid == **pid && &p.comm == *comm))
            .map(|(pid, _)| *pid)
            .collect()
    }

    fn signal_all(&self, sig: i32) {
        let me = own_pgid();
        unsafe {
            // The worker's own group (it is the leader: pgid == root pid).
            if self.root > 1 && self.root != me {
                libc::killpg(self.root, sig);
            }
        }
        for pid in self.live_known() {
            if pid > 1 {
                unsafe {
                    libc::kill(pid, sig);
                }
            }
        }
    }

    /// SIGTERM, wait up to `grace`, then SIGKILL anything left.
    pub fn terminate(&mut self, grace: Duration) {
        self.refresh();
        self.signal_all(libc::SIGTERM);
        let deadline = std::time::Instant::now() + grace;
        while std::time::Instant::now() < deadline {
            if !alive(self.root) && self.live_known().is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        self.signal_all(libc::SIGKILL);
    }

    /// After the worker exited normally: stop recorded descendants that it
    /// left running (dev servers, browsers). Returns how many were signalled.
    pub fn cleanup_leftovers(&self, grace: Duration) -> usize {
        let left = self.live_known();
        if left.is_empty() {
            return 0;
        }
        for pid in &left {
            unsafe {
                libc::kill(*pid, libc::SIGTERM);
            }
        }
        let deadline = std::time::Instant::now() + grace;
        while std::time::Instant::now() < deadline && left.iter().any(|p| alive(*p)) {
            std::thread::sleep(Duration::from_millis(100));
        }
        for pid in self.live_known() {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
        left.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_walk_tree() {
        let ps = "  10   1  10 claude\n  11  10  10 node\n  12  11  12 npm run dev\n  13   1  13 unrelated\n";
        let t = parse_ps(ps);
        assert_eq!(t.len(), 4);
        assert_eq!(t[2].comm, "npm run dev");
        let d: Vec<i32> = descendants(10, &t).iter().map(|p| p.pid).collect();
        assert!(d.contains(&11) && d.contains(&12));
        assert!(!d.contains(&13), "unrelated process never included");
    }

    #[test]
    fn terminates_group_and_detached_descendant() {
        use std::os::unix::process::CommandExt;
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("child.pid");
        // Parent shell starts a grandchild in a NEW process group (like a
        // detached dev server) and then waits.
        let script = format!(
            "perl -e 'setpgrp(0,0); exec \"sleep\", \"300\"' & echo $! > '{}'; wait",
            pidfile.display()
        );
        let mut child = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(&script)
            .process_group(0)
            .spawn()
            .unwrap();
        let root = child.id() as i32;
        let mut tr = Tracker::new(root);
        let mut grandchild = 0;
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(100));
            tr.refresh();
            if let Ok(s) = std::fs::read_to_string(&pidfile) {
                grandchild = s.trim().parse().unwrap_or(0);
                if grandchild > 0 && tr.known.contains_key(&grandchild) {
                    break;
                }
            }
        }
        assert!(grandchild > 0 && alive(grandchild), "grandchild running");
        assert!(tr.known.contains_key(&grandchild), "tracked descendant");
        tr.terminate(Duration::from_secs(3));
        let _ = child.wait();
        std::thread::sleep(Duration::from_millis(200));
        assert!(!alive(grandchild), "detached grandchild was terminated");
    }
}

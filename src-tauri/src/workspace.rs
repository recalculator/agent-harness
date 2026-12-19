//! Read-only inspection of a project folder: instructions, scripts, test
//! tooling, and a cheap file snapshot used to detect changes between runs.
//! Nothing here writes to the project.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const IGNORED_DIRS: &[&str] = &[
    ".git", "node_modules", "target", "dist", "build", ".next", ".venv", "venv", "__pycache__",
    "test-results", "playwright-report", ".turbo", ".cache", "coverage", "DerivedData", ".build",
    ".svelte-kit", ".parcel-cache", "Pods",
];
const MAX_FILES: usize = 40_000;

#[derive(Debug, Clone, Serialize, Default)]
pub struct WorkspaceInfo {
    pub path: String,
    pub exists: bool,
    pub is_empty: bool,
    pub is_git: bool,
    pub git_branch: Option<String>,
    pub uncommitted_changes: Option<usize>,
    pub instruction_files: Vec<String>,
    pub instructions_excerpt: String,
    pub package_manager: Option<String>,
    pub scripts: BTreeMap<String, String>,
    pub detected_stack: Vec<String>,
    pub has_playwright: bool,
    pub test_hints: Vec<String>,
}

fn read_trunc(p: &Path, max: usize) -> Option<String> {
    let s = std::fs::read_to_string(p).ok()?;
    Some(crate::claude::stream::truncate(&s, max))
}

pub fn inspect(path: &str) -> WorkspaceInfo {
    let root = Path::new(path);
    let mut info = WorkspaceInfo { path: path.into(), ..Default::default() };
    info.exists = root.is_dir();
    if !info.exists {
        return info;
    }
    info.is_empty = std::fs::read_dir(root).map(|mut d| d.next().is_none()).unwrap_or(true);
    info.is_git = root.join(".git").exists();
    if info.is_git {
        if let Ok(o) = std::process::Command::new("git").args(["-C", path, "rev-parse", "--abbrev-ref", "HEAD"]).output() {
            if o.status.success() {
                info.git_branch = Some(String::from_utf8_lossy(&o.stdout).trim().to_string());
            }
        }
        if let Ok(o) = std::process::Command::new("git").args(["-C", path, "status", "--porcelain"]).output() {
            if o.status.success() {
                info.uncommitted_changes = Some(String::from_utf8_lossy(&o.stdout).lines().count());
            }
        }
    }
    let mut excerpt = String::new();
    for f in ["AGENTS.md", "CLAUDE.md", ".claude/CLAUDE.md", "CONTRIBUTING.md", "README.md"] {
        let p = root.join(f);
        if p.is_file() {
            info.instruction_files.push(f.to_string());
            if excerpt.len() < 2400 && f != "README.md" {
                if let Some(t) = read_trunc(&p, 1200) {
                    excerpt.push_str(&format!("--- {f} ---\n{t}\n"));
                }
            }
        }
    }
    if excerpt.is_empty() {
        if let Some(t) = read_trunc(&root.join("README.md"), 800) {
            excerpt = format!("--- README.md ---\n{t}\n");
        }
    }
    info.instructions_excerpt = excerpt;

    if let Some(pkg) = std::fs::read_to_string(root.join("package.json")).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) {
        info.detected_stack.push("node".into());
        if let Some(scripts) = pkg.get("scripts").and_then(|s| s.as_object()) {
            for (k, v) in scripts.iter().take(30) {
                info.scripts.insert(k.clone(), v.as_str().unwrap_or("").to_string());
            }
        }
        let deps = |k: &str| pkg.get(k).and_then(|d| d.as_object()).cloned().unwrap_or_default();
        let all: Vec<String> = deps("dependencies").keys().chain(deps("devDependencies").keys()).cloned().collect();
        for (dep, label) in [("react", "react"), ("vue", "vue"), ("svelte", "svelte"), ("next", "next.js"), ("vite", "vite"), ("vitest", "vitest"), ("jest", "jest"), ("@playwright/test", "playwright"), ("typescript", "typescript")] {
            if all.iter().any(|d| d == dep) {
                info.detected_stack.push(label.into());
            }
        }
        info.has_playwright = all.iter().any(|d| d == "@playwright/test");
        info.package_manager = Some(
            if root.join("pnpm-lock.yaml").exists() { "pnpm" }
            else if root.join("yarn.lock").exists() { "yarn" }
            else if root.join("bun.lockb").exists() || root.join("bun.lock").exists() { "bun" }
            else { "npm" }.into(),
        );
    }
    if root.join("playwright.config.ts").exists() || root.join("playwright.config.js").exists() {
        info.has_playwright = true;
        info.test_hints.push("playwright config present".into());
    }
    for (file, label, hint) in [
        ("Cargo.toml", "rust", "cargo test"),
        ("pyproject.toml", "python", "pytest"),
        ("requirements.txt", "python", "pytest"),
        ("go.mod", "go", "go test ./..."),
        ("Package.swift", "swift", "swift test"),
    ] {
        if root.join(file).exists() {
            if !info.detected_stack.contains(&label.to_string()) {
                info.detected_stack.push(label.into());
            }
            info.test_hints.push(hint.into());
        }
    }
    if let Some(t) = info.scripts.get("test") {
        info.test_hints.insert(0, format!("{} test ({t})", info.package_manager.clone().unwrap_or_else(|| "npm".into())));
    }
    info
}

impl WorkspaceInfo {
    /// Compact text for prompts (bounded).
    pub fn summary(&self) -> String {
        let mut s = String::new();
        if !self.exists {
            return format!("Folder {} does not exist or is not accessible.", self.path);
        }
        if self.is_empty {
            s.push_str("The folder is empty: this is a new project.\n");
        }
        if !self.detected_stack.is_empty() {
            s.push_str(&format!("Stack: {}\n", self.detected_stack.join(", ")));
        }
        if self.is_git {
            s.push_str(&format!(
                "Git repo on branch {} with {} uncommitted change(s). Preserve them.\n",
                self.git_branch.clone().unwrap_or_else(|| "?".into()),
                self.uncommitted_changes.unwrap_or(0)
            ));
        }
        if !self.scripts.is_empty() {
            let list: Vec<String> = self.scripts.iter().take(12).map(|(k, v)| format!("{k}: {}", crate::claude::stream::truncate(v, 60))).collect();
            s.push_str(&format!("package scripts: {}\n", list.join("; ")));
        }
        if !self.test_hints.is_empty() {
            s.push_str(&format!("Test tooling: {}\n", self.test_hints.join("; ")));
        }
        if !self.instruction_files.is_empty() {
            s.push_str(&format!("Instruction files: {}\n", self.instruction_files.join(", ")));
        }
        s
    }
}

/// path -> (size, mtime-ns)
pub type Snapshot = BTreeMap<String, (u64, u128)>;

pub fn snapshot(root: &Path) -> Snapshot {
    let mut out = Snapshot::new();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let p = e.path();
            if ft.is_dir() {
                if !IGNORED_DIRS.contains(&name.as_str()) {
                    stack.push(p);
                }
            } else if ft.is_file() {
                if let Ok(m) = e.metadata() {
                    let mtime = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
                    let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().to_string();
                    out.insert(rel, (m.len(), mtime));
                }
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out
}

pub fn fingerprint(s: &Snapshot) -> String {
    let mut h = Sha256::new();
    for (k, (size, mtime)) in s {
        h.update(k.as_bytes());
        h.update(size.to_le_bytes());
        h.update(mtime.to_le_bytes());
    }
    let d = h.finalize();
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

pub fn changed_files(before: &Snapshot, after: &Snapshot) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (k, v) in after {
        if before.get(k) != Some(v) {
            out.push(k.clone());
        }
    }
    for k in before.keys() {
        if !after.contains_key(k) {
            out.push(format!("{k} (deleted)"));
        }
    }
    out.sort();
    out
}

/// Heuristic: is this path a test file or test configuration?
pub fn is_test_path(p: &str) -> bool {
    let lower = p.to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    lower.split('/').any(|seg| matches!(seg, "test" | "tests" | "__tests__" | "e2e" | "spec" | "specs" | "cypress" | "playwright"))
        || lower.contains("tests/")
        || name.contains(".test.")
        || name.contains(".spec.")
        || name.starts_with("test_")
        || name.ends_with("_test.go")
        || name.ends_with("_test.py")
        || name.ends_with("tests.swift")
        || name.starts_with("playwright.config")
        || name.starts_with("vitest.config")
        || name.starts_with("jest.config")
        || name == "conftest.py"
        || name == "pytest.ini"
}

/// Ignore incidental files when judging whether product code changed.
pub fn is_incidental(p: &str) -> bool {
    let name = p.rsplit('/').next().unwrap_or(p);
    name == ".DS_Store" || name.ends_with(".log") || name == "package-lock.json" || p.contains(".claude/")
}

pub fn canonical(path: &str) -> String {
    std::fs::canonicalize(path).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| path.trim_end_matches('/').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_detects_changes_and_ignores_node_modules() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("with space");
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.ts"), "a").unwrap();
        std::fs::write(root.join("node_modules/x/i.js"), "x").unwrap();
        let s1 = snapshot(&root);
        assert_eq!(s1.len(), 1);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(root.join("src/a.ts"), "ab").unwrap();
        std::fs::write(root.join("src/b.test.ts"), "t").unwrap();
        let s2 = snapshot(&root);
        assert_ne!(fingerprint(&s1), fingerprint(&s2));
        assert_eq!(changed_files(&s1, &s2), vec!["src/a.ts".to_string(), "src/b.test.ts".to_string()]);
    }

    #[test]
    fn test_path_classification() {
        assert!(is_test_path("src/foo.test.ts"));
        assert!(is_test_path("e2e/login.spec.ts"));
        assert!(is_test_path("tests/test_api.py"));
        assert!(is_test_path("playwright.config.ts"));
        assert!(is_test_path("pkg/x_test.go"));
        assert!(!is_test_path("src/settings.tsx"));
        assert!(!is_test_path("src/contest.ts"));
    }

    #[test]
    fn inspect_reads_scripts_and_instructions() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("package.json"), r#"{"scripts":{"test":"vitest run"},"devDependencies":{"@playwright/test":"1","vitest":"1"}}"#).unwrap();
        std::fs::write(d.path().join("AGENTS.md"), "Use npm.").unwrap();
        let i = inspect(d.path().to_str().unwrap());
        assert!(i.has_playwright);
        assert_eq!(i.scripts.get("test").unwrap(), "vitest run");
        assert!(i.instructions_excerpt.contains("Use npm."));
        assert!(i.summary().contains("vitest"));
    }
}

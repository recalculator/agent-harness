//! Engine side of attachments: adding files (off the UI thread), background
//! extraction, removal / versions, change flagging, and per-run read-only
//! snapshots for Claude workers.

use super::*;
use crate::attachments::{self as att, Attachment};
use std::sync::OnceLock;

fn in_flight() -> &'static Mutex<HashSet<String>> {
    static S: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

fn process_slots() -> Arc<Semaphore> {
    static S: OnceLock<Arc<Semaphore>> = OnceLock::new();
    S.get_or_init(|| Arc::new(Semaphore::new(2))).clone()
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AddResult {
    pub attachments: Vec<Attachment>,
    /// Files that were not added at all (e.g. a folder), with the reason.
    pub skipped: Vec<Value>,
}

impl Engine {
    /// Copy the given files into managed storage and start extraction in the
    /// background. Returns immediately with "processing" rows.
    pub async fn add_attachments(self: &Arc<Self>, project_id: &str, paths: Vec<String>) -> Result<AddResult, String> {
        if paths.is_empty() {
            return Err("no files given".into());
        }
        if paths.len() > att::MAX_FILES_PER_ADD {
            return Err(format!("attach at most {} files at a time", att::MAX_FILES_PER_ADD));
        }
        self.with_db(|c| db::get_project(c, project_id).map_err(dbe)?.ok_or_else(|| "project not found".to_string()))?;
        let me = self.clone();
        let pid = project_id.to_string();
        let res = self.rt.spawn_blocking(move || me.add_blocking(&pid, paths)).await.map_err(|e| format!("adding files failed: {e}"))??;
        let mut started = HashSet::new();
        for a in &res.attachments {
            if a.status == "processing" && started.insert(a.id.clone()) {
                self.process_attachment(a.id.clone());
            }
        }
        // Know right away whether the lead can view attached images, so the
        // chip can say so before any message is sent.
        if res.attachments.iter().any(|a| a.kind == "image") {
            let settings = self.settings();
            if let Some(m) = settings.model.clone() {
                self.model_has_vision(&m, &settings).await;
            }
        }
        self.changed(project_id);
        Ok(res)
    }

    fn add_blocking(self: &Arc<Self>, project_id: &str, paths: Vec<String>) -> Result<AddResult, String> {
        let dir = att::project_dir(&self.data_dir, project_id);
        std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't create attachment storage: {e}"))?;
        let mut out = vec![];
        let mut skipped = vec![];
        for raw in paths {
            let src = PathBuf::from(&raw);
            let name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| raw.clone());
            let meta = match std::fs::metadata(&src) {
                Ok(m) => m,
                Err(e) => {
                    skipped.push(json!({ "path": raw, "reason": format!("can't open it: {e}") }));
                    continue;
                }
            };
            if meta.is_dir() {
                skipped.push(json!({ "path": raw, "reason": "folders can't be attached; attach the files inside instead" }));
                continue;
            }
            if !meta.is_file() {
                skipped.push(json!({ "path": raw, "reason": "not a regular file" }));
                continue;
            }
            let (kind, mime, unsupported) = att::classify(&name);
            let id = new_id();
            let mut a = Attachment {
                id: id.clone(), project_id: project_id.into(), ref_no: 0, name: name.clone(), kind: kind.into(), mime,
                size_bytes: meta.len() as i64, sha256: String::new(), version: 1, supersedes: None, superseded_by: None,
                status: "processing".into(), status_detail: None, source_path: raw.clone(), stored_path: String::new(),
                text_path: None, pages: None, lines: None, chars: None, truncated: false, outline: String::new(),
                page_starts: vec![], in_context: true, message_id: None, lead_read: "none".into(), lead_read_detail: None,
                created_at: now(), updated_at: now(),
            };
            let used = self.with_db(|c| att::project_bytes(c, project_id).map_err(dbe))?;
            if let Some(why) = unsupported {
                a.status = "unsupported".into();
                a.status_detail = Some(why);
            } else if meta.len() > att::MAX_FILE_BYTES {
                a.status = "error".into();
                a.status_detail = Some(format!("Too large: {} (limit {}). Split it or attach the relevant part.", att::human_size(meta.len() as i64), att::human_size(att::MAX_FILE_BYTES as i64)));
            } else if used as u64 + meta.len() > att::MAX_PROJECT_BYTES {
                a.status = "error".into();
                a.status_detail = Some(format!("This project's attachments would exceed {}. Remove old versions or attach less.", att::human_size(att::MAX_PROJECT_BYTES as i64)));
            } else if meta.len() == 0 {
                a.status = "error".into();
                a.status_detail = Some("The file is empty.".into());
            } else {
                let item = dir.join(&id);
                std::fs::create_dir_all(&item).map_err(|e| e.to_string())?;
                let dest = item.join(format!("original-{}", att::safe_name(&name)));
                match att::copy_hashed(&src, &dest) {
                    Ok((size, sha)) => {
                        att::set_read_only(&dest);
                        a.size_bytes = size as i64;
                        a.sha256 = sha;
                        a.stored_path = dest.display().to_string();
                    }
                    Err(e) => {
                        let _ = std::fs::remove_dir_all(&item);
                        a.status = "error".into();
                        a.status_detail = Some(e);
                    }
                }
            }
            // Insert, resolving duplicates and versions under the DB lock.
            let stored = self.with_db(|c| {
                let tx = c.unchecked_transaction().map_err(dbe)?;
                let existing = att::list(c, project_id).map_err(dbe)?;
                if !a.sha256.is_empty() {
                    if let Some(dup) = existing.iter().find(|e| e.sha256 == a.sha256 && e.active()) {
                        // Identical content is already attached: reuse it.
                        let _ = std::fs::remove_dir_all(dir.join(&a.id));
                        return Ok((dup.clone(), Some(format!("identical to {} \"{}\", which is already attached", dup.label(), dup.name))));
                    }
                }
                a.ref_no = att::next_ref(c, project_id).map_err(dbe)?;
                let mut replaced: Option<Attachment> = None;
                if a.status != "unsupported" && a.status != "error" {
                    if let Some(prev) = existing.iter().filter(|e| e.active() && e.name.eq_ignore_ascii_case(&a.name)).max_by_key(|e| e.version) {
                        a.version = prev.version + 1;
                        a.supersedes = Some(prev.id.clone());
                        replaced = Some(prev.clone());
                    }
                }
                att::insert(c, &a).map_err(dbe)?;
                if let Some(mut prev) = replaced.clone() {
                    prev.superseded_by = Some(a.id.clone());
                    att::update(c, &prev).map_err(dbe)?;
                    for t in att::tasks_linked_to(c, &prev.id).map_err(dbe)? {
                        att::link_task(c, &t, &a.id).map_err(dbe)?;
                    }
                }
                tx.commit().map_err(dbe)?;
                Ok((a.clone(), replaced.map(|p| format!("replaces {} v{}", p.label(), p.version))))
            })?;
            if let (Some(note), true) = (&stored.1, stored.0.id == a.id) {
                // A new version: flag affected work.
                if let Some(prev_id) = &a.supersedes {
                    if let Ok(Some(prev)) = self.with_db(|c| att::get(c, prev_id).map_err(dbe)) {
                        self.flag_change(project_id, &prev, &format!("\"{}\" was replaced by a new version (v{}, {note})", a.name, a.version));
                    }
                }
            }
            let mut v = serde_json::to_value(&stored.0).unwrap_or_default();
            if let Some(n) = stored.1 {
                v["note"] = json!(n);
            }
            out.push(stored.0);
            let _ = v;
        }
        Ok(AddResult { attachments: out, skipped })
    }

    /// Extract text in the background with bounded concurrency and time.
    pub fn process_attachment(self: &Arc<Self>, id: String) {
        if !in_flight().lk().insert(id.clone()) {
            return; // already being processed
        }
        let me = self.clone();
        self.rt.spawn(async move {
            struct Done(String);
            impl Drop for Done {
                fn drop(&mut self) {
                    in_flight().lk().remove(&self.0);
                }
            }
            let _done = Done(id.clone());
            let _permit = process_slots().acquire_owned().await;
            let Ok(Some(a)) = me.with_db(|c| att::get(c, &id).map_err(dbe)) else { return };
            if a.status != "processing" {
                return;
            }
            let stored = a.stored_path.clone();
            let kind = a.kind.clone();
            let job = me.rt.spawn_blocking(move || -> Result<att::Extracted, String> {
                let bytes = std::fs::read(&stored).map_err(|e| format!("The managed copy can't be read: {e}"))?;
                att::extract(&kind, &bytes)
            });
            let result = match tokio::time::timeout(Duration::from_secs(att::PROCESS_TIMEOUT_SECS), job).await {
                Ok(Ok(r)) => r,
                Ok(Err(j)) if j.is_panic() => Err("The file could not be processed (the parser failed).".into()),
                Ok(Err(_)) => Err("Processing was cancelled.".into()),
                Err(_) => Err(format!("Processing took longer than {} seconds and was stopped.", att::PROCESS_TIMEOUT_SECS)),
            };
            let pid = a.project_id.clone();
            let _ = me.with_db(|c| {
                let Some(mut a) = att::get(c, &id).map_err(dbe)? else { return Ok(()) };
                match result {
                    Ok(x) => {
                        a.status = x.status.into();
                        a.status_detail = x.detail;
                        a.pages = x.pages.map(|p| p as i64);
                        a.truncated = x.truncated;
                        a.outline = x.outline;
                        a.page_starts = x.page_starts.iter().map(|p| *p as i64).collect();
                        if !x.text.is_empty() {
                            let tp = PathBuf::from(&a.stored_path).with_file_name("extracted.txt");
                            let tmp = tp.with_extension("txt.tmp");
                            let _ = std::fs::remove_file(&tmp);
                            // Write then rename: replaces an earlier read-only copy atomically.
                            let saved = std::fs::write(&tmp, &x.text).is_ok() && { att::set_read_only(&tmp); std::fs::rename(&tmp, &tp).is_ok() };
                            if saved {
                                a.text_path = Some(tp.display().to_string());
                                a.lines = Some(x.text.lines().count() as i64);
                                a.chars = Some(x.text.chars().count() as i64);
                            } else {
                                a.status = "error".into();
                                a.status_detail = Some("Couldn't save the extracted text.".into());
                            }
                        } else if a.kind != "image" && a.status == "ready" {
                            // Never treat an empty extraction as a successfully read document.
                            a.status = "error".into();
                            a.status_detail = Some("No text could be extracted from this file.".into());
                        }
                    }
                    Err(e) => {
                        a.status = "error".into();
                        a.status_detail = Some(e);
                    }
                }
                att::update(c, &a).map_err(dbe)
            });
            me.emit("attachment", Some(&pid), json!({ "id": id }));
            me.changed(&pid);
        });
    }

    /// Re-run extraction for files that were still processing when the app closed.
    pub fn recover_attachments(self: &Arc<Self>) {
        if let Ok(list) = self.with_db(|c| att::list_processing(c).map_err(dbe)) {
            for a in list {
                self.process_attachment(a.id);
            }
        }
    }

    pub fn list_attachments(&self, project_id: &str) -> Result<Vec<Attachment>, String> {
        self.with_db(|c| att::list(c, project_id).map_err(dbe))
    }

    /// Exclude from future context and assignments. The user's original file
    /// and Bench's managed copy are kept (earlier runs may refer to it).
    pub fn remove_attachment(&self, project_id: &str, id: &str) -> Result<(), String> {
        let a = self.with_db(|c| {
            let mut a = att::get(c, id).map_err(dbe)?.filter(|a| a.project_id == project_id).ok_or("attachment not found")?;
            if !a.in_context {
                return Ok(None);
            }
            a.in_context = false;
            att::update(c, &a).map_err(dbe)?;
            Ok(Some(a))
        })?;
        if let Some(a) = a {
            self.flag_change(project_id, &a, &format!("\"{}\" ({}) was removed from the project's context", a.name, a.label()));
            self.changed(project_id);
        }
        Ok(())
    }

    pub fn restore_attachment(&self, project_id: &str, id: &str) -> Result<(), String> {
        self.with_db(|c| {
            let mut a = att::get(c, id).map_err(dbe)?.filter(|a| a.project_id == project_id).ok_or("attachment not found")?;
            if a.superseded_by.is_some() {
                return Err("a newer version of this file is attached; remove that one first or attach this file again".into());
            }
            a.in_context = true;
            att::update(c, &a).map_err(dbe)
        })?;
        self.changed(project_id);
        Ok(())
    }

    /// Link attachments to the user message they were sent with.
    pub(super) fn link_message_attachments(&self, c: &Connection, project_id: &str, message_id: &str, ids: &[String]) -> Result<Vec<Attachment>, String> {
        let mut out = vec![];
        for id in ids {
            let Some(mut a) = att::get(c, id).map_err(dbe)? else { continue };
            if a.project_id != project_id {
                continue; // never cross projects
            }
            if a.message_id.is_none() {
                a.message_id = Some(message_id.to_string());
                att::update(c, &a).map_err(dbe)?;
            }
            // A file can be attached again to a later message.
            att::link_message(c, message_id, &a.id).map_err(dbe)?;
            out.push(a);
        }
        Ok(out)
    }

    /// Wait (bounded) until attachments sent with a message have been processed,
    /// so the lead sees their content in the same turn.
    pub(super) async fn wait_for_processing(&self, project_id: &str) {
        let deadline = std::time::Instant::now() + Duration::from_secs(att::PROCESS_TIMEOUT_SECS + 15);
        loop {
            let busy = self.with_db(|c| Ok(att::list(c, project_id).map_err(dbe)?.iter().any(|a| a.status == "processing" && a.active()))).unwrap_or(false);
            if !busy || std::time::Instant::now() > deadline {
                return;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// A file changed (removed / replaced): keep active runs' references, flag
    /// passed work for re-validation, and tell the lead to review planning.
    pub(super) fn flag_change(&self, project_id: &str, changed: &Attachment, what: &str) {
        let res = self.with_db(|c| {
            let tasks = db::list_tasks(c, project_id).map_err(dbe)?;
            let linked = att::tasks_linked_to(c, &changed.id).map_err(dbe)?;
            let mut notes = vec![];
            for t in tasks.iter().filter(|t| linked.contains(&t.id)) {
                match t.status {
                    TaskStatus::Passed => {
                        let mut t2 = t.clone();
                        t2.validation_stale = true;
                        db::update_task(c, &t2).map_err(dbe)?;
                        notes.push(format!("{} had passed and is now marked for re-validation", t.key));
                    }
                    s if task_state::is_active(s) => notes.push(format!("{} is in progress and keeps the version it started with; it will be flagged for review when its run ends", t.key)),
                    TaskStatus::Cancelled => {}
                    _ => notes.push(format!("{} has not run yet and will use the current files", t.key)),
                }
            }
            let text = if notes.is_empty() {
                format!("Reference files changed: {what}. No task was linked to it; check whether the PRD or tasks rely on it.")
            } else {
                format!("Reference files changed: {what}. {}. Please review whether the PRD and tasks still match the files.", notes.join("; "))
            };
            let m = Message { id: new_id(), project_id: project_id.into(), role: "event".into(), content: text.clone(), actions: None, metrics: None, created_at: now() };
            db::insert_message(c, &m, None).map_err(dbe)?;
            Ok((m, text))
        });
        if let Ok((m, text)) = res {
            self.emit("chat_message", Some(project_id), serde_json::to_value(&m).unwrap_or_default());
            self.activity(Some(project_id), "warn", &text);
        }
    }

    /// Worker side: pick the attachments for an assignment, hard-link them into
    /// a per-run read-only folder, and record exactly which versions were used.
    pub(super) fn prepare_run_attachments(&self, run_id: &str, project_id: &str, task_id: &str) -> Result<(Option<PathBuf>, Vec<worker::AttachmentRef>), String> {
        let (active, links) = self.with_db(|c| Ok((att::list_active(c, project_id).map_err(dbe)?, att::task_links(c, task_id).map_err(dbe)?)))?;
        let usable: Vec<&Attachment> = active.iter().filter(|a| !a.stored_path.is_empty() && matches!(a.status.as_str(), "ready" | "needs_ocr")).collect();
        if usable.is_empty() {
            return Ok((None, vec![]));
        }
        let linked: Vec<&Attachment> = usable.iter().copied().filter(|a| links.contains(&a.id)).collect();
        // Linked files are authoritative for the task. Without links, every
        // project file is offered as possibly relevant (bounded).
        let chosen: Vec<(&Attachment, bool)> = if linked.is_empty() {
            usable.iter().take(8).map(|a| (*a, false)).collect()
        } else {
            let mut v: Vec<(&Attachment, bool)> = linked.iter().map(|a| (*a, true)).collect();
            v.extend(usable.iter().filter(|a| !links.contains(&a.id)).take(6).map(|a| (*a, false)));
            v
        };
        let dir = att::project_dir(&self.data_dir, project_id).join("runs").join(run_id);
        std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't prepare attachments for the worker: {e}"))?;
        let mut refs = vec![];
        let mut used = vec![];
        let excerpt_budget_each = if chosen.iter().filter(|(_, l)| *l).count() > 0 { 3500 } else { 1500 };
        let mut excerpt_total = 0usize;
        for (a, is_linked) in chosen {
            let base = format!("{}-{}", a.label(), att::safe_name(&a.name));
            let orig = dir.join(&base);
            if std::fs::hard_link(&a.stored_path, &orig).is_err() {
                std::fs::copy(&a.stored_path, &orig).map_err(|e| e.to_string())?;
                att::set_read_only(&orig);
            }
            let text_copy = match &a.text_path {
                Some(tp) if a.kind != "image" && !matches!(a.kind.as_str(), "text" | "markdown" | "code" | "csv" | "json") => {
                    let t = dir.join(format!("{base}.extracted.txt"));
                    if std::fs::hard_link(tp, &t).is_err() {
                        let _ = std::fs::copy(tp, &t);
                        att::set_read_only(&t);
                    }
                    Some(t.display().to_string())
                }
                _ => None,
            };
            let mut excerpt = String::new();
            let wants = (is_linked || excerpt_total < 6000) && a.has_text();
            if wants && excerpt_total < 12_000 {
                if let Some(text) = att::read_text(a) {
                    excerpt = crate::claude::stream::truncate(&text, excerpt_budget_each.min(12_000 - excerpt_total));
                    excerpt_total += excerpt.len();
                }
            }
            refs.push(worker::AttachmentRef {
                label: a.label(), name: a.name.clone(), kind: a.kind.clone(), version: a.version, linked: is_linked,
                original: orig.display().to_string(), text: text_copy, excerpt,
                note: if a.status == "needs_ocr" { Some("scanned PDF without a text layer: open the original PDF to read it".into()) } else { a.status_detail.clone() },
                pages: a.pages, lines: a.lines,
            });
            used.push(att::RunAttachment { attachment_id: a.id.clone(), name: a.name.clone(), ref_no: a.ref_no, version: a.version, sha256: a.sha256.clone(), linked: is_linked });
        }
        self.with_db(|c| {
            att::record_run(c, run_id, &used).map_err(dbe)?;
            let list = used.iter().map(|u| format!("A{} {} v{}{}", u.ref_no, u.name, u.version, if u.linked { " (linked)" } else { "" })).collect::<Vec<_>>().join(", ");
            db::insert_run_event(c, run_id, "attachments", &format!("Reference files provided (read-only): {list}"), None).map_err(dbe)?;
            Ok(())
        })?;
        Ok((Some(dir), refs))
    }

    /// After a run: if a file it used was removed or replaced meanwhile, flag
    /// the task's validation for review. Then remove the run's snapshot links.
    pub(super) fn finish_run_attachments(&self, run_id: &str, project_id: &str, task_now: &mut Task) -> Option<String> {
        let dir = att::project_dir(&self.data_dir, project_id).join("runs").join(run_id);
        if dir.exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        let used = self.with_db(|c| att::run_used(c, run_id).map_err(dbe)).ok()?;
        let mut changed = vec![];
        for u in used.iter().filter(|u| u.linked) {
            if let Ok(Some(a)) = self.with_db(|c| att::get(c, &u.attachment_id).map_err(dbe)) {
                if !a.active() {
                    changed.push(format!("A{} {} v{}", u.ref_no, u.name, u.version));
                }
            }
        }
        if changed.is_empty() {
            return None;
        }
        if task_now.status == TaskStatus::Passed {
            task_now.validation_stale = true;
        }
        Some(format!("Reference files used by this run changed while it ran ({}). {} needs review against the current files.", changed.join(", "), task_now.key))
    }
}

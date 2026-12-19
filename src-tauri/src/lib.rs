pub mod actions;
pub mod attachments;
pub mod claude;
pub mod config;
pub mod context;
pub mod db;
pub mod engine;
pub mod model;
pub mod ollama;
pub mod procs;
pub mod scheduler;
pub mod task_state;
pub mod worker;
pub mod workspace;

use engine::Engine;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{Emitter, Manager};

struct AppState {
    engine: Arc<Engine>,
    _lock: std::fs::File,
}

type Res<T> = Result<T, String>;

fn eng(s: &tauri::State<AppState>) -> Arc<Engine> {
    s.engine.clone()
}

#[tauri::command]
fn get_dashboard(state: tauri::State<AppState>) -> Res<Value> {
    eng(&state).dashboard()
}

#[tauri::command]
fn get_project(state: tauri::State<AppState>, project_id: String) -> Res<Value> {
    eng(&state).project_detail(&project_id)
}

#[tauri::command]
fn configure_project(state: tauri::State<AppState>, slot: i64, name: String, path: String) -> Res<Value> {
    let (p, warning) = eng(&state).configure_project(slot, &name, &path)?;
    Ok(json!({ "project": p, "warning": warning }))
}

#[tauri::command]
fn inspect_folder(path: String) -> Res<workspace::WorkspaceInfo> {
    Ok(workspace::inspect(&path))
}

#[tauri::command]
fn update_project(state: tauri::State<AppState>, project_id: String, name: Option<String>, instructions: Option<String>, allowed_commands: Option<Vec<String>>) -> Res<model::Project> {
    eng(&state).update_project_settings(&project_id, name, instructions, allowed_commands)
}

#[tauri::command]
fn remove_project(state: tauri::State<AppState>, project_id: String) -> Res<()> {
    eng(&state).remove_project(&project_id)
}

/// Test-only reporting channel for the native UI driver. Does nothing unless
/// BENCH_UI_REPORT is set in the app's environment.
#[tauri::command]
fn ui_test_report(line: String) -> Res<()> {
    let Ok(path) = std::env::var("BENCH_UI_REPORT") else { return Err("not in UI test mode".into()) };
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).map_err(|e| e.to_string())?;
    writeln!(f, "{} {}", chrono::Local::now().format("%H:%M:%S%.3f"), line.replace('\n', " ")).map_err(|e| e.to_string())
}

/// Panics anywhere (including inside native callbacks, where they abort the
/// process) are written to <data dir>/bench.log, because Finder launches have
/// no visible stderr.
fn install_panic_log(data_dir: &std::path::Path) {
    let log = data_dir.join("bench.log");
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
            let _ = writeln!(f, "{} PANIC thread={thread}: {info}\n{}", chrono::Local::now().to_rfc3339(), std::backtrace::Backtrace::force_capture());
        }
        prev(info);
    }));
}

#[tauri::command]
fn send_message(state: tauri::State<AppState>, project_id: String, text: String, client_id: String, attachment_ids: Option<Vec<String>>) -> Res<model::Message> {
    eng(&state).send_message_with(&project_id, &text, &client_id, &attachment_ids.unwrap_or_default())
}

/// Copying and hashing run off the UI thread (async command + blocking pool).
#[tauri::command]
async fn add_attachments(state: tauri::State<'_, AppState>, project_id: String, paths: Vec<String>) -> Res<engine::attach::AddResult> {
    let e = eng(&state);
    e.add_attachments(&project_id, paths).await
}

#[tauri::command]
fn list_attachments(state: tauri::State<AppState>, project_id: String) -> Res<Vec<attachments::Attachment>> {
    eng(&state).list_attachments(&project_id)
}

#[tauri::command]
fn remove_attachment(state: tauri::State<AppState>, project_id: String, attachment_id: String) -> Res<()> {
    eng(&state).remove_attachment(&project_id, &attachment_id)
}

#[tauri::command]
fn restore_attachment(state: tauri::State<AppState>, project_id: String, attachment_id: String) -> Res<()> {
    eng(&state).restore_attachment(&project_id, &attachment_id)
}

fn ui_test_mode() -> bool {
    std::env::var_os("BENCH_UI_SCRIPT").is_some()
}

/// Native multi-file picker. Under the native UI test runner only
/// (BENCH_UI_SCRIPT set), BENCH_TEST_PICK_FILES (newline-separated paths)
/// stands in for the macOS open panel, which automation cannot click.
#[tauri::command]
async fn pick_attachment_files(app: tauri::AppHandle) -> Res<Vec<String>> {
    if ui_test_mode() {
        if let Ok(list) = std::env::var("BENCH_TEST_PICK_FILES") {
            return Ok(list.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect());
        }
    }
    use tauri_plugin_dialog::DialogExt;
    let picked = tauri::async_runtime::spawn_blocking(move || app.dialog().file().set_title("Attach files to this project").blocking_pick_files())
        .await
        .map_err(|e| e.to_string())?;
    Ok(picked.unwrap_or_default().into_iter().filter_map(|f| f.into_path().ok()).map(|p| p.display().to_string()).collect())
}

/// Test runner only: deliver a drop to the webview exactly as Tauri does for a
/// Finder drag (same event name and payload). Refused outside test mode.
#[tauri::command]
fn ui_test_drop(app: tauri::AppHandle, paths: Vec<String>) -> Res<()> {
    if !ui_test_mode() {
        return Err("only available to the native UI test runner".into());
    }
    let target = tauri::EventTarget::webview("main");
    app.emit_to(target.clone(), "tauri://drag-enter", json!({ "paths": paths, "position": { "x": 500.0, "y": 500.0 } })).map_err(|e| e.to_string())?;
    app.emit_to(target, "tauri://drag-drop", json!({ "paths": paths, "position": { "x": 500.0, "y": 500.0 } })).map_err(|e| e.to_string())
}

#[tauri::command]
fn retry_reply(state: tauri::State<AppState>, project_id: String) -> Res<()> {
    eng(&state).retry_reply(&project_id)
}

#[tauri::command]
fn stop_generation(state: tauri::State<AppState>, project_id: String) -> Res<()> {
    eng(&state).stop_generation(&project_id);
    Ok(())
}

#[tauri::command]
fn save_prd(state: tauri::State<AppState>, project_id: String, content: String, note: String) -> Res<i64> {
    eng(&state).save_prd(&project_id, &content, &note)
}

#[tauri::command]
fn get_prd_version(state: tauri::State<AppState>, project_id: String, version: i64) -> Res<Option<model::PrdVersion>> {
    eng(&state).prd_version(&project_id, version)
}

#[tauri::command]
fn save_task(state: tauri::State<AppState>, project_id: String, task: actions::TaskSpec) -> Res<String> {
    eng(&state).save_task(&project_id, task)
}

#[tauri::command]
fn cancel_task(state: tauri::State<AppState>, project_id: String, task_id: String) -> Res<()> {
    eng(&state).cancel_task(&project_id, &task_id)
}

#[tauri::command]
fn retry_task(state: tauri::State<AppState>, project_id: String, task_id: String) -> Res<()> {
    eng(&state).retry_task(&project_id, &task_id)
}

#[tauri::command]
fn start_building(state: tauri::State<AppState>, project_id: String) -> Res<()> {
    eng(&state).start_building(&project_id)
}

#[tauri::command]
fn pause_project(state: tauri::State<AppState>, project_id: String) -> Res<()> {
    eng(&state).pause_project(&project_id)
}

#[tauri::command]
fn resume_project(state: tauri::State<AppState>, project_id: String) -> Res<()> {
    eng(&state).resume_project(&project_id)
}

#[tauri::command]
fn stop_run(state: tauri::State<AppState>, project_id: String) -> Res<()> {
    eng(&state).stop_run(&project_id)
}

#[tauri::command]
fn pause_all(state: tauri::State<AppState>) -> Res<()> {
    eng(&state).pause_all()
}

#[tauri::command]
fn resume_all(state: tauri::State<AppState>) -> Res<()> {
    eng(&state).resume_all()
}

#[tauri::command]
fn stop_all(state: tauri::State<AppState>) -> Res<()> {
    eng(&state).stop_all()
}

#[tauri::command]
fn resume_claude(state: tauri::State<AppState>) -> Res<()> {
    eng(&state).resume_claude()
}

#[tauri::command]
fn get_run_events(state: tauri::State<AppState>, run_id: String, include_raw: bool) -> Res<Vec<model::RunEvent>> {
    eng(&state).run_events(&run_id, include_raw)
}

#[tauri::command]
fn get_settings(state: tauri::State<AppState>) -> Res<model::Settings> {
    Ok(eng(&state).settings())
}

#[tauri::command]
fn save_settings(state: tauri::State<AppState>, settings: model::Settings) -> Res<model::Settings> {
    eng(&state).save_settings(settings)
}

#[tauri::command]
fn export_project(state: tauri::State<AppState>, project_id: String, dest: Option<String>) -> Res<String> {
    eng(&state).export_project(&project_id, dest)
}

/// Setup diagnostics: Ollama, installed models, Claude Code CLI and login.
#[tauri::command]
async fn diagnostics(state: tauri::State<'_, AppState>) -> Res<Value> {
    let e = eng(&state);
    let s = e.settings();
    let o = ollama::Ollama::new(&s.ollama_url);
    let version = o.version().await;
    let mut models_json = vec![];
    let mut loaded = vec![];
    if version.is_ok() {
        if let Ok(models) = o.list_models().await {
            for m in models {
                let details = o.show(&m.name).await.unwrap_or_default();
                models_json.push(json!({ "info": m, "capabilities": details.capabilities, "context_length": details.context_length }));
            }
        }
        loaded = o.loaded().await.unwrap_or_default().into_iter().map(|m| json!({ "name": m.get("name"), "size_vram": m.get("size_vram"), "context_length": m.get("context_length"), "expires_at": m.get("expires_at") })).collect();
    }
    let path = e.tool_path.clone();
    let explicit = s.claude_path.clone();
    let claude = tokio::task::spawn_blocking(move || claude::diagnose(explicit.as_deref(), &path)).await.map_err(|e| e.to_string())?;
    let node = claude::find_in_path("node", &e.tool_path).map(|p| p.display().to_string());
    let npx = claude::find_in_path("npx", &e.tool_path).map(|p| p.display().to_string());
    Ok(json!({
        "ollama": { "url": s.ollama_url, "ok": version.is_ok(), "version": version.as_ref().ok(), "error": version.err(), "models": models_json, "loaded": loaded },
        "selected_model": s.model,
        "claude": claude,
        "tools": { "node": node, "npx": npx },
        "data_dir": e.data_dir.display().to_string(),
        "tool_path": e.tool_path,
    }))
}

pub fn run() {
    let shutting_down = Arc::new(AtomicBool::new(false));
    let sd_window = shutting_down.clone();
    let sd_exit = shutting_down.clone();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // BENCH_DATA_DIR lets tests run the real app against a copy of the data.
            let data_dir = match std::env::var_os("BENCH_DATA_DIR") {
                Some(d) => std::path::PathBuf::from(d),
                None => app.path().app_data_dir().map_err(|e| e.to_string())?,
            };
            std::fs::create_dir_all(&data_dir)?;
            install_panic_log(&data_dir);
            // Second guard besides the single-instance plugin: an exclusive lock
            // on the data directory so two processes can never run one queue.
            let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data_dir.join(config::LOCK_FILE))?;
            if fs2::FileExt::try_lock_exclusive(&lock).is_err() {
                return Err(format!("{} is already running.", config::APP_NAME).into());
            }
            let conn = db::open(&data_dir.join(config::DB_FILE)).map_err(|e| e.to_string())?;
            let handle = app.handle().clone();
            let sink: engine::Sink = Arc::new(move |v: Value| {
                let _ = handle.emit(config::EVENT_CHANNEL, v);
            });
            let tool_path = claude::resolve_tool_path();
            let engine = Engine::new(conn, sink, data_dir, tool_path, tauri::async_runtime::handle().inner().clone());
            if let Ok(n) = engine.recover() {
                if n > 0 {
                    eprintln!("recovered {n} interrupted run(s)");
                }
            }
            engine.recover_attachments();
            let e2 = engine.clone();
            tauri::async_runtime::spawn(async move { e2.start_scheduler() });
            app.manage(AppState { engine, _lock: lock });
            Ok(())
        })
        .on_page_load(|webview, payload| {
            if payload.event() != tauri::webview::PageLoadEvent::Finished {
                return;
            }
            if let Ok(path) = std::env::var("BENCH_UI_SCRIPT") {
                match std::fs::read_to_string(&path) {
                    Ok(scenario) => {
                        let js = format!("{}\n;(async () => {{ await new Promise(r => setTimeout(r, 800)); {} }})();", include_str!("../automation/driver.js"), scenario);
                        let _ = webview.eval(js);
                    }
                    Err(e) => eprintln!("BENCH_UI_SCRIPT unreadable: {e}"),
                }
            }
        })
        .on_window_event(move |window, event| {
            // Closing the main window quits: owned work is cancelled and saved
            // as interrupted so nothing keeps running invisibly.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if !sd_window.swap(true, Ordering::SeqCst) {
                    api.prevent_close();
                    let app = window.app_handle().clone();
                    let engine = app.state::<AppState>().engine.clone();
                    tauri::async_runtime::spawn(async move {
                        engine.shutdown().await;
                        app.exit(0);
                    });
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_dashboard, get_project, configure_project, inspect_folder, update_project, remove_project,
            send_message, stop_generation, save_prd, get_prd_version, save_task, cancel_task, retry_task,
            start_building, pause_project, resume_project, stop_run, pause_all, resume_all, stop_all,
            resume_claude, get_run_events, get_settings, save_settings, export_project, diagnostics, ui_test_report, retry_reply,
            add_attachments, list_attachments, remove_attachment, restore_attachment, pick_attachment_files, ui_test_drop
        ])
        .build(tauri::generate_context!())
        .expect("error while building app");

    app.run(move |handle, event| match event {
        tauri::RunEvent::ExitRequested { api, .. } => {
            if !sd_exit.swap(true, Ordering::SeqCst) {
                api.prevent_exit();
                let handle = handle.clone();
                let engine = handle.state::<AppState>().engine.clone();
                tauri::async_runtime::spawn(async move {
                    engine.shutdown().await;
                    handle.exit(0);
                });
            }
        }
        tauri::RunEvent::Exit => {
            // A macOS app-level quit (Cmd+Q, the app menu, Dock or an Apple Event
            // "quit") ends the event loop without an ExitRequested that can be
            // deferred. This runs synchronously before the process exits, so
            // finish the shutdown here: stop owned worker trees and save their
            // runs as interrupted. Idempotent if a shutdown already completed.
            if let Some(state) = handle.try_state::<AppState>() {
                let engine = state.engine.clone();
                let done = tauri::async_runtime::block_on(async move {
                    tokio::time::timeout(std::time::Duration::from_secs(20), engine.shutdown()).await.is_ok()
                });
                if !done {
                    eprintln!("shutdown did not finish within 20s");
                }
            }
        }
        _ => {}
    });
}

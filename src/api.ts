// Thin typed wrapper over Tauri commands and events. When the page is not
// running inside the desktop app, an explicitly labeled development preview
// backend can be used (see src/preview), which never pretends to run agents.

import type {
  AddAttachmentsResult, Attachment, BenchEvent, Dashboard, Diagnostics, Message, PrdVersion, Project, ProjectDetail,
  RunEvent, Settings, TaskSpec, WorkspaceInfo,
} from "./types";

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<any>;
type Listen = (cb: (e: BenchEvent) => void) => Promise<() => void>;

export const EVENT_CHANNEL = "bench://event";

export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
export const isPreview = !isTauri && typeof window !== "undefined" && new URLSearchParams(window.location.search).has("preview");

let invokeImpl: Invoke = async () => {
  throw new Error("Not running inside the desktop app.");
};
let listenImpl: Listen = async () => () => {};
let pickFolderImpl: () => Promise<string | null> = async () => null;
type DropEvent = { type: "enter" | "over" | "drop" | "leave"; paths?: string[] };
let onDropImpl: (cb: (e: DropEvent) => void) => Promise<() => void> = async () => () => {};

export async function initBackend(): Promise<void> {
  if (isTauri) {
    const core = await import("@tauri-apps/api/core");
    const ev = await import("@tauri-apps/api/event");
    const dialog = await import("@tauri-apps/plugin-dialog");
    invokeImpl = (cmd, args) => core.invoke(cmd, args);
    listenImpl = async (cb) => ev.listen<BenchEvent>(EVENT_CHANNEL, (e) => cb(e.payload));
    pickFolderImpl = async () => {
      const r = await dialog.open({ directory: true, multiple: false, title: "Choose a project folder" });
      return typeof r === "string" ? r : null;
    };
    const wv = await import("@tauri-apps/api/webview");
    // Files dragged from Finder arrive as real paths through Tauri's drag-drop event.
    onDropImpl = async (cb) => wv.getCurrentWebview().onDragDropEvent((e) => {
      const p = e.payload as { type: DropEvent["type"]; paths?: string[] };
      cb({ type: p.type, paths: p.paths });
    });
  } else if (isPreview) {
    const mock = await import("./preview/mockBackend");
    invokeImpl = mock.invoke;
    listenImpl = mock.listen;
    pickFolderImpl = mock.pickFolder;
    onDropImpl = mock.onDrop;
  }
}

const call = <T>(cmd: string, args?: Record<string, unknown>) => invokeImpl(cmd, args) as Promise<T>;

export const api = {
  listen: (cb: (e: BenchEvent) => void) => listenImpl(cb),
  pickFolder: () => pickFolderImpl(),
  dashboard: () => call<Dashboard>("get_dashboard"),
  project: (projectId: string) => call<ProjectDetail>("get_project", { projectId }),
  inspectFolder: (path: string) => call<WorkspaceInfo>("inspect_folder", { path }),
  configureProject: (slot: number, name: string, path: string) =>
    call<{ project: Project; warning: string | null }>("configure_project", { slot, name, path }),
  updateProject: (projectId: string, patch: { name?: string; instructions?: string; allowedCommands?: string[] }) =>
    call<Project>("update_project", { projectId, name: patch.name ?? null, instructions: patch.instructions ?? null, allowedCommands: patch.allowedCommands ?? null }),
  removeProject: (projectId: string) => call<void>("remove_project", { projectId }),
  sendMessage: (projectId: string, text: string, clientId: string, attachmentIds: string[] = []) =>
    call<Message>("send_message", { projectId, text, clientId, attachmentIds }),
  onDragDrop: (cb: (e: DropEvent) => void) => onDropImpl(cb),
  pickAttachmentFiles: () => call<string[]>("pick_attachment_files"),
  addAttachments: (projectId: string, paths: string[]) => call<AddAttachmentsResult>("add_attachments", { projectId, paths }),
  listAttachments: (projectId: string) => call<Attachment[]>("list_attachments", { projectId }),
  removeAttachment: (projectId: string, attachmentId: string) => call<void>("remove_attachment", { projectId, attachmentId }),
  restoreAttachment: (projectId: string, attachmentId: string) => call<void>("restore_attachment", { projectId, attachmentId }),
  stopGeneration: (projectId: string) => call<void>("stop_generation", { projectId }),
  retryReply: (projectId: string) => call<void>("retry_reply", { projectId }),
  savePrd: (projectId: string, content: string, note: string) => call<number>("save_prd", { projectId, content, note }),
  prdVersion: (projectId: string, version: number) => call<PrdVersion | null>("get_prd_version", { projectId, version }),
  saveTask: (projectId: string, task: TaskSpec) => call<string>("save_task", { projectId, task }),
  cancelTask: (projectId: string, taskId: string) => call<void>("cancel_task", { projectId, taskId }),
  retryTask: (projectId: string, taskId: string) => call<void>("retry_task", { projectId, taskId }),
  startBuilding: (projectId: string) => call<void>("start_building", { projectId }),
  pauseProject: (projectId: string) => call<void>("pause_project", { projectId }),
  resumeProject: (projectId: string) => call<void>("resume_project", { projectId }),
  stopRun: (projectId: string) => call<void>("stop_run", { projectId }),
  pauseAll: () => call<void>("pause_all"),
  resumeAll: () => call<void>("resume_all"),
  stopAll: () => call<void>("stop_all"),
  resumeClaude: () => call<void>("resume_claude"),
  runEvents: (runId: string, includeRaw: boolean) => call<RunEvent[]>("get_run_events", { runId, includeRaw }),
  settings: () => call<Settings>("get_settings"),
  saveSettings: (settings: Settings) => call<Settings>("save_settings", { settings }),
  exportProject: (projectId: string) => call<string>("export_project", { projectId, dest: null }),
  diagnostics: () => call<Diagnostics>("diagnostics"),
};

export function errText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e && typeof e === "object" && "message" in e) return String((e as any).message);
  return String(e);
}

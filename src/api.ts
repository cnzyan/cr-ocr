import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  CaptureData,
  ComponentDownloadEvent,
  EnvInfo,
  ModelDownloadEvent,
  ModelProfile,
  Rect,
  Settings,
  TaskInfo,
} from "./types";

export const api = {
  appEnv: () => invoke<EnvInfo>("app_env"),

  envRefresh: () => invoke<EnvInfo>("env_refresh"),

  getTasks: () => invoke<TaskInfo[]>("get_tasks"),
  addPaths: (paths: string[]) => invoke<TaskInfo[]>("add_paths", { paths }),
  removeTask: (id: string) => invoke<void>("remove_task", { id }),
  clearTasks: () => invoke<void>("clear_tasks"),
  removeFinished: () => invoke<void>("remove_finished"),

  startTasks: (ids: string[] | null) => invoke<void>("start_tasks", { ids }),
  cancelTask: (id: string) => invoke<void>("cancel_task", { id }),
  cancelAll: () => invoke<void>("cancel_all"),

  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),

  exportTask: (id: string, format: string, target: string | null, layoutUnits: number[] = []) =>
    invoke<string>("export_task", { id, format, target, layoutUnits }),
  exportAll: (format: string, target: string | null) =>
    invoke<string>("export_all", { format, target }),

  captureRegion: () => invoke<void>("capture_region"),
  captureData: () => invoke<CaptureData>("capture_data"),
  finishCapture: (rect: Rect | null) => invoke<TaskInfo>("finish_capture", { rect }),
  cancelCapture: () => invoke<void>("cancel_capture"),
  captureFullscreen: () => invoke<TaskInfo>("capture_fullscreen"),

  applyHotkeys: () => invoke<string[]>("apply_hotkeys"),

  logTail: (lines: number) => invoke<string[]>("log_tail", { lines }),

  ocrStats: () =>
    invoke<{ detBoxes: number; dropped: { text: string; score: number }[] } | null>("ocr_stats"),

  listModels: () => invoke<ModelProfile[]>("list_models"),
  downloadModels: (profile: string) => invoke<void>("download_models", { profile }),
  downloadComponent: (id: string) => invoke<void>("download_component", { id }),
};

export function onTaskUpdate(cb: (task: TaskInfo) => void): Promise<UnlistenFn> {
  return listen<TaskInfo>("task-update", (e) => cb(e.payload));
}

export function onTaskList(cb: (tasks: TaskInfo[]) => void): Promise<UnlistenFn> {
  return listen<TaskInfo[]>("task-list", (e) => cb(e.payload));
}

export function onCaptureDone(cb: (task: TaskInfo) => void): Promise<UnlistenFn> {
  return listen<TaskInfo>("capture-done", (e) => cb(e.payload));
}

export function onGpuFallback(cb: (msg: string) => void): Promise<UnlistenFn> {
  return listen<string>("gpu-fallback", (e) => cb(e.payload));
}

export function onEnvReady(cb: (env: EnvInfo) => void): Promise<UnlistenFn> {
  return listen<EnvInfo>("env-ready", (e) => cb(e.payload));
}

export function onCaptureError(cb: (msg: string) => void): Promise<UnlistenFn> {
  return listen<string>("capture-error", (e) => cb(e.payload));
}

export function onModelDownload(cb: (e: ModelDownloadEvent) => void): Promise<UnlistenFn> {
  return listen<ModelDownloadEvent>("model-download", (e) => cb(e.payload));
}

export function onComponentDownload(cb: (e: ComponentDownloadEvent) => void): Promise<UnlistenFn> {
  return listen<ComponentDownloadEvent>("component-download", (e) => cb(e.payload));
}

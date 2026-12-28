export type TaskKind = "image" | "pdf" | "ofd" | "doc" | "video" | "capture";

export type TaskStatus = "pending" | "running" | "done" | "failed" | "canceled";

export interface TextLine {
  text: string;
  score: number;
  /** 8 个数字: 左上, 右上, 右下, 左下 (单元内像素坐标) */
  polygon: number[];
}

export interface BarcodeHit {
  format: string;
  text: string;
  polygon: number[];
}

export interface OcrUnit {
  index: number;
  label: string;
  width: number;
  height: number;
  elapsedMs: number;
  lines: TextLine[];
  preview: string | null;
  /** 按原图版式还原的文本 */
  layoutText: string;
  barcodes: BarcodeHit[];
}

export interface TaskResult {
  units: OcrUnit[];
  text: string;
  elapsedMs: number;
  totalUnits: number;
  skippedUnits: number;
}

export interface TaskInfo {
  id: string;
  name: string;
  path: string;
  kind: TaskKind;
  size: number;
  status: TaskStatus;
  progress: number;
  stage: string;
  message: string | null;
  result: TaskResult | null;
  createdAt: number;
}

export interface EnvInfo {
  models: boolean;
  onnx: boolean;
  pdfium: boolean;
  ghostscript: string | null;
  downloadBackend: string;
  hotkeyWarnings: string[];
  probed: boolean;
  gpuAvailable: boolean;
  gpuActive: boolean;
  gpuDisabled: boolean;
  cpuCores: number;
  concurrency: number;
  gpuDevices: string[];
  ffmpeg: string | null;
  version: string;
  dataDir: string;
}

export type ThemeMode = "dark" | "light" | "system";

export interface ModelProfile {
  id: string;
  name: string;
  dir: string;
  available: boolean;
  sizeMb: number;
  note: string;
  builtin: boolean;
}

export interface ComponentDownloadEvent {
  id: string;
  progress: number;
  message: string;
  state: "downloading" | "done" | "error";
}

export interface ModelDownloadEvent {
  profile: string;
  progress: number;
  message: string;
  state: "downloading" | "done" | "error";
}

export interface Settings {
  textScore: number;
  useCls: boolean;
  detLimitSideLen: number;
  detLimitType: "max" | "min";
  detBoxThresh: number;
  detUnclipRatio: number;
  maxSideLen: number;
  pdfDpi: number;
  pdfUseTextLayer: boolean;
  pdfPages: string;
  videoFps: number;
  videoDedupe: boolean;
  videoDedupeThreshold: number;
  videoMaxFrames: number;
  ffmpegPath: string;
  ghostscriptPath: string;
  hotkeyCapture: string;
  hotkeyFullscreen: string;
  outputFormat: string;
  saveDir: string;
  enableBarcodes: boolean;
  gpuMode: "auto" | "on" | "off";
  gpuDevice: number;
  concurrency: number;
  hideOnRegionCapture: boolean;
  hideOnFullscreenCapture: boolean;
  modelProfile: string;
  customModelDir: string;
  theme: ThemeMode;
  showDebugTools: boolean;
}

export interface CaptureData {
  image: string;
  width: number;
  height: number;
  logicalWidth: number;
  logicalHeight: number;
  monitorX: number;
  monitorY: number;
}

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export const KIND_LABEL: Record<TaskKind, string> = {
  image: "图片",
  pdf: "PDF",
  ofd: "OFD",
  doc: "文档",
  video: "视频",
  capture: "截屏",
};

export const STATUS_LABEL: Record<TaskStatus, string> = {
  pending: "排队中",
  running: "识别中",
  done: "已完成",
  failed: "失败",
  canceled: "已取消",
};

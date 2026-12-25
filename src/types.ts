export type TaskKind = "image" | "pdf" | "ofd" | "video" | "capture";

export type TaskStatus = "pending" | "running" | "done" | "failed" | "canceled";

export interface TextLine {
  text: string;
  score: number;
  /** 8 个数字: 左上, 右上, 右下, 左下 (单元内像素坐标) */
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
  ffmpeg: string | null;
  version: string;
  dataDir: string;
}

export interface Settings {
  textScore: number;
  useCls: boolean;
  detLimitSideLen: number;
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
  hotkeyCapture: string;
  hotkeyFullscreen: string;
  outputFormat: string;
  saveDir: string;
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

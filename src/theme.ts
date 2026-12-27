import { getCurrentWindow } from "@tauri-apps/api/window";
import type { ThemeMode } from "./types";

export function resolveTheme(mode: ThemeMode): "dark" | "light" {
  if (mode === "system") {
    return window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  }
  return mode === "light" ? "light" : "dark";
}

let lastResolved: "dark" | "light" | null = null;

/** 应用主题到文档与窗口；同值不重复调用，避免 Windows 标题栏反复重绘 */
export function applyTheme(mode: ThemeMode) {
  const resolved = resolveTheme(mode);
  document.documentElement.dataset.theme = resolved;
  if (resolved === lastResolved) return;
  lastResolved = resolved;
  getCurrentWindow()
    .setTheme(resolved)
    .catch(() => undefined);
}

export const THEME_NEXT: Record<ThemeMode, ThemeMode> = {
  dark: "light",
  light: "system",
  system: "dark",
};

export const THEME_LABEL: Record<ThemeMode, string> = {
  dark: "暗色",
  light: "亮色",
  system: "跟随系统",
};

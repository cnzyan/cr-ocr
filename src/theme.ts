import { getCurrentWindow } from "@tauri-apps/api/window";
import type { ThemeMode } from "./types";

export function resolveTheme(mode: ThemeMode): "dark" | "light" {
  if (mode === "system") {
    return window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  }
  return mode === "light" ? "light" : "dark";
}

/** 应用主题到文档与窗口标题栏 */
export function applyTheme(mode: ThemeMode) {
  const resolved = resolveTheme(mode);
  document.documentElement.dataset.theme = resolved;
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

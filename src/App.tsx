import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import { api, onCaptureError, onEnvReady, onGpuFallback, onTaskList, onTaskUpdate } from "./api";
import type { EnvInfo, Settings, TaskInfo, TaskKind, ThemeMode } from "./types";
import { applyTheme, THEME_LABEL, THEME_NEXT } from "./theme";
import { Queue } from "./components/Queue";
import { ResultPanel } from "./components/ResultPanel";
import { SettingsPanel } from "./components/SettingsPanel";
import { CaptureOverlay } from "./components/CaptureOverlay";

function modes(hotkeyCapture: string, hotkeyFullscreen: string) {
  return [
    { key: "all" as const, label: "全部", hint: "图片 / PDF / OFD / 视频" },
    { key: "image" as const, label: "图片", hint: "png jpg webp bmp tiff gif" },
    {
      key: "doc" as const,
      label: "文档",
      hint: "PDF / OFD / epub / mobi / fb2 / cbz / xps / ps",
    },
    { key: "video" as const, label: "视频", hint: "逐帧识别，可忽略近似帧" },
    { key: "capture" as const, label: "截屏", hint: `${hotkeyCapture} 框选 · ${hotkeyFullscreen} 全屏` },
  ];
}

export default function App() {
  const [tasks, setTasks] = useState<TaskInfo[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [mode, setMode] = useState<TaskKind | "all">("all");
  const [settings, setSettings] = useState<Settings | null>(null);
  const [env, setEnv] = useState<EnvInfo | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [dragging, setDragging] = useState(false);
  // 结果栏宽度（可拖动分隔线调整，记忆到 localStorage）
  const clampDetail = (w: number) => {
    const max = Math.max(320, Math.min(window.innerWidth - 700, Math.floor(window.innerWidth * 0.55)));
    return Math.round(Math.min(Math.max(w, 320), max));
  };
  const [detailWidth, setDetailWidth] = useState<number>(() => {
    const saved = Number(window.localStorage.getItem("crocr.detailWidth"));
    return clampDetail(Number.isFinite(saved) && saved >= 320 ? saved : 520);
  });
  const resizing = useRef(false);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimer = useRef<number | null>(null);
  const ready = !!env?.probed;
  const themeMode: ThemeMode = settings?.theme ?? "dark";
  const hotkeyCapture = settings?.hotkeyCapture ?? "Alt+Shift+A";
  const hotkeyFullscreen = settings?.hotkeyFullscreen ?? "Alt+Shift+Q";
  const MODES = useMemo(() => modes(hotkeyCapture, hotkeyFullscreen), [hotkeyCapture, hotkeyFullscreen]);

  useEffect(() => {
    const onResize = () => setDetailWidth((w) => clampDetail(w));
    window.addEventListener("resize", onResize);
    onResize();
    return () => window.removeEventListener("resize", onResize);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    applyTheme(themeMode);
    if (themeMode !== "system") return;
    const mq = window.matchMedia("(prefers-color-scheme: light)");
    const onChange = () => applyTheme("system");
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, [themeMode]);

  const notify = useCallback((msg: string) => {
    setToast(msg);
    if (toastTimer.current) window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 2600);
  }, []);

  const upsert = useCallback((task: TaskInfo) => {
    setTasks((prev) => {
      const i = prev.findIndex((t) => t.id === task.id);
      if (i === -1) return [...prev, task];
      const next = prev.slice();
      next[i] = task;
      return next;
    });
    setSelected((cur) => cur ?? (task.status === "running" || task.status === "done" ? task.id : cur));
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let unlistenDrop: (() => void) | undefined;
    let unlistenAll: (() => void) | undefined;
    let unlistenErr: (() => void) | undefined;
    let unlistenEnv: (() => void) | undefined;
    let unlistenGpu: (() => void) | undefined;
    (async () => {
      try {
        setSettings(await api.getSettings());
        const info = await api.appEnv();
        setEnv(info);
        if (info.probed && info.hotkeyWarnings?.length) notify(info.hotkeyWarnings.join("；"));
        const list = await api.getTasks();
        setTasks(list);
        if (list.length) setSelected(list[0].id);
        unlisten = await onTaskUpdate(upsert);
        const unlistenList = await onTaskList((list) => {
          setTasks((prev) => {
            // 以后端列表为准更新，但保留前端已有、后端暂未包含的任务与结果
            const map = new Map(prev.map((t) => [t.id, t]));
            list.forEach((t) => {
              const old = map.get(t.id);
              map.set(t.id, old && !t.result && old.result ? { ...t, result: old.result } : t);
            });
            return Array.from(map.values());
          });
        });
        unlistenAll = unlistenList;
        const webview = getCurrentWebview();
        unlistenErr = await onCaptureError((msg) => notify(`截屏失败: ${msg}`));
        unlistenGpu = await onGpuFallback((msg) => {
          notify("GPU 推理异常，已切换 CPU 重试（可在设置关闭 GPU 加速）");
          console.warn("gpu-fallback", msg);
        });
        unlistenEnv = await onEnvReady((ready) => {
          setEnv(ready);
          if (ready.hotkeyWarnings?.length) notify(ready.hotkeyWarnings.join("；"));
        });
        unlistenDrop = await webview.onDragDropEvent((event) => {
          const p = event.payload as { type: string; paths?: string[] };
          if (p.type === "enter" || p.type === "over") setDragging(true);
          if (p.type === "leave") setDragging(false);
          if (p.type === "drop") {
            setDragging(false);
            if (p.paths?.length) void addPaths(p.paths);
          }
        });
      } catch (err) {
        notify(`初始化失败: ${err}`);
      }
    })();
    return () => {
      unlisten?.();
      unlistenDrop?.();
      unlistenAll?.();
      unlistenErr?.();
      unlistenEnv?.();
      unlistenGpu?.();
    };
  }, [notify, upsert]);

  const addPaths = useCallback(
    async (paths: string[]) => {
      try {
        const added = await api.addPaths(paths);
        setTasks((prev) => {
          const map = new Map(prev.map((t) => [t.id, t]));
          added.forEach((t) => map.set(t.id, t));
          return Array.from(map.values());
        });
        if (added.length) {
          setSelected(added[0].id);
          notify(`已添加 ${added.length} 个文件`);
        } else {
          notify("没有识别到支持的格式");
        }
      } catch (err) {
        notify(`添加失败: ${err}`);
      }
    },
    [notify],
  );

  const pickFiles = useCallback(async () => {
    const filters =
      mode === "all" || mode === "capture"
        ? [
            {
              name: "可识别文件",
              extensions: [
                "png", "jpg", "jpeg", "bmp", "webp", "tif", "tiff", "gif",
                "pdf", "ofd", "mp4", "mov", "mkv", "avi", "webm", "flv",
                "epub", "mobi", "azw3", "fb2", "cbz", "xps", "oxps", "ps", "eps",
              ],
            },
          ]
        : [
            {
              name: MODES.find((m) => m.key === mode)?.label ?? "文件",
              extensions:
                mode === "image"
                  ? ["png", "jpg", "jpeg", "bmp", "webp", "tif", "tiff", "gif"]
                  : mode === "doc"
                    ? ["pdf", "ofd", "epub", "mobi", "azw3", "fb2", "cbz", "xps", "oxps", "ps", "eps"]
                        : ["mp4", "mov", "mkv", "avi", "webm", "flv"],
            },
          ];
    const picked = await open({ multiple: true, directory: false, filters });
    if (picked) await addPaths(Array.isArray(picked) ? picked : [picked]);
  }, [addPaths, mode]);

  const pickFolder = useCallback(async () => {
    const dir = await open({ multiple: false, directory: true });
    if (typeof dir === "string") await addPaths([dir]);
  }, [addPaths]);

  const DOC_KINDS: TaskKind[] = ["pdf", "ofd", "doc"];
  const visible = useMemo(() => {
    if (mode === "all") return tasks;
    if (mode === "doc") return tasks.filter((t) => DOC_KINDS.includes(t.kind));
    return tasks.filter((t) => t.kind === mode);
  }, [tasks, mode]);
  const current = useMemo(
    () => tasks.find((t) => t.id === selected) ?? visible[0] ?? null,
    [tasks, selected, visible],
  );
  const stats = useMemo(() => {
    const pending = tasks.filter((t) => t.status === "pending").length;
    const running = tasks.filter((t) => t.status === "running").length;
    const done = tasks.filter((t) => t.status === "done").length;
    const failed = tasks.filter((t) => t.status === "failed").length;
    return { pending, running, done, failed };
  }, [tasks]);

  const cycleTheme = useCallback(async () => {
    const next = THEME_NEXT[themeMode];
    applyTheme(next);
    if (settings) {
      const saved = await api.saveSettings({ ...settings, theme: next });
      setSettings(saved);
    }
  }, [settings, themeMode]);

  const startAll = useCallback(async () => {
    const ids = visible
      .filter((t) => t.status === "pending" || t.status === "failed" || t.status === "canceled")
      .map((t) => t.id);
    if (!ids.length) return notify("没有待识别文件");
    await api.startTasks(ids);
  }, [notify, visible]);

  const startOne = useCallback(async (id: string) => {
    await api.startTasks([id]);
  }, []);

  const captureRegion = useCallback(async () => {
    try {
      await api.captureRegion();
    } catch (err) {
      notify(`截屏失败: ${err}`);
    }
  }, [notify]);

  const captureFull = useCallback(async () => {
    try {
      const task = await api.captureFullscreen();
      upsert(task);
      notify("已开始全屏识别");
    } catch (err) {
      notify(`截屏失败: ${err}`);
    }
  }, [notify, upsert]);

  if (window.location.hash.startsWith("#/capture")) {
    return <CaptureOverlay />;
  }

  return (
    <div className="app">
      <header className="topbar">
        <div className="brand" data-tauri-drag-region>
          <span className="logo">文</span>
          <div>
            <div className="brand-name">CrOCR</div>
            <div className="brand-sub">本地离线文字识别 · v{env?.version ?? "0.2.0"}</div>
          </div>
        </div>
        <div className="titlebar-drag" data-tauri-drag-region />
        <div className="env">
          <Chip ok={ready ? !!env!.onnx : null} label="ONNX" />
          <Chip ok={ready ? !!env!.models : null} label="模型" />
          <Chip ok={ready ? !!env!.pdfium : null} label="PDF" />
          <Chip
            ok={ready ? !!env!.ffmpeg : null}
            label="视频"
            title={ready ? (env!.ffmpeg ?? "未检测到 ffmpeg") : "检测中…"}
          />
          <Chip
            ok={ready ? !!env!.gpuActive : null}
            label={ready && env!.gpuActive ? "GPU" : "CPU"}
            title={
              !ready
                ? "检测中…"
                : env!.gpuActive
                  ? "DirectML GPU 推理已启用"
                  : env!.gpuDisabled
                    ? "GPU 推理出错已被禁用（本会话回退 CPU，重启可重试）"
                    : env!.gpuAvailable
                      ? "DirectML 可用；高精度模型会自动启用，也可在设置里强制开启"
                      : "未找到 DirectML.dll，仅使用 CPU"
            }
          />
        </div>
        <div className="top-actions">
          <button className="btn primary" onClick={captureRegion} title={hotkeyCapture}>
            框选截屏
          </button>
          <button className="btn" onClick={captureFull} title={hotkeyFullscreen}>
            全屏识别
          </button>
          <button
            className="btn ghost theme-toggle"
            title={`当前：${THEME_LABEL[themeMode]}（点击切换）`}
            onClick={() => void cycleTheme()}
          >
            {themeMode === "dark" ? "🌙 暗色" : themeMode === "light" ? "☀️ 亮色" : "🖥 系统"}
          </button>
          <button className="btn ghost icon" onClick={() => setSettingsOpen(true)} title="设置">
            ⚙
          </button>
          <div className="win-controls">
            <button className="win-btn" onClick={() => void getCurrentWindow().minimize()} title="最小化">
              –
            </button>
            <button
              className="win-btn"
              onClick={() => void getCurrentWindow().toggleMaximize()}
              title="最大化 / 还原"
            >
              ▢
            </button>
            <button className="win-btn danger" onClick={() => void getCurrentWindow().close()} title="关闭">
              ✕
            </button>
          </div>
        </div>
      </header>

      <main className="workspace">
        <nav className="rail">
          {MODES.map((m) => (
            <button
              key={m.key}
              className={`rail-item ${mode === m.key ? "active" : ""}`}
              onClick={() => setMode(m.key)}
              title={m.hint}
            >
              <span className="rail-label">{m.label}</span>
              <span className="rail-count">
                {m.key === "all"
                  ? tasks.length
                  : tasks.filter((t) => t.kind === m.key).length || ""}
              </span>
            </button>
          ))}
        </nav>

        <section className="center">
          <div
            className={`dropzone ${dragging ? "dragging" : ""}`}
            onDragOver={(e) => e.preventDefault()}
            onDrop={(e) => e.preventDefault()}
            onClick={pickFiles}
          >
            <div className="dz-title">
              {dragging ? "松开以添加文件" : "拖入文件 / 文件夹，或点击选择"}
            </div>
            <div className="dz-sub">
              支持单文件与多文件批量 · {MODES.find((m) => m.key === mode)?.hint}
            </div>
            <div className="dz-actions">
              <button
                className="btn tiny"
                onClick={(e) => {
                  e.stopPropagation();
                  void pickFolder();
                }}
              >
                添加文件夹
              </button>
            </div>
          </div>

          <div className="queue-head">
            <span>
              待处理 {stats.pending} · 识别中 {stats.running}
              {env?.concurrency ? `/${env.concurrency}` : ""} · 完成 {stats.done}
              {stats.failed ? ` · 失败 ${stats.failed}` : ""}
            </span>
            <div className="queue-actions">
              <button
                className="btn tiny primary"
                onClick={startAll}
                disabled={!stats.pending && !stats.failed && !tasks.some((t) => t.status === "canceled")}
              >
                开始识别
              </button>
              <button className="btn tiny" onClick={() => api.cancelAll()}>
                全部取消
              </button>
              <button className="btn tiny ghost" onClick={() => api.removeFinished()}>
                清理已完成
              </button>
              <button className="btn tiny ghost" onClick={() => api.clearTasks()}>
                清空
              </button>
            </div>
          </div>

          <Queue
            tasks={visible}
            selectedId={current?.id ?? null}
            onSelect={setSelected}
            onStart={startOne}
            onCancel={(id) => api.cancelTask(id)}
            onRemove={(id) => api.removeTask(id)}
          />
        </section>

        <div
          className="splitter"
          onMouseDown={(e) => {
            e.preventDefault();
            resizing.current = true;
            let latest = detailWidth;
            const onMove = (ev: MouseEvent) => {
              if (!resizing.current) return;
              latest = clampDetail(window.innerWidth - ev.clientX);
              setDetailWidth(latest);
            };
            const onUp = () => {
              resizing.current = false;
              window.removeEventListener("mousemove", onMove);
              window.removeEventListener("mouseup", onUp);
              window.localStorage.setItem("crocr.detailWidth", String(latest));
            };
            window.addEventListener("mousemove", onMove);
            window.addEventListener("mouseup", onUp);
          }}
          title="拖动调整结果栏宽度"
        />

        <div
          style={{
            flex: `0 0 ${detailWidth}px`,
            minWidth: 320,
            maxWidth: "45vw",
            display: "flex",
            flexDirection: "column",
            minHeight: 0,
            overflow: "hidden",
          }}
        >
        <ResultPanel
          task={current}
          tasks={tasks}
          doneCount={stats.done}
          appVersion={env?.version ?? "?"}
          showDebug={settings?.showDebugTools ?? false}
          diagSettings={{
            modelProfile: settings?.modelProfile,
            gpuMode: settings?.gpuMode,
            textScore: settings?.textScore,
            detBoxThresh: settings?.detBoxThresh,
            detLimitType: settings?.detLimitType,
            detLimitSideLen: settings?.detLimitSideLen,
            maxSideLen: settings?.maxSideLen,
            concurrency: env?.concurrency,
            gpuActive: env?.gpuActive,
          }}
          onExportAll={async () => {
            try {
              const fmt = settings?.outputFormat ?? "txt";
              const path = await api.exportAll(fmt, null);
              notify(`已批量导出 ${stats.done} 个结果: ${path}`);
            } catch (err) {
              notify(`批量导出失败: ${err}`);
            }
          }}
          onSelectTask={(id) => setSelected(id)}
          format={settings?.outputFormat ?? "txt"}
          hotkeyCapture={hotkeyCapture}
          hotkeyFullscreen={hotkeyFullscreen}
          onNotify={notify}
        />
        </div>
      </main>

      {settingsOpen && settings && (
        <SettingsPanel
          settings={settings}
          env={env}
          onClose={() => {
            setSettingsOpen(false);
            applyTheme(themeMode);
          }}
          onSaved={(s) => {
            setSettings(s);
            applyTheme(s.theme);
          }}
          onThemeChange={applyTheme}
          onReloadEnv={async () => setEnv(await api.envRefresh())}
          onNotify={notify}
        />
      )}

      {toast && <div className="toast">{toast}</div>}
    </div>
  );
}

function Chip({ ok, label, title }: { ok: boolean | null; label: string; title?: string }) {
  const cls = ok === null ? "pending" : ok ? "on" : "off";
  return (
    <span
      className={`chip ${cls}`}
      title={title ?? (ok === null ? `${label} 检测中…` : ok ? `${label} 就绪` : `${label} 不可用`)}
    >
      <i />
      {label}
    </span>
  );
}

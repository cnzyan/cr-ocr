import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, onComponentDownload, onModelDownload } from "../api";
import type { ComponentDownloadEvent, EnvInfo, ModelProfile, Settings, ThemeMode } from "../types";

export function defaultSettings(): Settings {
  return {
    textScore: 0.5,
    useCls: true,
    detLimitSideLen: 960,
    detLimitType: "max",
    detBoxThresh: 0.5,
    detUnclipRatio: 1.6,
    maxSideLen: 2000,
    pdfDpi: 200,
    pdfUseTextLayer: false,
    pdfPages: "",
    videoFps: 1,
    videoDedupe: true,
    videoDedupeThreshold: 6,
    videoMaxFrames: 900,
    ffmpegPath: "",
    ghostscriptPath: "",
    hotkeyCapture: "Alt+Shift+A",
    hotkeyFullscreen: "Alt+Shift+Q",
    outputFormat: "txt",
    saveDir: "",
    enableBarcodes: true,
    gpuMode: "auto",
    gpuDevice: -1,
    concurrency: 0,
    hideOnRegionCapture: true,
    hideOnFullscreenCapture: true,
    modelProfile: "mobile",
    customModelDir: "",
    theme: "dark",
    showDebugTools: false,
  };
}

export function SettingsPanel({
  settings,
  env,
  onClose,
  onSaved,
  onThemeChange,
  onReloadEnv,
  onNotify,
}: {
  settings: Settings;
  env: EnvInfo | null;
  onClose: () => void;
  onSaved: (s: Settings) => void;
  onThemeChange: (mode: ThemeMode) => void;
  onReloadEnv: () => Promise<void>;
  onNotify: (msg: string) => void;
}) {
  const [draft, setDraft] = useState<Settings>({ ...settings });
  const [profiles, setProfiles] = useState<ModelProfile[]>([]);
  const [downloading, setDownloading] = useState<{ profile: string; progress: number; message: string } | null>(
    null,
  );
  const [componentBusy, setComponentBusy] = useState<Record<string, ComponentDownloadEvent>>({});

  const refreshModels = async () => setProfiles(await api.listModels());

  useEffect(() => {
    void refreshModels();
    let unlisten: (() => void) | undefined;
    onModelDownload((e) => {
      if (e.state === "done") {
        setDownloading(null);
        void refreshModels().then(() => onReloadEnv());
        onNotify("模型下载完成，可在上方切换使用");
        return;
      }
      if (e.state === "error") {
        setDownloading(null);
        onNotify(`模型下载失败：${e.message}（再次点击可断点续传）`);
        return;
      }
      setDownloading({ profile: e.profile, progress: e.progress, message: e.message });
    }).then((un) => {
      unlisten = un;
    });
    let unlistenComponent: (() => void) | undefined;
    onComponentDownload((e) => {
      setComponentBusy((prev) => ({ ...prev, [e.id]: e }));
      if (e.state === "done") {
        onNotify(`${e.id} 已安装，路径已自动写入设置`);
        void refreshModels();
        void onReloadEnv();
        void api.getSettings().then((s) => setDraft((d) => ({ ...d, ...s })));
      }
      if (e.state === "error") {
        onNotify(`${e.id} 安装失败：${e.message}`);
      }
    }).then((un) => {
      unlistenComponent = un;
    });

    return () => {
      unlisten?.();
      unlistenComponent?.();
    };
  }, [onNotify, onReloadEnv]);
  const set = <K extends keyof Settings>(key: K, value: Settings[K]) =>
    setDraft((d) => ({ ...d, [key]: value }));

  const save = async () => {
    try {
      const saved = await api.saveSettings(draft);
      onSaved(saved);
      const warnings = await api.applyHotkeys();
      onNotify(warnings.length ? `已保存；${warnings.join("；")}` : "设置已保存");
      onClose();
    } catch (err) {
      onNotify(`保存失败: ${err}`);
    }
  };

  const pickFfmpeg = async () => {
    const picked = await open({ multiple: false, directory: false, filters: [{ name: "ffmpeg", extensions: ["exe"] }] });
    if (typeof picked === "string") set("ffmpegPath", picked);
  };

  const pickDir = async () => {
    const picked = await open({ multiple: false, directory: true });
    if (typeof picked === "string") set("saveDir", picked);
  };

  return (
    <div className="modal-mask" onClick={onClose}>
      <div className="modal" onClick={(e) => e.stopPropagation()}>
        <header className="modal-head">
          <div>设置</div>
          <button className="btn tiny ghost" onClick={onClose}>
            ✕
          </button>
        </header>
        <div className="modal-body">
          <section>
            <h4>识别参数</h4>
            <div className="grid">
              <Field label="置信度阈值" hint="低于该值的文本行会被丢弃">
                <input
                  type="number"
                  step="0.05"
                  min="0.1"
                  max="0.99"
                  value={draft.textScore}
                  onChange={(e) => set("textScore", Number(e.target.value))}
                />
              </Field>
              <Field label="检测缩放" hint="超大图先缩小再检测；与 PaddleOCR 默认一致，最快">
                <select
                  value={draft.detLimitType}
                  onChange={(e) => set("detLimitType", e.target.value as "max" | "min")}
                >
                  <option value="max">长边超限则缩小（推荐）</option>
                  <option value="min">短边不足则放大（RapidOCR 默认）</option>
                </select>
              </Field>
              <Field label="检测边长" hint="长边/短边缩放到该值再检测，越大越慢（960 兼顾速度与精度）">
                <input
                  type="number"
                  step="32"
                  min="320"
                  max="1600"
                  value={draft.detLimitSideLen}
                  onChange={(e) => set("detLimitSideLen", Number(e.target.value))}
                />
              </Field>
              <Field label="文本框阈值" hint="DB 后处理 box_thresh">
                <input
                  type="number"
                  step="0.05"
                  min="0.1"
                  max="0.95"
                  value={draft.detBoxThresh}
                  onChange={(e) => set("detBoxThresh", Number(e.target.value))}
                />
              </Field>
              <Field label="外扩系数" hint="unclip_ratio，1.6 为默认">
                <input
                  type="number"
                  step="0.1"
                  min="1"
                  max="3"
                  value={draft.detUnclipRatio}
                  onChange={(e) => set("detUnclipRatio", Number(e.target.value))}
                />
              </Field>
              <Field label="最大边长" hint="超过则等比缩小；大图（>2000px）卡顿时调到 1200-1600 提速最明显">
                <input
                  type="number"
                  step="100"
                  min="720"
                  max="4000"
                  value={draft.maxSideLen}
                  onChange={(e) => set("maxSideLen", Number(e.target.value))}
                />
              </Field>
              <Field label="条码 / 二维码" hint="QR、Aztec、DataMatrix、PDF417、一维码等">
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={draft.enableBarcodes}
                    onChange={(e) => set("enableBarcodes", e.target.checked)}
                  />
                  <span>{draft.enableBarcodes ? "同时识别" : "关闭"}</span>
                </label>
              </Field>
              <Field
                label="并发任务数"
                hint={`自动：GPU 时固定 1 路（单会话已能吃满显卡），CPU 时 1 路（单张已吃满多核）。你这台 ${env?.cpuCores ?? "?"} 核 → ${env?.concurrency ?? "?"} 并发`}
              >
                <select
                  value={draft.concurrency}
                  onChange={(e) => set("concurrency", Number(e.target.value))}
                >
                  <option value={0}>自动（按 CPU 核心数）</option>
                  <option value={1}>1（顺序）</option>
                  <option value={2}>2</option>
                  <option value={3}>3</option>
                  <option value={4}>4</option>
                </select>
              </Field>
              <Field label="方向分类" hint="自动纠正 180° 倒置文本">
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={draft.useCls}
                    onChange={(e) => set("useCls", e.target.checked)}
                  />
                  <span>{draft.useCls ? "启用" : "关闭"}</span>
                </label>
              </Field>
            </div>
          </section>

          <section>
            <h4>PDF / OFD</h4>
            <div className="grid">
              <Field label="渲染 DPI" hint="200 适合正文，扫描件可提高">
                <input
                  type="number"
                  step="50"
                  min="96"
                  max="400"
                  value={draft.pdfDpi}
                  onChange={(e) => set("pdfDpi", Number(e.target.value))}
                />
              </Field>
              <Field label="页码范围" hint="留空为全部，例如 1-5,8,12">
                <input
                  type="text"
                  placeholder="全部"
                  value={draft.pdfPages}
                  onChange={(e) => set("pdfPages", e.target.value)}
                />
              </Field>
              <Field label="优先使用文本层" hint="PDF 自带文字时直接提取，速度更快">
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={draft.pdfUseTextLayer}
                    onChange={(e) => set("pdfUseTextLayer", e.target.checked)}
                  />
                  <span>{draft.pdfUseTextLayer ? "提取文本层" : "按页 OCR"}</span>
                </label>
              </Field>
            </div>
          </section>

          <section>
            <h4>PS / EPS</h4>
            <div className="grid">
              <Field
                label="Ghostscript 路径"
                hint={
                  env?.ghostscript
                    ? `已找到: ${env.ghostscript}`
                    : "未检测到；「一键下载」会带管理员授权弹出 Ghostscript 安装向导，装完自动识别路径"
                }
              >
                <div className="row-inline">
                  <input
                    type="text"
                    placeholder="例如 C://Program Files\gs\gs10.04.0\bin\gswin64c.exe"
                    value={draft.ghostscriptPath}
                    onChange={(e) => set("ghostscriptPath", e.target.value)}
                  />
                  <button
                    className="btn tiny"
                    onClick={async () => {
                      const picked = await open({
                        multiple: false,
                        directory: false,
                        filters: [{ name: "gswin64c", extensions: ["exe"] }],
                      });
                      if (typeof picked === "string") set("ghostscriptPath", picked);
                    }}
                  >
                    选择
                  </button>
                  <button
                    className="btn tiny primary"
                    disabled={componentBusy["ghostscript"]?.state === "downloading"}
                    onClick={() => void api.downloadComponent("ghostscript")}
                  >
                    {componentBusy["ghostscript"]?.state === "downloading" ? "下载中…" : "一键下载"}
                  </button>
                </div>
              </Field>
              {componentBusy["ghostscript"] && (
                <Field label="下载进度" hint={componentBusy["ghostscript"].message}>
                  <div className="bar">
                    <div
                      style={{
                        width: `${Math.max(3, (componentBusy["ghostscript"].progress || 0) * 100)}%`,
                      }}
                    />
                  </div>
                </Field>
              )}
            </div>
          </section>

          <section>
            <h4>视频逐帧</h4>
            <div className="grid">
              <Field label="抽帧频率 (帧/秒)" hint="0.5 表示每 2 秒取一帧">
                <input
                  type="number"
                  step="0.5"
                  min="0.1"
                  max="10"
                  value={draft.videoFps}
                  onChange={(e) => set("videoFps", Number(e.target.value))}
                />
              </Field>
              <Field label="忽略近似帧" hint="用差值哈希比较相邻帧，画面无变化则跳过">
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={draft.videoDedupe}
                    onChange={(e) => set("videoDedupe", e.target.checked)}
                  />
                  <span>{draft.videoDedupe ? "开启" : "关闭"}</span>
                </label>
              </Field>
              <Field label="近似阈值" hint="汉明距离 <= 阈值 视为近似帧">
                <input
                  type="number"
                  step="1"
                  min="0"
                  max="24"
                  value={draft.videoDedupeThreshold}
                  onChange={(e) => set("videoDedupeThreshold", Number(e.target.value))}
                />
              </Field>
              <Field label="最大帧数" hint="防止长视频无限识别">
                <input
                  type="number"
                  step="50"
                  min="10"
                  max="10000"
                  value={draft.videoMaxFrames}
                  onChange={(e) => set("videoMaxFrames", Number(e.target.value))}
                />
              </Field>
              <Field label="ffmpeg 路径" hint={env?.ffmpeg ? `当前: ${env.ffmpeg}` : "未检测到，视频识别需要 ffmpeg"}>
                <div className="row-inline">
                  <input
                    type="text"
                    placeholder="留空自动从 PATH 查找"
                    value={draft.ffmpegPath}
                    onChange={(e) => set("ffmpegPath", e.target.value)}
                  />
                  <button className="btn tiny" onClick={pickFfmpeg}>
                    选择
                  </button>
                  <button
                    className="btn tiny primary"
                    disabled={componentBusy["ffmpeg"]?.state === "downloading"}
                    onClick={() => void api.downloadComponent("ffmpeg")}
                  >
                    {componentBusy["ffmpeg"]?.state === "downloading" ? "下载中…" : "一键下载"}
                  </button>
                </div>
              </Field>
              {componentBusy["ffmpeg"] && (
                <Field label="下载进度" hint={componentBusy["ffmpeg"].message}>
                  <div className="bar">
                    <div
                      style={{
                        width: `${Math.max(3, (componentBusy["ffmpeg"].progress || 0) * 100)}%`,
                      }}
                    />
                  </div>
                </Field>
              )}
            </div>
          </section>

          <section>
            <h4>识别模型</h4>
            <div className="model-row">
              {profiles.map((p) => {
                const active = draft.modelProfile === p.id;
                const selectable = p.available;
                return (
                  <label
                    key={p.id}
                    className={`model-option ${active ? "active" : ""} ${selectable ? "" : "disabled"}`}
                    onClick={() => {
                      if (selectable) set("modelProfile", p.id);
                    }}
                  >
                    <input type="radio" checked={active} readOnly disabled={!selectable} />
                    <span>
                      <div className="model-name">{p.name}</div>
                      <div className="model-note">{p.note}</div>
                    </span>
                    <span className="model-badge">
                      {p.available ? `${p.sizeMb.toFixed(0)} MB · 已就绪` : "未下载"}
                    </span>
                  </label>
                );
              })}

              <div className="row-inline">
                <button
                  className="btn tiny ghost"
                  onClick={() => {
                    set("modelProfile", "custom");
                    void refreshModels();
                  }}
                >
                  使用自定义模型目录
                </button>
              </div>

              {draft.modelProfile === "custom" && (
                <div className="row-inline">
                  <input
                    type="text"
                    placeholder="包含 det.onnx / rec.onnx 的目录"
                    value={draft.customModelDir}
                    onChange={(e) => set("customModelDir", e.target.value)}
                  />
                  <button
                    className="btn tiny"
                    onClick={async () => {
                      const dir = await open({ multiple: false, directory: true });
                      if (typeof dir === "string") {
                        set("customModelDir", dir);
                        void refreshModels();
                      }
                    }}
                  >
                    选择
                  </button>
                </div>
              )}

              {profiles.some((p) => !p.available) && (
                <div className="row-inline">
                  <button
                    className="btn tiny"
                    disabled={!!downloading}
                    onClick={() => {
                      const target = profiles.find((p) => !p.available);
                      if (target) void api.downloadModels(target.id);
                    }}
                  >
                    {downloading ? "下载中…" : "下载高精度模型（约 200 MB）"}
                  </button>
                  {downloading && (
                    <span className="muted" style={{ alignSelf: "center", fontSize: 11 }}>
                      {Math.round(downloading.progress * 100)}% · {downloading.message}
                    </span>
                  )}
                </div>
              )}
              {downloading && (
                <div className="bar">
                  <div style={{ width: `${Math.max(3, downloading.progress * 100)}%` }} />
                </div>
              )}
              <div className="row-inline" style={{ alignItems: "center", gap: 8 }}>
                <span style={{ fontSize: 12 }}>GPU 加速</span>
                <select
                  value={draft.gpuMode}
                  onChange={(e) => set("gpuMode", e.target.value as "auto" | "on" | "off")}
                  style={{ padding: "4px 8px", borderRadius: 7 }}
                >
                  <option value="auto">自动（GPU 优先）</option>
                  <option value="on">始终启用</option>
                  <option value="off">关闭</option>
                </select>
                <span className="muted" style={{ fontSize: 11 }}>
                  {env?.gpuAvailable ? "DirectML 已就绪" : "缺少 DirectML.dll"}
                </span>
              </div>
              <div className="row-inline" style={{ alignItems: "center", gap: 8 }}>
                <span style={{ fontSize: 12 }}>显卡选择</span>
                <select
                  value={draft.gpuDevice}
                  onChange={(e) => set("gpuDevice", Number(e.target.value))}
                  style={{ padding: "4px 8px", borderRadius: 7 }}
                >
                  <option value={-1}>自动（DirectX 默认适配器）</option>
                  {(env?.gpuDevices ?? []).map((name, i) => (
                    <option key={i} value={i}>
                      适配器 {i}（{name}）
                    </option>
                  ))}
                  {!env?.gpuDevices?.length &&
                    [0, 1, 2].map((i) => (
                      <option key={i} value={i}>
                        适配器 {i}
                      </option>
                    ))}
                </select>
              </div>
              <div className="field-hint">
                双显卡（核显 + 独显）机器上，「自动」会跟随 DirectX 默认适配器，通常是被系统判定的高性能显卡；
                如果帧率/速度不理想，可手动切到另一块（枚举顺序未必与设备管理器一致，逐个试一次最快）。
                当前检测到：{(env?.gpuDevices ?? []).join("、") || "未知"}
              </div>
              <div className="field-hint">
                切换模型后会自动重建识别引擎。高精度（服务器版）在 CPU 上约 30 秒/张，开启 GPU（DirectML）可降到 2 秒左右；
                轻量版本身很快，开 GPU 反而略慢，所以默认「自动」。下载前会先并发测速挑最快源，中断后再点一次即可断点续传。
                下载后端：{env?.downloadBackend === "curl" ? "curl" : env?.downloadBackend === "powershell" ? "PowerShell（无 curl 时的托底）" : "不可用"}
              </div>
            </div>
          </section>

          <section>
            <h4>界面与输出</h4>
            <div className="grid">
              <Field label="界面主题" hint="也可点右上角按钮快速切换">
                <select
                  value={draft.theme}
                  onChange={(e) => {
                    const value = e.target.value as ThemeMode;
                    set("theme", value);
                    onThemeChange(value);
                  }}
                >
                  <option value="dark">暗色</option>
                  <option value="light">亮色</option>
                  <option value="system">跟随系统</option>
                </select>
              </Field>
              <Field label="框选截屏快捷键" hint="例如 Alt+A / Ctrl+Shift+A">
                <input
                  type="text"
                  value={draft.hotkeyCapture}
                  onChange={(e) => set("hotkeyCapture", e.target.value)}
                />
              </Field>
              <Field label="全屏识别快捷键">
                <input
                  type="text"
                  value={draft.hotkeyFullscreen}
                  onChange={(e) => set("hotkeyFullscreen", e.target.value)}
                />
              </Field>
              <Field label="框选前隐藏本程序" hint="截图里不会出现本程序窗口；识别完成或取消后自动恢复">
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={draft.hideOnRegionCapture}
                    onChange={(e) => set("hideOnRegionCapture", e.target.checked)}
                  />
                  <span>{draft.hideOnRegionCapture ? "隐藏" : "不隐藏"}</span>
                </label>
              </Field>
              <Field label="全屏识别前隐藏本程序" hint="与框选分开设置；截图后立即恢复窗口">
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={draft.hideOnFullscreenCapture}
                    onChange={(e) => set("hideOnFullscreenCapture", e.target.checked)}
                  />
                  <span>{draft.hideOnFullscreenCapture ? "隐藏" : "不隐藏"}</span>
                </label>
              </Field>
              <Field label="默认导出格式">
                <select value={draft.outputFormat} onChange={(e) => set("outputFormat", e.target.value)}>
                  <option value="txt">TXT</option>
                  <option value="md">Markdown</option>
                  <option value="json">JSON</option>
                  <option value="csv">CSV</option>
                </select>
              </Field>
              <Field label="导出目录" hint="留空则输出到源文件同目录">
                <div className="row-inline">
                  <input type="text" placeholder="源文件目录" value={draft.saveDir} onChange={(e) => set("saveDir", e.target.value)} />
                  <button className="btn tiny" onClick={pickDir}>
                    选择
                  </button>
                </div>
              </Field>
            </div>
          </section>

          <section>
            <h4>排障</h4>
            <div className="grid">
              <Field
                label="显示排障按钮"
                hint="在结果面板显示「诊断」「日志」按钮：诊断复制当前页全部识别行的文本/置信度/坐标，日志复制最近运行记录"
              >
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={draft.showDebugTools}
                    onChange={(e) => set("showDebugTools", e.target.checked)}
                  />
                  <span>{draft.showDebugTools ? "显示" : "隐藏"}</span>
                </label>
              </Field>
            </div>
          </section>

          <section>
            <h4>关于</h4>
            <div className="about">
              <div className="about-head">
                <span className="about-logo">文</span>
                <div>
                  <div className="about-name">
                    CrOCR
                    <span className="about-ver">v{env?.version ?? "0.2.0"}</span>
                  </div>
                  <div className="model-note">本地离线 OCR · 条码识别 · 电子书/文档解析</div>
                </div>
              </div>

              <div className="about-grid">
                <span className="about-key">作者</span>
                <span>CrazYan</span>
                <span className="about-key">邮箱</span>
                <span>
                  <button
                    className="link"
                    onClick={() => {
                      void navigator.clipboard
                        .writeText("cnzyan@qq.com")
                        .then(() => onNotify("邮箱已复制：cnzyan@qq.com"))
                        .catch(() => onNotify("cnzyan@qq.com"));
                    }}
                  >
                    cnzyan@qq.com
                  </button>
                </span>
                <span className="about-key">许可证</span>
                <span>MIT-NC License（No Claude：禁止用于 AI 训练/助手）</span>
                <span className="about-key">技术栈</span>
                <span>Rust · Tauri 2 · RapidOCR (PP-OCRv4) · ONNX Runtime · pdfium · rxing</span>
                <span className="about-key">数据目录</span>
                <span className="mono">{env?.dataDir ?? "-"}</span>
              </div>

              <details className="about-details">
                <summary>隐私声明</summary>
                <ul>
                  <li>所有识别均在本机完成，不上传图片、文档、视频、截图或识别结果，也不含任何统计埋点、不申请任何账号。</li>
                  <li>
                    联网行为只有三类，且都由你主动触发：①「下载高精度模型」；②「一键下载」ffmpeg / Ghostscript；③ 点击邮箱地址。前三者下载前会对候选源做小样本测速（约 256 KB）再连最快的源，候选源包含 hf-mirror 与 ghfast、gh-proxy、ghproxy.net 等公共 GitHub 镜像——这些镜像只能看到被请求的文件地址，看不到你的任何识别内容。
                  </li>
                  <li>
                    配置、可选模型、已下载的组件保存在上方「数据目录」（models/、components/），删除该目录即可清除全部本地数据；程序不安装后台服务，不留驻进程。
                  </li>
                  <li>
                    剪贴板仅在点击「复制」时写入，不读取剪贴板内容；只有你主动触发框选/全屏截屏时才会截屏，画面仅用于当次识别。
                  </li>
                  <li>
                    Ghostscript 的一键安装会请求管理员权限（Windows UAC 弹窗），由系统与 Ghostscript 官方安装器完成，本程序自身不提权、不修改系统设置。
                  </li>
                </ul>
              </details>

              <details className="about-details">
                <summary>开源引用与许可证</summary>
                <ul>
                  <li>Tauri 2（MIT / Apache-2.0）、Rust 生态 crates（多为 MIT / Apache-2.0）</li>
                  <li>ONNX Runtime（MIT）— 本地推理运行时</li>
                  <li>RapidOCR PP-OCRv4 模型（Apache-2.0）— 检测 / 识别 / 方向分类模型</li>
                  <li>pdfium（BSD-3-Clause）— PDF 渲染；pdfium-render（MIT）为 Rust 绑定</li>
                  <li>rxing / ZXing（Apache-2.0）— 条码与二维码识别</li>
                  <li>image、zip、quick-xml、xcap、base64、serde、anyhow 等（MIT / Apache-2.0）</li>
                  <li>
                    Ghostscript（AGPL-3.0）与 FFmpeg（LGPL / GPL，取决于发行版）：<b>不随本程序分发</b>，仅在你自行下载或安装后被调用处理 PS/EPS 与视频，相应许可与合规义务由所用发行版决定。
                  </li>
                  <li>安装包使用 NSIS 打包（zlib / libpng 许可）。</li>
                </ul>
              </details>

              <details className="about-details">
                <summary>未成年人保护</summary>
                <ul>
                  <li>本软件为离线生产力工具，不含社交、支付、广告、内容推荐或账号体系，不收集任何个人信息（包括未成年人的个人信息）。</li>
                  <li>未成年人应在监护人指导下使用；识别内容的来源合法性、版权与适当性由使用者及其监护人负责。</li>
                  <li>请勿使用本工具处理违法、侵权或不宜接触的内容；监护人应合理设置使用时间与使用场景。</li>
                  <li>若监护人认为未成年人通过邮件等方式向作者提供了个人信息，可联系 cnzyan@qq.com 要求删除，作者将在核实后及时处理。</li>
                </ul>
              </details>

            </div>
          </section>

          <section className="env-box">
            <h4>运行环境</h4>
            <div className="env-list">
              <span className={env?.onnx ? "ok" : "bad"}>ONNX Runtime {env?.onnx ? "已加载" : "缺失"}</span>
              <span className={env?.models ? "ok" : "bad"}>OCR 模型 {env?.models ? "已就绪" : "缺失"}</span>
              <span className={env?.pdfium ? "ok" : "bad"}>pdfium {env?.pdfium ? "已加载" : "缺失"}</span>
              <span className={env?.ffmpeg ? "ok" : "bad"}>ffmpeg {env?.ffmpeg ? "可用" : "缺失"}</span>
              <span className={env?.ghostscript ? "ok" : "bad"}>
                Ghostscript {env?.ghostscript ? "可用" : "缺失"}
              </span>
              <span className={env?.gpuAvailable ? "ok" : "bad"}>
                GPU {env?.gpuActive ? "已启用 (DirectML)" : env?.gpuAvailable ? "可用（未启用）" : "缺少 DirectML.dll"}
              </span>
            </div>
            <div className="muted mono">数据目录: {env?.dataDir ?? "-"}</div>
          </section>
        </div>
        <footer className="modal-foot">
          <button className="btn tiny ghost" onClick={() => setDraft(defaultSettings())}>
            恢复默认
          </button>
          <button className="btn tiny" onClick={() => onReloadEnv()}>
            重新检测环境
          </button>
          <div className="spacer" />
          <button className="btn tiny" onClick={onClose}>
            取消
          </button>
          <button className="btn tiny primary" onClick={save}>
            保存
          </button>
        </footer>
      </div>
    </div>
  );
}

function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: React.ReactNode;
}) {
  return (
    <label className="field">
      <span className="field-label">{label}</span>
      {children}
      {hint && <span className="field-hint">{hint}</span>}
    </label>
  );
}

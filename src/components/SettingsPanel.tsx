import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api } from "../api";
import type { EnvInfo, Settings } from "../types";

export function defaultSettings(): Settings {
  return {
    textScore: 0.5,
    useCls: true,
    detLimitSideLen: 736,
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
    hotkeyCapture: "Alt+Shift+A",
    hotkeyFullscreen: "Alt+Shift+Q",
    outputFormat: "txt",
    saveDir: "",
  };
}

export function SettingsPanel({
  settings,
  env,
  onClose,
  onSaved,
  onReloadEnv,
  onNotify,
}: {
  settings: Settings;
  env: EnvInfo | null;
  onClose: () => void;
  onSaved: (s: Settings) => void;
  onReloadEnv: () => Promise<void>;
  onNotify: (msg: string) => void;
}) {
  const [draft, setDraft] = useState<Settings>({ ...settings });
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
              <Field label="检测边长" hint="短边缩放到该值再检测，越大越慢">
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
              <Field label="最大边长" hint="超过则先等比缩小，控制内存">
                <input
                  type="number"
                  step="100"
                  min="720"
                  max="4000"
                  value={draft.maxSideLen}
                  onChange={(e) => set("maxSideLen", Number(e.target.value))}
                />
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
                </div>
              </Field>
            </div>
          </section>

          <section>
            <h4>界面与输出</h4>
            <div className="grid">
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

          <section className="env-box">
            <h4>运行环境</h4>
            <div className="env-list">
              <span className={env?.onnx ? "ok" : "bad"}>ONNX Runtime {env?.onnx ? "已加载" : "缺失"}</span>
              <span className={env?.models ? "ok" : "bad"}>OCR 模型 {env?.models ? "已就绪" : "缺失"}</span>
              <span className={env?.pdfium ? "ok" : "bad"}>pdfium {env?.pdfium ? "已加载" : "缺失"}</span>
              <span className={env?.ffmpeg ? "ok" : "bad"}>ffmpeg {env?.ffmpeg ? "可用" : "缺失"}</span>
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

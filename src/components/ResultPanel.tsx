import { useEffect, useMemo, useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api } from "../api";
import { KIND_LABEL, STATUS_LABEL, type TaskInfo } from "../types";

type View = "text" | "overlay" | "lines";

export function ResultPanel({
  task,
  format,
  hotkeyCapture,
  hotkeyFullscreen,
  onNotify,
}: {
  task: TaskInfo | null;
  format: string;
  hotkeyCapture: string;
  hotkeyFullscreen: string;
  onNotify: (msg: string) => void;
}) {
  const [view, setView] = useState<View>("text");
  const [unitIdx, setUnitIdx] = useState(0);

  useEffect(() => {
    setUnitIdx(0);
  }, [task?.id, task?.result]);

  const units = task?.result?.units ?? [];
  const unit = units[Math.min(unitIdx, Math.max(units.length - 1, 0))];
  const allText = useMemo(() => {
    if (!task?.result) return "";
    if (units.length <= 1) return task.result.text;
    return units
      .map((u) => `【${u.label}】\n${u.lines.map((l) => l.text).join("\n")}`)
      .join("\n\n");
  }, [task?.result, units]);

  const currentText = useMemo(() => {
    if (!unit) return "";
    if (units.length <= 1) return unit.lines.map((l) => l.text).join("\n");
    return unit.lines.map((l) => l.text).join("\n");
  }, [unit, units.length]);

  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      onNotify("已复制到剪贴板");
    } catch {
      onNotify("复制失败");
    }
  };

  const doExport = async () => {
    if (!task) return;
    try {
      const path = await api.exportTask(task.id, format, null);
      onNotify(`已导出: ${path}`);
    } catch (err) {
      onNotify(`导出失败: ${err}`);
    }
  };

  if (!task) {
    return (
      <section className="detail empty">
        <div className="detail-empty">
          <div className="big">本地离线 OCR</div>
          <p className="muted">
            图片 · PDF · OFD · 截屏 · 视频逐帧
            <br />
            全部在本地完成，不上传任何数据
          </p>
          <ul className="tips">
            <li>拖入多个文件或整个文件夹即可批量识别</li>
            <li>
              {hotkeyCapture} 框选截屏识别，{hotkeyFullscreen} 全屏识别
            </li>
            <li>视频可按时间间隔抽帧并自动忽略近似帧</li>
          </ul>
        </div>
      </section>
    );
  }

  return (
    <section className="detail">
      <header className="detail-head">
        <div className="detail-title" title={task.path}>
          {task.name}
        </div>
        <div className="detail-meta">
          <span className={`badge ${task.kind}`}>{KIND_LABEL[task.kind]}</span>
          <span className={`status ${task.status}`}>{STATUS_LABEL[task.status]}</span>
          {task.result && (
            <span className="muted">
              {task.result.totalUnits} 单元 · {(task.result.elapsedMs / 1000).toFixed(1)}s
            </span>
          )}
        </div>
        <div className="detail-actions">
          <div className="tabs">
            <button className={view === "text" ? "tab active" : "tab"} onClick={() => setView("text")}>
              文本
            </button>
            <button
              className={view === "overlay" ? "tab active" : "tab"}
              onClick={() => setView("overlay")}
              disabled={!unit?.preview}
            >
              叠框
            </button>
            <button className={view === "lines" ? "tab active" : "tab"} onClick={() => setView("lines")}>
              明细
            </button>
          </div>
          <button className="btn tiny" onClick={() => copy(view === "text" ? allText : currentText)}>
            复制
          </button>
          <button className="btn tiny" onClick={doExport} disabled={!task.result}>
            导出 {format.toUpperCase()}
          </button>
          <button
            className="btn tiny ghost"
            onClick={() => revealItemInDir(task.path).catch(() => onNotify("无法打开目录"))}
            title="打开所在目录"
          >
            📁
          </button>
        </div>
      </header>

      {units.length > 1 && (
        <div className="unit-strip">
          {units.map((u, i) => (
            <button
              key={u.index}
              className={`unit-chip ${i === unitIdx ? "active" : ""}`}
              onClick={() => setUnitIdx(i)}
              title={`${u.label} · ${u.lines.length} 行`}
            >
              {u.label}
            </button>
          ))}
        </div>
      )}

      {task.status === "running" && (
        <div className="detail-progress">
          <div className="bar">
            <div style={{ width: `${Math.max(3, task.progress * 100)}%` }} />
          </div>
          <span className="muted">
            {task.stage} {Math.round(task.progress * 100)}%
          </span>
        </div>
      )}

      <div className="detail-body">
        {task.status === "failed" && (
          <div className="alert error">{task.message ?? "识别失败"}</div>
        )}

        {view === "text" && (
          <>
            {task.result && !task.result.text && (
              <div className="alert">未识别到文字，可尝试提高图片清晰度或降低置信度阈值</div>
            )}
            <textarea className="text-view" readOnly value={allText} spellCheck={false} />
          </>
        )}

        {view === "overlay" && unit && (
          <div className="overlay-view">
            <div className="img-wrap">
              {unit.preview && <img src={unit.preview} alt={unit.label} />}
              <svg viewBox={`0 0 ${unit.width} ${unit.height}`} preserveAspectRatio="none">
                {unit.lines.map((line, i) => (
                  <polygon
                    key={i}
                    points={chunk(line.polygon)}
                    className={line.score < 0.75 ? "box low" : "box"}
                  >
                    <title>{`${line.text} (${(line.score * 100).toFixed(1)}%)`}</title>
                  </polygon>
                ))}
              </svg>
            </div>
          </div>
        )}

        {view === "lines" && unit && (
          <div className="lines">
            {unit.lines.map((line, i) => (
              <div className="line" key={i}>
                <span className="score">{Math.round(line.score * 100)}%</span>
                <span className="line-text">{line.text}</span>
              </div>
            ))}
            {!unit.lines.length && <div className="muted">该单元未识别到文字</div>}
          </div>
        )}
      </div>
    </section>
  );
}

function chunk(points: number[]) {
  const out: string[] = [];
  for (let i = 0; i + 1 < points.length; i += 2) out.push(`${points[i]},${points[i + 1]}`);
  return out.join(" ");
}

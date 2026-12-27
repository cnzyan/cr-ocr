import React, { useEffect, useMemo, useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api } from "../api";
import { KIND_LABEL, STATUS_LABEL, type OcrUnit, type TaskInfo } from "../types";

type View = "text" | "overlay" | "lines";

export function ResultPanel({
  task,
  tasks,
  format,
  hotkeyCapture,
  hotkeyFullscreen,
  onNotify,
  onSelectTask,
}: {
  task: TaskInfo | null;
  tasks: TaskInfo[];
  format: string;
  hotkeyCapture: string;
  hotkeyFullscreen: string;
  onNotify: (msg: string) => void;
  onSelectTask: (id: string) => void;
}) {
  const [view, setView] = useState<View>("text");
  const [unitIdx, setUnitIdx] = useState(0);
  const [findOpen, setFindOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [crossBatch, setCrossBatch] = useState(false);
  const [activeHit, setActiveHit] = useState(0);
  // 每个单元（图片 / PDF 页 / 视频帧）独立记忆是否按原图排版
  const [layoutUnits, setLayoutUnits] = useState<Set<string>>(new Set());

  useEffect(() => {
    setUnitIdx(0);
  }, [task?.id, task?.result]);

  const units = task?.result?.units ?? [];
  const unit = units[Math.min(unitIdx, Math.max(units.length - 1, 0))];

  const keyOf = (u: OcrUnit) => `${task?.id ?? ""}:${u.index}`;
  const isLayout = (u: OcrUnit) => layoutUnits.has(keyOf(u));

  const toggleLayout = (u: OcrUnit) => {
    setLayoutUnits((prev) => {
      const next = new Set(prev);
      const key = keyOf(u);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const toggleAllLayout = () => {
    setLayoutUnits((prev) => {
      const allOn = units.length > 0 && units.every((u) => prev.has(keyOf(u)));
      if (allOn) return new Set();
      const next = new Set(prev);
      units.forEach((u) => next.add(keyOf(u)));
      return next;
    });
  };

  const textOf = (u: OcrUnit) =>
    isLayout(u) ? u.layoutText || plainText(u) : plainText(u);

  const allText = useMemo(() => {
    if (!task?.result) return "";
    if (units.length <= 1) return units.length ? textOf(units[0]) : task.result.text;
    return units.map((u) => `【${u.label}】\n${textOf(u)}`).join("\n\n");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [task?.result, units, layoutUnits]);

  const currentText = unit ? textOf(unit) : "";
  const barHits = units.flatMap((u) => u.barcodes ?? []);

  // ---- 查找 ----
  const needle = query.trim().toLowerCase();
  const unitTexts = units.map((u) => ({ key: keyOf(u), label: u.label, text: textOf(u) }));
  const localHits: { unitIndex: number; start: number }[] = [];
  if (needle) {
    unitTexts.forEach((ut, unitIndex) => {
      const lower = ut.text.toLowerCase();
      let from = 0;
      while (true) {
        const at = lower.indexOf(needle, from);
        if (at < 0) break;
        localHits.push({ unitIndex, start: at });
        from = at + needle.length;
      }
    });
  }
  const batchHits = useMemo(() => {
    if (!needle || !crossBatch) return [];
    const out: { taskId: string; taskName: string; label: string; snippet: string }[] = [];
    for (const t of tasks) {
      t.result?.units.forEach((u) => {
        const text = u.layoutText && u.layoutText.length ? u.layoutText : u.lines.map((l) => l.text).join("\n");
        const lower = text.toLowerCase();
        const at = lower.indexOf(needle);
        if (at < 0) return;
        const snippet = text.slice(Math.max(0, at - 20), Math.min(text.length, at + needle.length + 30)).replace(/\n/g, " ");
        out.push({ taskId: t.id, taskName: t.name, label: u.label, snippet });
      });
    }
    return out.slice(0, 200);
  }, [needle, crossBatch, tasks]);

  const totalHits = localHits.length;
  const gotoHit = (delta: number) => {
    if (!totalHits) return;
    const next = (activeHit + delta + totalHits) % totalHits;
    setActiveHit(next);
    const hit = localHits[next];
    if (hit && hit.unitIndex !== unitIdx) setUnitIdx(hit.unitIndex);
    requestAnimationFrame(() => {
      document.getElementById(`hit-${next}`)?.scrollIntoView({ block: "center", behavior: "smooth" });
    });
  };
  const layoutList = units.filter((u) => isLayout(u)).map((u) => u.index);
  const layoutCount = layoutList.length;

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
      const path = await api.exportTask(task.id, format, null, layoutList);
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
            <li>文本可按原图版式排列，逐页/逐帧可单独切换</li>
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
          <button
            className={`btn tiny ${layoutCount ? "primary" : ""}`}
            onClick={() => (unit ? toggleLayout(unit) : undefined)}
            title="按原图位置还原缩进与多列（每个页/帧可单独切换）"
            disabled={!unit}
          >
            排版
          </button>
          <button
            className={`btn tiny ${units.length > 0 && units.every((u) => isLayout(u)) ? "primary" : ""}`}
            onClick={toggleAllLayout}
            title="一键对所有页/帧开启或关闭排版"
            disabled={!units.length}
          >
            全排
          </button>
          <button
            className={`btn tiny ghost ${findOpen ? "primary" : ""}`}
            onClick={() => setFindOpen((v) => !v)}
            title="查找（支持跨页与全部分批结果）"
          >
            🔍
          </button>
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
              className={`unit-chip ${i === unitIdx ? "active" : ""} ${isLayout(u) ? "laid" : ""}`}
              onClick={() => setUnitIdx(i)}
              title={`${u.label} · ${u.lines.length} 行${isLayout(u) ? " · 已排版" : ""}`}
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

      {findOpen && (
        <div className="find-panel">
          <div className="find-row">
            <input
              className="find-input"
              autoFocus
              placeholder={crossBatch ? "在所有任务结果中查找…" : "在当前任务的页/帧中查找…"}
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                setActiveHit(0);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  gotoHit(e.shiftKey ? -1 : 1);
                }
                if (e.key === "Escape") setFindOpen(false);
              }}
            />
            <span className="find-count">
              {needle ? (totalHits ? `${Math.min(activeHit + 1, totalHits)}/${totalHits}` : "0/0") : ""}
            </span>
            <button className="btn tiny ghost" onClick={() => gotoHit(-1)} disabled={!totalHits} title="上一个 (Shift+Enter)">
              ↑
            </button>
            <button className="btn tiny ghost" onClick={() => gotoHit(1)} disabled={!totalHits} title="下一个 (Enter)">
              ↓
            </button>
            <label className="find-scope">
              <input
                type="checkbox"
                checked={crossBatch}
                onChange={(e) => setCrossBatch(e.target.checked)}
              />
              全部分批
            </label>
            <button className="btn tiny ghost" onClick={() => setFindOpen(false)} title="关闭 (Esc)">
              ✕
            </button>
          </div>

          {crossBatch && needle && (
            <div className="find-results">
              {batchHits.length === 0 && <div className="muted">没有匹配</div>}
              {batchHits.map((hit, i) => (
                <button
                  key={i}
                  className="find-result"
                  onClick={() => onSelectTask(hit.taskId)}
                  title="点击切换到该任务"
                >
                  <span className="find-file">{hit.taskName}</span>
                  <span className="muted">{hit.label}</span>
                  <span className="find-snippet">{hit.snippet}</span>
                </button>
              ))}
            </div>
          )}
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
            {barHits.length > 0 && (
              <div className="barcode-row">
                <span className="muted">条码 {barHits.length}</span>
                {barHits.map((hit, i) => (
                  <button
                    key={i}
                    className="barcode-chip"
                    title={`${hit.format}：${hit.text}（点击复制）`}
                    onClick={() => copy(hit.text)}
                  >
                    <b>{hit.format}</b>
                    <span>{hit.text}</span>
                  </button>
                ))}
              </div>
            )}
            <div className="text-blocks">
              {units.map((u) => (
                <div className={`text-block ${isLayout(u) ? "laid" : ""}`} key={u.index}>
                  <div className="text-block-head">
                    <span className="muted">{units.length > 1 ? u.label : "识别文本"}</span>
                    <button
                      className={`btn tiny ${isLayout(u) ? "primary" : "ghost"}`}
                      onClick={() => toggleLayout(u)}
                      title={isLayout(u) ? "点击关闭排版" : "点击按原图排版"}
                    >
                      排版
                    </button>
                  </div>
                  <pre className="text-pre">
                    {renderHighlighted(textOf(u) || "（无文字）", needle, u.index, localHits, activeHit)}
                  </pre>
                </div>
              ))}
              {!units.length && <div className="muted">该任务没有识别结果</div>}
            </div>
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

/** 把文本里的命中片段包成 <mark>，并给当前命中加 id 以便滚动定位 */
function renderHighlighted(
  text: string,
  needle: string,
  unitIndex: number,
  hits: { unitIndex: number; start: number }[],
  activeHit: number,
) {
  if (!needle) return text;
  const lower = text.toLowerCase();
  const base = hits.findIndex((h) => h.unitIndex === unitIndex);
  const nodes: React.ReactNode[] = [];
  let from = 0;
  let k = 0;
  while (true) {
    const at = lower.indexOf(needle, from);
    if (at < 0) {
      nodes.push(text.slice(from));
      break;
    }
    if (at > from) nodes.push(text.slice(from, at));
    const global = base < 0 ? -1 : base + k;
    nodes.push(
      <mark
        key={`${at}-${k}`}
        id={global >= 0 ? `hit-${global}` : undefined}
        className={global === activeHit ? "hit active" : "hit"}
      >
        {text.slice(at, at + needle.length)}
      </mark>,
    );
    from = at + needle.length;
    k += 1;
  }
  return nodes;
}

function plainText(unit: OcrUnit) {
  return unit.lines.map((l) => l.text).join("\n");
}

function chunk(points: number[]) {
  const out: string[] = [];
  for (let i = 0; i + 1 < points.length; i += 2) out.push(`${points[i]},${points[i + 1]}`);
  return out.join(" ");
}

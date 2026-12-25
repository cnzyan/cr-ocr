import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { CaptureData } from "../types";

interface Sel {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

export function CaptureOverlay() {
  const [data, setData] = useState<CaptureData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [sel, setSel] = useState<Sel | null>(null);
  const [busy, setBusy] = useState(false);
  const anchor = useRef<{ x: number; y: number } | null>(null);
  const wrapRef = useRef<HTMLDivElement>(null);
  const imgRef = useRef<HTMLImageElement>(null);

  useEffect(() => {
    let alive = true;
    api
      .captureData()
      .then((d) => {
        if (alive) setData(d);
      })
      .catch((err) => {
        if (!alive) return;
        setError(String(err));
      });
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") void api.cancelCapture();
      if (e.key === "Enter" && sel) void confirm();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  // 用图片实际渲染尺寸换算物理像素，避免 DPI 缩放带来的偏差
  const ratio = () => {
    const img = imgRef.current;
    if (!img || !data) return { sx: 1, sy: 1 };
    const rect = img.getBoundingClientRect();
    return {
      sx: data.width / Math.max(rect.width, 1),
      sy: data.height / Math.max(rect.height, 1),
    };
  };

  const confirm = async (full?: boolean) => {
    if (busy) return;
    setBusy(true);
    try {
      if (!data) return;
      const { sx, sy } = ratio();
      const rect = full
        ? { x: 0, y: 0, width: data.width, height: data.height }
        : sel
          ? {
              x: Math.round(Math.min(sel.x0, sel.x1) * sx),
              y: Math.round(Math.min(sel.y0, sel.y1) * sy),
              width: Math.max(1, Math.round(Math.abs(sel.x1 - sel.x0) * sx)),
              height: Math.max(1, Math.round(Math.abs(sel.y1 - sel.y0) * sy)),
            }
          : null;
      await api.finishCapture(rect);
    } catch {
      await api.cancelCapture();
    }
  };

  if (!data) {
    return (
      <div className="capture-root capture-loading">
        <div className="capture-loading-box">
          <div className="spinner" />
          <span>{error ? `截屏失败：${error}` : "正在获取屏幕画面…"}</span>
          <button className="btn tiny ghost" onClick={() => void api.cancelCapture()}>
            关闭 (Esc)
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="capture-root">
      <div className="capture-stage" ref={wrapRef}>
        <img
          ref={imgRef}
          className="capture-img"
          src={data.image}
          draggable={false}
          alt=""
          onError={() => setError("画面解码失败")}
        />
        <div
          className="capture-mask"
          onMouseDown={(e) => {
            const rect = wrapRef.current!.getBoundingClientRect();
            const x = e.clientX - rect.left;
            const y = e.clientY - rect.top;
            anchor.current = { x, y };
            setSel({ x0: x, y0: y, x1: x, y1: y });
          }}
          onMouseMove={(e) => {
            if (!anchor.current) return;
            const rect = wrapRef.current!.getBoundingClientRect();
            setSel({
              x0: anchor.current.x,
              y0: anchor.current.y,
              x1: e.clientX - rect.left,
              y1: e.clientY - rect.top,
            });
          }}
          onMouseUp={() => {
            anchor.current = null;
          }}
        />
        {sel && <SelectionBox sel={sel} sx={ratio().sx} sy={ratio().sy} />}
      </div>
      <div className="capture-tip">
        <span>拖拽框选需要识别的区域</span>
        <span className="muted">Enter 确认 · Esc 取消 · 双击整屏</span>
        <div className="capture-buttons">
          <button className="btn tiny primary" onClick={() => void confirm()} disabled={!sel && !busy}>
            识别选区
          </button>
          <button className="btn tiny" onClick={() => void confirm(true)}>
            整屏识别
          </button>
          <button className="btn tiny ghost" onClick={() => void api.cancelCapture()}>
            取消
          </button>
        </div>
      </div>
    </div>
  );
}

function SelectionBox({ sel, sx, sy }: { sel: Sel; sx: number; sy: number }) {
  const x = Math.min(sel.x0, sel.x1);
  const y = Math.min(sel.y0, sel.y1);
  const w = Math.abs(sel.x1 - sel.x0);
  const h = Math.abs(sel.y1 - sel.y0);
  return (
    <div className="capture-sel" style={{ left: x, top: y, width: w, height: h }}>
      <span className="capture-size">
        {Math.round(w * sx)} × {Math.round(h * sy)}
      </span>
    </div>
  );
}

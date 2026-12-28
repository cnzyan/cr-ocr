import { KIND_LABEL, STATUS_LABEL, type TaskInfo } from "../types";

function fmtSize(bytes: number) {
  if (!bytes) return "-";
  const units = ["B", "KB", "MB", "GB"];
  let v = bytes;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${v.toFixed(i === 0 ? 0 : 1)}${units[i]}`;
}

export function Queue({
  tasks,
  selectedId,
  onSelect,
  onStart,
  onCancel,
  onRemove,
}: {
  tasks: TaskInfo[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onStart: (id: string) => void;
  onCancel: (id: string) => void;
  onRemove: (id: string) => void;
}) {
  if (!tasks.length) {
    return (
      <div className="queue empty">
        <div>还没有待识别的文件</div>
        <div className="muted">拖拽文件到上方区域，或使用右上角截屏识别</div>
      </div>
    );
  }

  return (
    <div className="queue">
      {tasks.map((task) => {
        const active = task.id === selectedId;
        return (
          <div
            key={task.id}
            className={`row ${active ? "active" : ""} ${task.status}`}
            onClick={() => onSelect(task.id)}
          >
            <span className={`badge ${task.kind}`}>{KIND_LABEL[task.kind]}</span>
            <div className="row-main">
              <div className="row-title" title={task.path}>
                {task.name}
              </div>
              <div className="row-sub">
                <span className={`status ${task.status}`}>{STATUS_LABEL[task.status]}</span>
                <span className="muted">{fmtSize(task.size)}</span>
                {task.status === "running" && (
                  <span className="muted">
                    {task.stage} {Math.round(task.progress * 100)}%
                  </span>
                )}
                {task.status === "done" && task.result && (
                  <span className="muted">
                    {task.result.totalUnits > 1 ? `${task.result.totalUnits} 个单元 · ` : ""}
                    {(task.result.elapsedMs / 1000).toFixed(1)}s
                    {task.result.skippedUnits ? ` · 跳过 ${task.result.skippedUnits} 近似帧` : ""}
                  </span>
                )}
                {task.status === "failed" && task.message && (
                  <span className="error-text" title={task.message}>
                    {task.message}
                  </span>
                )}
              </div>
              {task.status === "running" && (
                <div className="bar">
                  <div style={{ width: `${Math.max(3, task.progress * 100)}%` }} />
                </div>
              )}
            </div>
            <div className="row-actions" onClick={(e) => e.stopPropagation()}>
              {(task.status === "pending" ||
                task.status === "failed" ||
                task.status === "canceled" ||
                task.status === "done") && (
                <button
                  className="btn tiny primary"
                  onClick={() => onStart(task.id)}
                  title={task.status === "done" ? "重新识别该文件" : "开始识别"}
                >
                  {task.status === "done" ? "重识别" : "开始"}
                </button>
              )}
              {task.status === "running" && (
                <button className="btn tiny" onClick={() => onCancel(task.id)}>
                  取消
                </button>
              )}
              <button className="btn tiny ghost" onClick={() => onRemove(task.id)} title="移除">
                ✕
              </button>
            </div>
          </div>
        );
      })}
    </div>
  );
}

//! 任务队列、后台工作线程与结果导出。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Result};
use image::RgbImage;
use tauri::{AppHandle, Emitter, Manager};

use crate::formats::{self, screen, RunCtx};
use crate::model::{OcrUnit, Settings, TaskInfo, TaskKind, TaskResult, TaskStatus};
use crate::ocr::OcrEngine;

pub struct AppState {
    pub tasks: Mutex<Vec<TaskInfo>>,
    pub settings: Mutex<Settings>,
    pub cancel_flags: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub queued: Mutex<HashSet<String>>,
    pub engine: Mutex<Option<OcrEngine>>,
    pub queue: Mutex<Option<Receiver<String>>>,
    pub sender: Sender<String>,
    pub capture: Mutex<Option<screen::MonitorShot>>,
    pub capture_preview: Mutex<Option<String>>,
    pub pending_images: Mutex<HashMap<String, RgbImage>>,
    pub data_dir: PathBuf,
    pub config_path: PathBuf,
    /// 已注册的快捷键签名，避免重复注册
    pub hotkey_sig: Mutex<String>,
    /// 启动时注册快捷键的告警
    pub hotkey_warnings: Mutex<Vec<String>>,
    /// 环境探测结果缓存（探测较慢，异步填充）
    pub env_cache: Mutex<Option<crate::model::EnvInfo>>,
    pub env_probing: Mutex<bool>,
}

impl AppState {
    pub fn new(data_dir: PathBuf) -> Arc<Self> {
        let (sender, receiver) = channel();
        let config_path = data_dir.join("settings.json");
        let settings = load_settings(&config_path);
        Arc::new(Self {
            tasks: Mutex::new(Vec::new()),
            settings: Mutex::new(settings),
            cancel_flags: Mutex::new(HashMap::new()),
            queued: Mutex::new(HashSet::new()),
            engine: Mutex::new(None),
            queue: Mutex::new(Some(receiver)),
            sender,
            capture: Mutex::new(None),
            capture_preview: Mutex::new(None),
            pending_images: Mutex::new(HashMap::new()),
            data_dir,
            config_path,
            hotkey_sig: Mutex::new(String::new()),
            hotkey_warnings: Mutex::new(Vec::new()),
            env_cache: Mutex::new(None),
            env_probing: Mutex::new(false),
        })
    }

    pub fn settings_snapshot(&self) -> Settings {
        self.settings.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn reset_engine(&self) {
        if let Ok(mut guard) = self.engine.lock() {
            *guard = None;
        }
    }
}

fn load_settings(path: &Path) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
        .unwrap_or_default()
}

pub fn save_settings(path: &Path, settings: &Settings) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(path, serde_json::to_string_pretty(settings)?)?;
    Ok(())
}

pub fn new_id() -> String {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("{:x}{:x}", n.as_micros(), n.subsec_nanos())
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn emit_task(app: &AppHandle, task: &TaskInfo) {
    let _ = app.emit("task-update", task.clone());
}

fn update_task<F: FnOnce(&mut TaskInfo)>(app: &AppHandle, state: &AppState, id: &str, f: F) -> Option<TaskInfo> {
    let mut snapshot = None;
    if let Ok(mut tasks) = state.tasks.lock() {
        if let Some(task) = tasks.iter_mut().find(|t| t.id == id) {
            f(task);
            snapshot = Some(task.clone());
        }
    }
    if let Some(task) = &snapshot {
        emit_task(app, task);
    }
    snapshot
}

pub fn spawn_worker(app: AppHandle, state: Arc<AppState>) {
    let receiver = {
        let mut guard = match state.queue.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        guard.take()
    };
    let Some(receiver) = receiver else { return };

    std::thread::spawn(move || {
        for id in receiver {
            process_task(&app, &state, &id);
        }
    });
}

fn process_task(app: &AppHandle, state: &Arc<AppState>, id: &str) {
    if let Ok(mut queued) = state.queued.lock() {
        queued.remove(id);
    }
    let (path, kind, name) = {
        let Ok(tasks) = state.tasks.lock() else { return };
        let Some(task) = tasks.iter().find(|t| t.id == id) else { return };
        (task.path.clone(), task.kind.clone(), task.name.clone())
    };

    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut flags) = state.cancel_flags.lock() {
        flags.insert(id.to_string(), Arc::clone(&cancel));
    }

    update_task(app, state, id, |t| {
        t.status = TaskStatus::Running;
        t.progress = 0.0;
        t.stage = "准备中".to_string();
        t.message = None;
        t.result = None;
    });

    let settings = state.settings_snapshot();

    let result = (|| -> Result<TaskResult> {
        let mut engine_guard = state.engine.lock().map_err(|_| anyhow!("引擎状态锁定失败"))?;
        if engine_guard.is_none() {
            let model_dir = crate::models::resolve_dir(
                &state.data_dir,
                &settings.model_profile,
                &settings.custom_model_dir,
            );
            *engine_guard = Some(crate::ocr::create_engine(&model_dir, settings.ocr_config())?);
        }
        let engine = engine_guard.as_mut().unwrap();

        let app_handle = app.clone();
        let task_id = id.to_string();
        let state_ref = Arc::clone(state);
        let mut last_emit = Instant::now() - Duration::from_secs(1);
        let progress_cb = Box::new(move |progress: f32, stage: &str| {
            if last_emit.elapsed() < Duration::from_millis(180) {
                return;
            }
            last_emit = Instant::now();
            update_task(&app_handle, &state_ref, &task_id, |t| {
                t.progress = progress;
                t.stage = stage.to_string();
            });
        });

        let mut ctx = RunCtx::new(engine, &settings, Arc::clone(&cancel), progress_cb);

        match kind {
            TaskKind::Image => formats::image::run(&mut ctx, Path::new(&path)),
            TaskKind::Pdf => formats::pdf::run(&mut ctx, Path::new(&path)),
            TaskKind::Ofd => formats::ofd::run(&mut ctx, Path::new(&path)),
            TaskKind::Doc => formats::docs::run(&mut ctx, Path::new(&path)),
            TaskKind::Video => formats::video::run(&mut ctx, Path::new(&path)),
            TaskKind::Capture => {
                let image = state
                    .pending_images
                    .lock()
                    .ok()
                    .and_then(|mut m| m.remove(id))
                    .ok_or_else(|| anyhow!("截图数据已失效"))?;
                formats::image::run_from_rgb(&mut ctx, &image, "截屏")
            }
        }
    })();

    if let Ok(mut flags) = state.cancel_flags.lock() {
        flags.remove(id);
    }

    let cancelled = cancel.load(Ordering::Relaxed);
    match result {
        Ok(result) => {
            let empty_note = result.text.trim().is_empty();
            let snapshot = update_task(app, state, id, |t| {
                t.status = TaskStatus::Done;
                t.progress = 1.0;
                t.stage = "完成".to_string();
                t.result = Some(result);
                t.message = if empty_note { Some("未识别到文字".to_string()) } else { None };
            });
            if let Some(task) = snapshot {
                if task.kind == TaskKind::Capture {
                    finish_capture_ui(app, &task);
                }
            }
        }
        Err(err) => {
            let msg = format!("{err:#}");
            update_task(app, state, id, |t| {
                t.status = if cancelled { TaskStatus::Canceled } else { TaskStatus::Failed };
                t.stage = "已结束".to_string();
                t.message = Some(msg);
            });
            let _ = name;
        }
    }
}

fn finish_capture_ui(app: &AppHandle, task: &TaskInfo) {
    if let Some(window) = app.get_webview_window("capture") {
        let _ = window.close();
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.show();
        let _ = main.unminimize();
        let _ = main.set_focus();
    }
    let _ = app.emit("capture-done", task.clone());
}

pub fn enqueue(state: &AppState, ids: Vec<String>) {
    for id in ids {
        // 已在运行或已在队列中的任务不重复入队
        if let Ok(mut queued) = state.queued.lock() {
            if !queued.insert(id.clone()) {
                continue;
            }
        }
        if let Ok(tasks) = state.tasks.lock() {
            if let Some(task) = tasks.iter().find(|t| t.id == id) {
                if task.status == TaskStatus::Running {
                    if let Ok(mut queued) = state.queued.lock() {
                        queued.remove(&id);
                    }
                    continue;
                }
            }
        }
        let _ = state.sender.send(id);
    }
}

pub fn cancel(state: &AppState, id: &str) {
    if let Ok(flags) = state.cancel_flags.lock() {
        if let Some(flag) = flags.get(id) {
            flag.store(true, Ordering::Relaxed);
        }
    }
    // 排队中的任务直接标记取消
    if let Ok(mut tasks) = state.tasks.lock() {
        if let Some(task) = tasks.iter_mut().find(|t| t.id == id) {
            if task.status == TaskStatus::Pending {
                task.status = TaskStatus::Canceled;
                task.stage = "已取消".to_string();
            }
        }
    }
}

// ---------------- 导出 ----------------

pub fn export_task(
    state: &AppState,
    id: &str,
    format: &str,
    target: Option<String>,
    layout_units: &[u32],
) -> Result<String> {
    let task = {
        let tasks = state.tasks.lock().map_err(|_| anyhow!("任务状态锁定失败"))?;
        tasks
            .iter()
            .find(|t| t.id == id)
            .cloned()
            .ok_or_else(|| anyhow!("任务不存在"))?
    };
    let result = task.result.as_ref().ok_or_else(|| anyhow!("该任务还没有识别结果"))?;
    let content = render(task.name.as_str(), result, format, layout_units);

    let settings = state.settings_snapshot();
    let dir = if let Some(target) = target {
        let p = PathBuf::from(target);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        std::fs::write(&p, content)?;
        return Ok(p.to_string_lossy().to_string());
    } else if !settings.save_dir.trim().is_empty() {
        PathBuf::from(settings.save_dir.trim())
    } else if !task.path.is_empty() {
        Path::new(&task.path).parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."))
    } else {
        PathBuf::from(&state.data_dir)
    };
    std::fs::create_dir_all(&dir).ok();

    let stem = if task.path.is_empty() {
        format!("截图-{}", now_ms())
    } else {
        Path::new(&task.path)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "ocr".to_string())
    };
    let ext = normalize_format(format);
    let mut out = dir.join(format!("{stem}.ocr.{ext}"));
    let mut counter = 1;
    while out.exists() {
        out = dir.join(format!("{stem}.ocr-{counter}.{ext}"));
        counter += 1;
    }
    std::fs::write(&out, content)?;
    Ok(out.to_string_lossy().to_string())
}

pub fn export_all(state: &AppState, format: &str, target: Option<String>) -> Result<String> {
    let tasks: Vec<TaskInfo> = {
        let guard = state.tasks.lock().map_err(|_| anyhow!("任务状态锁定失败"))?;
        guard.iter().filter(|t| t.result.is_some()).cloned().collect()
    };
    if tasks.is_empty() {
        return Err(anyhow!("没有可导出的结果"));
    }
    let mut content = String::new();
    for task in &tasks {
        let result = task.result.as_ref().unwrap();
        let ext = normalize_format(format);
        if ext == "json" {
            content.push_str(&serde_json::to_string_pretty(&serde_json::json!({
                "file": task.name,
                "text": result.text,
                "units": result.units,
            }))?);
            content.push_str("\n\n");
        } else if ext == "csv" {
            content.push_str(&render_csv(&task.name, result));
        } else {
            content.push_str(&format!("## {}\n\n{}\n\n", task.name, result.text));
        }
    }

    let settings = state.settings_snapshot();
    let dir = if let Some(target) = target {
        let p = PathBuf::from(target);
        if p.is_dir() {
            p
        } else {
            std::fs::write(&p, content)?;
            return Ok(p.to_string_lossy().to_string());
        }
    } else if !settings.save_dir.trim().is_empty() {
        PathBuf::from(settings.save_dir.trim())
    } else {
        PathBuf::from(&state.data_dir)
    };
    std::fs::create_dir_all(&dir).ok();
    let ext = normalize_format(format);
    let out = dir.join(format!("批量识别-{}.{ext}", now_ms()));
    std::fs::write(&out, content)?;
    Ok(out.to_string_lossy().to_string())
}

fn normalize_format(format: &str) -> &'static str {
    match format.to_ascii_lowercase().as_str() {
        "md" | "markdown" => "md",
        "json" => "json",
        "csv" => "csv",
        _ => "txt",
    }
}

/// 单个单元的输出文本：按前端选择决定是否使用版式还原
fn unit_text(unit: &OcrUnit, layout_units: &[u32]) -> String {
    if layout_units.contains(&unit.index) && !unit.layout_text.is_empty() {
        unit.layout_text.clone()
    } else {
        unit.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")
    }
}

fn render(name: &str, result: &TaskResult, format: &str, layout_units: &[u32]) -> String {
    match normalize_format(format) {
        "json" => serde_json::to_string_pretty(&serde_json::json!({
            "file": name,
            "elapsedMs": result.elapsed_ms,
            "skippedUnits": result.skipped_units,
            "text": result.text,
            "units": result.units,
        }))
        .unwrap_or_default(),
        "csv" => render_csv(name, result),
        "md" => {
            let mut out = format!("# {name}\n\n");
            for unit in &result.units {
                if result.units.len() > 1 {
                    out.push_str(&format!("## {}\n\n", unit.label));
                }
                out.push_str(&unit_text(unit, layout_units));
                out.push('\n');
                if !unit.barcodes.is_empty() {
                    out.push('\n');
                    for b in &unit.barcodes {
                        out.push_str(&format!("> 条码 [{}] {}\n", b.format, b.text));
                    }
                }
                out.push('\n');
            }
            out
        }
        _ => {
            if result.units.is_empty() {
                result.text.clone()
            } else if result.units.len() == 1 {
                let unit = &result.units[0];
                let mut text = unit_text(unit, layout_units);
                for b in &unit.barcodes {
                    text.push_str(&format!("\n[{}] {}", b.format, b.text));
                }
                text
            } else {
                result
                    .units
                    .iter()
                    .map(|u| {
                        let mut text = format!("【{}】\n{}", u.label, unit_text(u, layout_units));
                        for b in &u.barcodes {
                            text.push_str(&format!("\n[{}] {}", b.format, b.text));
                        }
                        text
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n")
            }
        }
    }
}

fn render_csv(name: &str, result: &TaskResult) -> String {
    let mut out = String::from("文件,单元,序号,文本,置信度\n");
    for unit in &result.units {
        for (i, line) in unit.lines.iter().enumerate() {
            out.push_str(&format!(
                "{},{},{},{},{:.3}\n",
                csv_escape(name),
                csv_escape(&unit.label),
                i + 1,
                csv_escape(&line.text),
                line.score
            ));
        }
    }
    out
}

fn csv_escape(s: &str) -> String {
    let needs = s.contains(',') || s.contains('"') || s.contains('\n');
    if needs {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// 把多个识别单元拼成纯文本
#[allow(dead_code)]
pub fn units_text(units: &[OcrUnit]) -> String {
    units
        .iter()
        .map(|u| u.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"))
        .collect::<Vec<_>>()
        .join("\n")
}

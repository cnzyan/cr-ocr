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

/// 并发许可（Drop 时归还原位，避免 panic 泄漏名额）
pub struct Permit {
    state: Arc<AppState>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.state.release_permit();
    }
}

pub struct AppState {
    pub tasks: Mutex<Vec<TaskInfo>>,
    pub settings: Mutex<Settings>,
    pub cancel_flags: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub queued: Mutex<HashSet<String>>,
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
    /// 并发闸门（limit 为上限，in_use 为正在执行数）
    pub gate: Mutex<(usize, usize)>,
    pub gate_cv: std::sync::Condvar,
    /// 引擎代次：设置变更后自增，工作线程据此重建引擎
    pub engine_gen: std::sync::atomic::AtomicU64,
    /// 实际是否在用 GPU（回退 CPU 时由工作线程写回）
    pub gpu_in_use: std::sync::atomic::AtomicBool,
    /// DirectML 运行期出错后置 true，后续一律用 CPU
    pub gpu_disabled: std::sync::atomic::AtomicBool,
    /// 已完成的识别任务数（用于 GPU 会话定期重建）
    pub tasks_done: std::sync::atomic::AtomicU64,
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
            gate: Mutex::new((1, 0)),
            gate_cv: std::sync::Condvar::new(),
            engine_gen: std::sync::atomic::AtomicU64::new(0),
            gpu_in_use: std::sync::atomic::AtomicBool::new(false),
            gpu_disabled: std::sync::atomic::AtomicBool::new(false),
            tasks_done: std::sync::atomic::AtomicU64::new(0),
        })
    }

    pub fn settings_snapshot(&self) -> Settings {
        self.settings.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn reset_engine(&self) {
        self.engine_gen
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// 设置并发上限（运行时可调；只改上限，不影响已在执行的任务）
    pub fn set_concurrency(&self, n: usize) {
        let n = n.clamp(1, 4);
        let mut guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        guard.0 = n;
        drop(guard);
        self.gate_cv.notify_all();
    }

    fn acquire_permit_guard(self: &Arc<Self>) -> Permit {
        self.acquire_permit();
        Permit { state: Arc::clone(self) }
    }

    fn acquire_permit(&self) {
        let mut guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        while guard.1 >= guard.0 {
            guard = self.gate_cv.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        guard.1 += 1;
    }

    fn release_permit(&self) {
        if let Ok(mut guard) = self.gate.lock() {
            guard.1 = guard.1.saturating_sub(1);
        }
        self.gate_cv.notify_all();
    }
}

fn load_settings(path: &Path) -> Settings {
    let mut settings = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
        .unwrap_or_default();
    // 旧版本默认 736 会明显丢小字（表格里的房间号/床位号），自动迁移到 1280
    if settings.det_limit_type == "max" && settings.det_limit_side_len < 960 {
        settings.det_limit_side_len = 1280;
    }
    settings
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
    let rx = Arc::new(Mutex::new(receiver));

    // 最多 4 个工作线程（实际并发由设置里的「并发任务数」通过信号量限制），
    // 每个线程持有自己的引擎实例，避免 Session 的 &mut 冲突。
    for _ in 0..4 {
        let app = app.clone();
        let state = Arc::clone(&state);
        let rx = Arc::clone(&rx);
        std::thread::spawn(move || {
            let mut engine: Option<OcrEngine> = None;
            let mut engine_gen = u64::MAX;
            loop {
                let id = {
                    let guard = match rx.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    match guard.recv() {
                        Ok(id) => id,
                        Err(_) => break,
                    }
                };
                if std::env::var_os("CR_DEBUG").is_some() {
                    let (limit, in_use) = *state.gate.lock().unwrap();
                    eprintln!("[worker] 取到任务 {id}（并发 {in_use}/{limit}）");
                }
                state.tasks_done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let permit = state.acquire_permit_guard();
                let app2 = app.clone();
                let state2 = Arc::clone(&state);
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    process_task(&app2, &state2, &id, &mut engine, &mut engine_gen);
                }));
                if std::env::var_os("CR_DEBUG").is_some() {
                    let (limit, in_use) = *state.gate.lock().unwrap();
                    crate::logln!("[worker] 任务结束 {id}（并发 {in_use}/{limit}）");
                }
                drop(permit);

                // GPU 会话定期重建，避免 DirectML 显存持续增长导致后期变慢甚至 887A0006
                let done = state.tasks_done.load(std::sync::atomic::Ordering::Relaxed);
                let gpu = state.gpu_in_use.load(std::sync::atomic::Ordering::Relaxed);
                if gpu && done % 5 == 0 && engine.is_some() {
                    crate::logln!("[gpu] 已连续识别 {done} 张，重建 GPU 会话以释放显存");
                    engine = None;
                    engine_gen = u64::MAX;
                }
            }
        });
    }
}

/// 取（必要时创建）本线程的引擎；设置变更后自动重建
fn ensure_engine<'a>(
    state: &AppState,
    settings: &Settings,
    slot: &'a mut Option<OcrEngine>,
    gen_slot: &mut u64,
    gen: u64,
) -> Result<&'a mut OcrEngine> {
    if slot.is_none() || *gen_slot != gen {
        *slot = None;
        let model_dir = crate::models::resolve_dir(
            &state.data_dir,
            &settings.model_profile,
            &settings.custom_model_dir,
        );
        let mut cfg = settings.ocr_config();
        cfg.directml_dir = Some(crate::paths::resources_dir());
        if state
            .gpu_disabled
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            cfg.use_gpu = false;
        }
        let engine = crate::ocr::create_engine(&model_dir, cfg)?;
        state
            .gpu_in_use
            .store(engine.gpu_active(), std::sync::atomic::Ordering::Relaxed);
        *slot = Some(engine);
        *gen_slot = gen;
    }
    Ok(slot.as_mut().unwrap())
}

fn process_task(
    app: &AppHandle,
    state: &Arc<AppState>,
    id: &str,
    engine_slot: &mut Option<OcrEngine>,
    engine_gen: &mut u64,
) {
    if let Ok(mut queued) = state.queued.lock() {
        queued.remove(id);
    }
    let (path, kind, name, status) = {
        let Ok(tasks) = state.tasks.lock() else { return };
        let Some(task) = tasks.iter().find(|t| t.id == id) else { return };
        (
            task.path.clone(),
            task.kind.clone(),
            task.name.clone(),
            task.status.clone(),
        )
    };
    // 排队期间被取消 / 已完成的，直接跳过，避免「取消无效」的错觉
    if status == TaskStatus::Canceled || status == TaskStatus::Done {
        return;
    }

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

    let gen = state
        .engine_gen
        .load(std::sync::atomic::Ordering::Relaxed);
    let result = (|| -> Result<TaskResult> {
        let engine = ensure_engine(state, &settings, engine_slot, engine_gen, gen)?;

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
        Ok(_result) if cancelled => {
            update_task(app, state, id, |t| {
                t.status = TaskStatus::Canceled;
                t.stage = "已取消".to_string();
                t.message = Some("已取消".to_string());
            });
        }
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
            // 只有「DirectML 自身」的错误才降级；取消/普通失败绝不降级
            let gpu_error = !cancelled
                && (msg.contains("DML") || msg.contains("887A") || msg.contains("DirectML"));
            if gpu_error && !state.gpu_disabled.swap(true, std::sync::atomic::Ordering::Relaxed) {
                crate::logln!("[gpu] DirectML 异常，切换 CPU 重试: {msg}");
                state
                    .gpu_in_use
                    .store(false, std::sync::atomic::Ordering::Relaxed);
                state
                    .engine_gen
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                *engine_slot = None;
                let _ = app.emit("gpu-fallback", msg.clone());
                // 同一任务用 CPU 再跑一次
                process_task(app, state, id, engine_slot, engine_gen);
                return;
            }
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
        if std::env::var_os("CR_DEBUG").is_some() {
            eprintln!("[queue] 入队 {id}");
        }
        let _ = state.sender.send(id);
    }
}

/// 批量取消：先复制 id 列表并释放 tasks 锁，再逐个取消。
/// 注意：不能持有 tasks 锁去调用 `cancel`（内部还会锁 tasks，std::sync::Mutex 不可重入）。
pub fn cancel_many(state: &AppState, ids: &[String]) {
    for id in ids {
        cancel(state, id);
    }
}

pub fn cancel(state: &AppState, id: &str) {
    if let Ok(flags) = state.cancel_flags.lock() {
        if let Some(flag) = flags.get(id) {
            flag.store(true, Ordering::Relaxed);
        }
    }
    // 允许之后重新「开始」该任务
    if let Ok(mut queued) = state.queued.lock() {
        queued.remove(id);
    }
    // 排队中/正在跑的任务立刻在界面上标记为已取消（后台会尽快停下）
    if let Ok(mut tasks) = state.tasks.lock() {
        if let Some(task) = tasks.iter_mut().find(|t| t.id == id) {
            if task.status == TaskStatus::Pending || task.status == TaskStatus::Running {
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
    let ext = normalize_format(format);

    // 目标目录：显式指定 > 设置里的导出目录 > 首个任务的所在目录 > 数据目录
    let settings = state.settings_snapshot();
    let dir: PathBuf = if let Some(t) = &target {
        PathBuf::from(t)
    } else if !settings.save_dir.trim().is_empty() {
        PathBuf::from(settings.save_dir.trim())
    } else {
        let first = state
            .tasks
            .lock()
            .ok()
            .and_then(|t| t.iter().find(|x| !x.path.is_empty()).map(|x| x.path.clone()));
        match first.and_then(|p| Path::new(&p).parent().map(|d| d.to_path_buf())) {
            Some(d) => d,
            None => PathBuf::from(&state.data_dir),
        }
    };
    std::fs::create_dir_all(&dir).ok();

    // 逐文件导出（每张图/每个文档一个文件），便于直接分发
    let tasks: Vec<TaskInfo> = state
        .tasks
        .lock()
        .map(|t| t.iter().filter(|x| x.result.is_some()).cloned().collect())
        .unwrap_or_default();
    if tasks.is_empty() {
        return Err(anyhow!("没有可导出的结果"));
    }

    let mut written = 0usize;
    for task in &tasks {
        let Some(result) = task.result.as_ref() else { continue };
        let content = render(&task.name, result, format, &[]);
        let stem = if task.path.is_empty() {
            format!("截图-{}", task.created_at)
        } else {
            Path::new(&task.path)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "ocr".to_string())
        };
        let mut out = dir.join(format!("{stem}.ocr.{ext}"));
        let mut n = 1;
        while out.exists() {
            out = dir.join(format!("{stem}.ocr-{n}.{ext}"));
            n += 1;
        }
        std::fs::write(&out, content)?;
        written += 1;
    }
    Ok(format!("{}\n共导出 {written} 个文件", dir.display()))
}

fn _merged_export_all(state: &AppState, format: &str, target: Option<String>) -> Result<String> {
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
#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str) -> TaskInfo {
        TaskInfo {
            id: id.to_string(),
            name: id.to_string(),
            path: String::new(),
            kind: TaskKind::Capture,
            size: 0,
            status: TaskStatus::Pending,
            progress: 0.0,
            stage: "排队中".to_string(),
            message: None,
            result: None,
            created_at: 0,
        }
    }

    #[test]
    fn cancel_many_does_not_deadlock() {
        let dir = std::env::temp_dir().join(format!("crocr-cancel-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new(dir.clone());
        {
            let mut tasks = state.tasks.lock().unwrap();
            tasks.push(task("a"));
            tasks.push(task("b"));
        }

        let st = Arc::clone(&state);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            cancel_many(&st, &["a".to_string(), "b".to_string()]);
            let _ = tx.send(());
        });
        assert!(
            rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "cancel_many 卡死（疑似重复加锁）"
        );

        let tasks = state.tasks.lock().unwrap();
        assert!(tasks.iter().all(|t| t.status == TaskStatus::Canceled));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub fn units_text(units: &[OcrUnit]) -> String {
    units
        .iter()
        .map(|u| u.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"))
        .collect::<Vec<_>>()
        .join("\n")
}

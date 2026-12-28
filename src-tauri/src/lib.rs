pub mod barcode;
pub mod components;
pub mod formats;
pub mod model;
pub mod models;
pub mod netutil;
pub mod ocr;
pub mod paths;
mod jobs;
pub mod logging;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::jobs::AppState;
use crate::model::{CaptureData, EnvInfo, Rect, Settings, TaskInfo, TaskKind, TaskStatus};

type SharedState = Arc<AppState>;

fn err_str(e: anyhow::Error) -> String {
    format!("{e:#}")
}

// ---------------- 基础环境 ----------------

/// 真正做探测（会 spawn 若干进程，放到后台线程里跑）
fn build_env(state: &AppState) -> EnvInfo {
    let settings = state.settings_snapshot();
    let active_model = models::resolve_dir(&state.data_dir, &settings.model_profile, &settings.custom_model_dir);
    let gs = formats::docs::find_ghostscript(&settings.ghostscript_path);
    let ff = formats::video::ffmpeg_available(&settings.ffmpeg_path);
    crate::logln!(
        "[env] models={} ffmpeg={:?} ghostscript={:?}（配置值 ffmpeg={:?} gs={:?}）",
        active_model.join("det.onnx").is_file() && active_model.join("rec.onnx").is_file(),
        ff,
        gs,
        settings.ffmpeg_path,
        settings.ghostscript_path
    );
    EnvInfo {
        probed: true,
        models: active_model.join("det.onnx").is_file() && active_model.join("rec.onnx").is_file(),
        onnx: paths::resources_dir().join("onnxruntime.dll").is_file()
            || std::env::var_os("ORT_DYLIB_PATH").is_some(),
        pdfium: paths::resources_dir().join("pdfium.dll").is_file(),
        ghostscript: gs.map(|p| p.to_string_lossy().to_string()),
        ffmpeg: ff,
        download_backend: netutil::backend().to_string(),
        hotkey_warnings: state
            .hotkey_warnings
            .lock()
            .map(|w| w.clone())
            .unwrap_or_default(),
        gpu_available: paths::resources_dir().join("DirectML.dll").is_file(),
        gpu_active: settings.gpu_enabled()
            && paths::resources_dir().join("DirectML.dll").is_file()
            && !state
                .gpu_disabled
                .load(std::sync::atomic::Ordering::Relaxed),
        cpu_cores: model::cpu_cores() as u32,
        concurrency: settings.resolved_concurrency() as u32,
        gpu_devices: list_gpu_adapters(),
        gpu_disabled: state
            .gpu_disabled
            .load(std::sync::atomic::Ordering::Relaxed),
        version: env!("CARGO_PKG_VERSION").to_string(),
        data_dir: state.data_dir.to_string_lossy().to_string(),
    }
}

/// 后台刷新环境信息，完成后通过 `env-ready` 事件推给界面
pub(crate) fn refresh_env_async(app: &AppHandle) {
    let state = app.state::<SharedState>();
    {
        let mut probing = state.env_probing.lock().unwrap_or_else(|e| e.into_inner());
        if *probing {
            return;
        }
        *probing = true;
    }

    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<SharedState>();
        let started = std::time::Instant::now();
        // 每次刷新都重新探测（用户可能刚装好 ffmpeg / Ghostscript）
        formats::docs::invalidate_ghostscript_cache();
        formats::video::invalidate_ffmpeg_cache();
        let info = build_env(&state);
        crate::logln!("[env] 环境检测耗时 {:?}", started.elapsed());
        if let Ok(mut slot) = state.env_cache.lock() {
            *slot = Some(info.clone());
        }
        if let Ok(mut probing) = state.env_probing.lock() {
            *probing = false;
        }
        let _ = app.emit("env-ready", info);
    });
}

/// 强制重新探测环境（界面「重新检测环境」/ 组件安装完成后使用），返回最新结果
#[tauri::command]
fn env_refresh(state: State<'_, SharedState>) -> EnvInfo {
    formats::docs::invalidate_ghostscript_cache();
    formats::video::invalidate_ffmpeg_cache();
    let info = build_env(&state);
    if let Ok(mut slot) = state.env_cache.lock() {
        *slot = Some(info.clone());
    }
    info
}

/// 立即返回：已探测过就给缓存，否则返回「检测中」占位并触发后台探测
#[tauri::command]
fn app_env(app: AppHandle, state: State<'_, SharedState>) -> EnvInfo {
    if let Ok(slot) = state.env_cache.lock() {
        if let Some(cached) = slot.as_ref() {
            return cached.clone();
        }
    }
    refresh_env_async(&app);
    let settings = state.settings_snapshot();
    let active_model = models::resolve_dir(&state.data_dir, &settings.model_profile, &settings.custom_model_dir);
    let _ = active_model;
    EnvInfo {
        probed: false,
        models: false,
        onnx: paths::resources_dir().join("onnxruntime.dll").is_file(),
        pdfium: paths::resources_dir().join("pdfium.dll").is_file(),
        ghostscript: None,
        ffmpeg: None,
        download_backend: String::new(),
        hotkey_warnings: Vec::new(),
        gpu_available: paths::resources_dir().join("DirectML.dll").is_file(),
        gpu_active: false,
        cpu_cores: model::cpu_cores() as u32,
        concurrency: 1,
        gpu_devices: list_gpu_adapters(),
        gpu_disabled: state
            .gpu_disabled
            .load(std::sync::atomic::Ordering::Relaxed),
        version: env!("CARGO_PKG_VERSION").to_string(),
        data_dir: state.data_dir.to_string_lossy().to_string(),
    }
}

// ---------------- 模型档案 ----------------

#[tauri::command]
fn log_tail(lines: Option<usize>) -> Vec<String> {
    logging::tail(lines.unwrap_or(200))
}

/// 最近一次识别的检测统计（检出框数、被阈值丢弃的行），供「诊断」按钮使用
#[tauri::command]
fn ocr_stats() -> serde_json::Value {
    match ocr::engine::last_stats() {
        Some((boxes, dropped)) => serde_json::json!({
            "detBoxes": boxes,
            "dropped": dropped
                .into_iter()
                .map(|(t, s)| serde_json::json!({ "text": t, "score": s }))
                .collect::<Vec<_>>(),
        }),
        None => serde_json::json!(null),
    }
}

#[tauri::command]
fn list_models(state: State<'_, SharedState>) -> Vec<models::ModelProfile> {
    let settings = state.settings_snapshot();
    models::list(&state.data_dir, &settings.custom_model_dir)
}

#[tauri::command]
fn download_models(app: AppHandle, state: State<'_, SharedState>, profile: String) {
    models::start_download(app, state.data_dir.clone(), profile);
}

/// 一键下载外挂组件（ffmpeg / ghostscript），成功后自动写回设置路径
#[tauri::command]
fn download_component(app: AppHandle, state: State<'_, SharedState>, id: String) {
    components::start(app, state.data_dir.clone(), id);
}

// ---------------- 任务管理 ----------------

#[tauri::command]
fn get_tasks(state: State<'_, SharedState>) -> Vec<TaskInfo> {
    state.tasks.lock().map(|t| t.clone()).unwrap_or_default()
}

/// 把路径（文件或文件夹）展开成任务，供命令与命令行启动共用
fn collect_tasks(state: &AppState, paths: &[String]) -> Vec<TaskInfo> {
    let mut added = Vec::new();
    let mut seen: Vec<String> = state
        .tasks
        .lock()
        .map(|t| t.iter().map(|x| x.path.clone()).collect())
        .unwrap_or_default();

    for file in expand_inputs(paths) {
        let path_str = file.to_string_lossy().to_string();
        if seen.iter().any(|p| p == &path_str) {
            continue;
        }
        let Some(kind) = TaskKind::from_path(&file) else { continue };
        let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path_str.clone());
        let task = TaskInfo {
            id: jobs::new_id(),
            name,
            path: path_str.clone(),
            kind,
            size,
            status: TaskStatus::Pending,
            progress: 0.0,
            stage: "排队中".to_string(),
            message: None,
            result: None,
            created_at: jobs::now_ms(),
        };
        seen.push(path_str);
        added.push(task);
    }

    if !added.is_empty() {
        if let Ok(mut tasks) = state.tasks.lock() {
            tasks.extend(added.iter().cloned());
        }
    }
    added
}

#[tauri::command]
fn add_paths(app: AppHandle, state: State<'_, SharedState>, paths: Vec<String>) -> Result<Vec<TaskInfo>, String> {
    let added = collect_tasks(&state, &paths);
    if !added.is_empty() {
        let _ = app.emit("task-list", added.clone());
    }
    Ok(added)
}

fn expand_inputs(paths: &[String]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = paths.iter().map(|p| (PathBuf::from(p), 0usize)).collect();

    while let Some((path, depth)) = stack.pop() {
        if out.len() > 5000 {
            break;
        }
        if path.is_file() {
            out.push(path);
            continue;
        }
        if !path.is_dir() || depth > 6 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&path) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            if p.is_dir() {
                stack.push((p, depth + 1));
            } else {
                out.push(p);
            }
        }
    }
    out.retain(|p| TaskKind::from_path(p).is_some());
    out.sort();
    out
}

#[tauri::command]
fn remove_task(app: AppHandle, state: State<'_, SharedState>, id: String) {
    jobs::cancel(&state, &id);
    if let Ok(mut tasks) = state.tasks.lock() {
        tasks.retain(|t| t.id != id);
    }
    if let Ok(mut imgs) = state.pending_images.lock() {
        imgs.remove(&id);
    }
    let tasks = state.tasks.lock().map(|t| t.clone()).unwrap_or_default();
    let _ = app.emit("task-list", tasks);
}

#[tauri::command]
fn clear_tasks(app: AppHandle, state: State<'_, SharedState>) {
    let ids: Vec<String> = state
        .tasks
        .lock()
        .map(|tasks| tasks.iter().map(|t| t.id.clone()).collect())
        .unwrap_or_default();
    jobs::cancel_many(&state, &ids);
    if let Ok(mut tasks) = state.tasks.lock() {
        tasks.clear();
    }
    if let Ok(mut queued) = state.queued.lock() {
        queued.clear();
    }
    let _ = app.emit("task-list", Vec::<TaskInfo>::new());
}

#[tauri::command]
fn remove_finished(app: AppHandle, state: State<'_, SharedState>) {
    if let Ok(mut tasks) = state.tasks.lock() {
        tasks.retain(|t| t.status == TaskStatus::Pending || t.status == TaskStatus::Running);
    }
    let tasks = state.tasks.lock().map(|t| t.clone()).unwrap_or_default();
    let _ = app.emit("task-list", tasks);
}

#[tauri::command]
fn start_tasks(app: AppHandle, state: State<'_, SharedState>, ids: Option<Vec<String>>) {
    let target: Vec<String> = match ids {
        Some(ids) => ids,
        None => state
            .tasks
            .lock()
            .map(|tasks| {
                tasks
                    .iter()
                    .filter(|t| t.status == TaskStatus::Pending || t.status == TaskStatus::Failed)
                    .map(|t| t.id.clone())
                    .collect()
            })
            .unwrap_or_default(),
    };
    if let Ok(mut queued) = state.queued.lock() {
        for id in &target {
            queued.remove(id);
        }
    }
    if let Ok(mut tasks) = state.tasks.lock() {
        for task in tasks.iter_mut() {
            if target.contains(&task.id) {
                task.status = TaskStatus::Pending;
                task.progress = 0.0;
                task.stage = "排队中".to_string();
                task.message = None;
                task.result = None;
            }
        }
    }
    let ids_for_emit = target.clone();
    jobs::enqueue(&state, target);
    // 让界面立即看到「排队中」
    let snapshot: Vec<TaskInfo> = state.tasks.lock().map(|t| t.clone()).unwrap_or_default();
    for task in snapshot.iter().filter(|t| ids_for_emit.contains(&t.id)) {
        let _ = app.emit("task-update", task.clone());
    }
}

#[tauri::command]
fn cancel_task(app: AppHandle, state: State<'_, SharedState>, id: String) {
    jobs::cancel(&state, &id);
    if let Ok(tasks) = state.tasks.lock() {
        if let Some(task) = tasks.iter().find(|t| t.id == id) {
            let _ = app.emit("task-update", task.clone());
        }
    }
}

#[tauri::command]
fn cancel_all(app: AppHandle, state: State<'_, SharedState>) {
    let targets: Vec<(String, bool)> = state
        .tasks
        .lock()
        .map(|tasks| {
            tasks
                .iter()
                .map(|t| (t.id.clone(), t.status == TaskStatus::Running))
                .collect()
        })
        .unwrap_or_default();

    jobs::cancel_many(&state, &targets.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>());

    let snapshot: Vec<TaskInfo> = state.tasks.lock().map(|t| t.clone()).unwrap_or_default();
    for (id, was_running) in targets {
        if !was_running {
            continue;
        }
        if let Some(task) = snapshot.iter().find(|t| t.id == id) {
            let _ = app.emit("task-update", task.clone());
        }
    }
    // 一并推送完整列表，确保「已取消」状态在界面上即时生效
    let _ = app.emit("task-list", snapshot);
}

// ---------------- 设置 ----------------

#[tauri::command]
fn get_settings(state: State<'_, SharedState>) -> Settings {
    state.settings_snapshot()
}

#[tauri::command]
async fn save_settings(app: AppHandle, state: State<'_, SharedState>, settings: Settings) -> Result<Settings, String> {
    jobs::save_settings(&state.config_path, &settings).map_err(err_str)?;
    if let Ok(mut guard) = state.settings.lock() {
        *guard = settings.clone();
    }
    formats::clear_ocr_cache();
    state.reset_engine();
    // 用户主动改设置时，重新给 GPU 一次机会
    state
        .gpu_disabled
        .store(false, std::sync::atomic::Ordering::Relaxed);
    state.set_concurrency(settings.resolved_concurrency());
    if let Ok(mut slot) = state.env_cache.lock() {
        *slot = None;
    }
    refresh_env_async(&app);
    let _ = app.emit("settings-changed", settings.clone());
    Ok(settings)
}

// ---------------- 导出 ----------------

#[tauri::command]
async fn export_task(
    state: State<'_, SharedState>,
    id: String,
    format: String,
    target: Option<String>,
    layout_units: Option<Vec<u32>>,
) -> Result<String, String> {
    jobs::export_task(&state, &id, &format, target, &layout_units.unwrap_or_default()).map_err(err_str)
}

#[tauri::command]
async fn export_all(state: State<'_, SharedState>, format: String, target: Option<String>) -> Result<String, String> {
    jobs::export_all(&state, &format, target).map_err(err_str)
}

// ---------------- 截屏 ----------------

/// 枚举系统显示适配器名称（用于让用户选择核显 / 独显）
fn list_gpu_adapters() -> Vec<String> {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[allow(non_snake_case)]
        struct DisplayDeviceW {
            cb: u32,
            device_name: [u16; 32],
            device_string: [u16; 128],
            state_flags: u32,
            device_id: [u16; 128],
            device_key: [u16; 128],
        }
        #[link(name = "user32")]
        extern "system" {
            fn EnumDisplayDevicesW(
                device: *const u16,
                dev_num: u32,
                display_device: *mut DisplayDeviceW,
                flags: u32,
            ) -> i32;
        }

        let mut out: Vec<String> = Vec::new();
        for i in 0..8u32 {
            let mut dev = DisplayDeviceW {
                cb: std::mem::size_of::<DisplayDeviceW>() as u32,
                device_name: [0; 32],
                device_string: [0; 128],
                state_flags: 0,
                device_id: [0; 128],
                device_key: [0; 128],
            };
            let ok = unsafe { EnumDisplayDevicesW(std::ptr::null(), i, &mut dev, 0) };
            if ok == 0 {
                break;
            }
            let end = dev.device_string.iter().position(|&c| c == 0).unwrap_or(128);
            let name = String::from_utf16_lossy(&dev.device_string[..end]);
            if !name.is_empty() && !out.contains(&name) {
                out.push(name);
            }
        }
        return out;
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// 截屏前隐藏主窗口（避免把自己的界面拍进去）
fn hide_main_window(app: &AppHandle) -> bool {
    if let Some(win) = app.get_webview_window("main") {
        let visible = win.is_visible().unwrap_or(true);
        if visible {
            let _ = win.hide();
            // 等合成器刷新一帧，确保截到的是「没有本程序」的画面
            std::thread::sleep(std::time::Duration::from_millis(160));
        }
        return visible;
    }
    false
}

fn restore_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.set_focus();
    }
}

/// 截屏在后台线程完成，避免阻塞界面；完成后在主线程创建遮罩窗口
fn start_region_capture(app: &AppHandle) -> anyhow::Result<()> {
    if app.get_webview_window("capture").is_some() {
        return Ok(());
    }
    {
        // 已有待用的截屏数据说明上一轮还没结束，直接忽略
        let state = app.state::<SharedState>();
        if let Ok(slot) = state.capture.lock() {
            if slot.is_some() {
                return Ok(());
            }
        }
        // 清空上一次的预览，避免闪回旧画面
        {
            let mut slot = state.capture_preview.lock().unwrap_or_else(|e| e.into_inner());
            *slot = None;
        }
    }


    let hide_first = app.state::<SharedState>().settings_snapshot().hide_on_region_capture;
    let app = app.clone();
    std::thread::spawn(move || {
        if hide_first {
            let _ = app.run_on_main_thread({
                let app = app.clone();
                move || {
                    hide_main_window(&app);
                }
            });
            std::thread::sleep(std::time::Duration::from_millis(180));
        }
        let cursor = app.cursor_position().ok().map(|p| (p.x as i32, p.y as i32));
        let capture = formats::screen::capture_monitor_at(cursor).and_then(|shot| {
            let preview = formats::rgba_preview_data_url(&shot.image, 88)
                .ok_or_else(|| anyhow::anyhow!("截屏编码失败"))?;
            Ok((shot, preview))
        });

        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || match capture {
            Ok((shot, preview)) => {
                if let Err(e) = show_capture_window(&app2, shot, preview) {
                    let _ = app2.emit("capture-error", format!("打开截屏窗口失败: {e:#}"));
                }
            }
            Err(e) => {
                let state = app2.state::<SharedState>();
                if let Ok(mut slot) = state.capture.lock() {
                    *slot = None;
                }
                let _ = app2.emit("capture-error", format!("{e:#}"));
            }
        });
    });
    Ok(())
}

fn show_capture_window(
    app: &AppHandle,
    shot: formats::screen::MonitorShot,
    preview: String,
) -> anyhow::Result<()> {
    if let Some(existing) = app.get_webview_window("capture") {
        let _ = existing.close();
    }

    let scale = if shot.scale > 0.1 { shot.scale } else { 1.0 };
    let logical_w = (shot.width as f32 / scale).round().max(1.0);
    let logical_h = (shot.height as f32 / scale).round().max(1.0);
    let logical_x = shot.x as f64 / scale as f64;
    let logical_y = shot.y as f64 / scale as f64;

    let window = WebviewWindowBuilder::new(app, "capture", WebviewUrl::App("index.html#/capture".into()))
        .title("选择识别区域")
        .decorations(false)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(true)
        .position(logical_x, logical_y)
        .inner_size(logical_w as f64, logical_h as f64)
        .build()?;

    // 物理像素再校正一次，保证高 DPI 下正好覆盖整块屏幕
    let _ = window.set_position(tauri::PhysicalPosition::new(shot.x, shot.y));
    let _ = window.set_size(tauri::PhysicalSize::new(shot.width, shot.height));
    let _ = window.set_focus();

    let state = app.state::<SharedState>();
    if let Ok(mut slot) = state.capture.lock() {
        *slot = Some(shot);
    }
    if let Ok(mut slot) = state.capture_preview.lock() {
        *slot = Some(preview);
    }
    Ok(())
}

#[tauri::command]
fn capture_region(app: AppHandle) -> Result<(), String> {
    start_region_capture(&app).map_err(err_str)
}

#[tauri::command]
async fn capture_data(state: State<'_, SharedState>) -> Result<CaptureData, String> {
    let preview = state
        .capture_preview
        .lock()
        .map_err(|_| "截屏数据锁定失败".to_string())?
        .clone()
        .ok_or("没有可用的截屏数据")?;
    let guard = state.capture.lock().map_err(|_| "截屏数据锁定失败".to_string())?;
    let shot = guard.as_ref().ok_or("没有可用的截屏数据")?;

    let logical_w = (shot.width as f32 / shot.scale).round() as u32;
    let logical_h = (shot.height as f32 / shot.scale).round() as u32;

    Ok(CaptureData {
        image: preview,
        width: shot.image.width(),
        height: shot.image.height(),
        logical_width: logical_w.max(1),
        logical_height: logical_h.max(1),
        monitor_x: shot.x,
        monitor_y: shot.y,
    })
}

#[tauri::command]
fn cancel_capture(app: AppHandle, state: State<'_, SharedState>) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("capture") {
        let _ = window.close();
    }
    if state.settings_snapshot().hide_on_region_capture {
        restore_main_window(&app);
    }
    if let Ok(mut slot) = state.capture.lock() {
        *slot = None;
    }
    if let Ok(mut slot) = state.capture_preview.lock() {
        *slot = None;
    }
    Ok(())
}

fn create_capture_task(app: &AppHandle, image: image::RgbImage, name: String) -> anyhow::Result<TaskInfo> {
    let state = app.state::<SharedState>();
    let id = jobs::new_id();
    let task = TaskInfo {
        id: id.clone(),
        name,
        path: String::new(),
        kind: TaskKind::Capture,
        size: 0,
        status: TaskStatus::Pending,
        progress: 0.0,
        stage: "排队中".to_string(),
        message: None,
        result: None,
        created_at: jobs::now_ms(),
    };
    if let Ok(mut imgs) = state.pending_images.lock() {
        imgs.insert(id.clone(), image);
    }
    let snapshot = {
        let mut tasks = state.tasks.lock().map_err(|_| anyhow::anyhow!("任务状态锁定失败"))?;
        tasks.push(task.clone());
        tasks.clone()
    };
    let _ = app.emit("task-list", snapshot);
    jobs::enqueue(&state, vec![id]);
    Ok(task)
}

#[tauri::command]
fn finish_capture(app: AppHandle, state: State<'_, SharedState>, rect: Option<Rect>) -> Result<TaskInfo, String> {
    let shot = {
        let mut guard = state.capture.lock().map_err(|_| "截屏数据锁定失败".to_string())?;
        guard.take().ok_or("没有可用的截屏数据")?
    };
    let cropped = match rect {
        Some(r) => formats::screen::crop(&shot.image, r.x, r.y, r.width, r.height).map_err(err_str)?,
        None => shot.image.clone(),
    };
    let rgb = formats::rgba_to_rgb(&cropped);
    let name = format!("截屏 {}", clock_now());
    // 先建任务再关窗口，避免前端 invoke 因窗口销毁被中断
    let task = create_capture_task(&app, rgb, name).map_err(err_str)?;
    if let Ok(mut slot) = state.capture_preview.lock() {
        *slot = None;
    }
    if let Some(window) = app.get_webview_window("capture") {
        let _ = window.close();
    }
    Ok(task)
}

#[tauri::command]
async fn capture_fullscreen(app: AppHandle) -> Result<TaskInfo, String> {
    let state = app.state::<SharedState>();
    let hide = state.settings_snapshot().hide_on_fullscreen_capture;
    let hidden = if hide {
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || {
            hide_main_window(&app2);
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        true
    } else {
        false
    };

    let cursor = app.cursor_position().ok().map(|p| (p.x as i32, p.y as i32));
    let shot = match formats::screen::capture_monitor_at(cursor) {
        Ok(shot) => shot,
        Err(e) => {
            if hidden {
                let app2 = app.clone();
                let _ = app.run_on_main_thread(move || restore_main_window(&app2));
            }
            return Err(err_str(e));
        }
    };
    if hidden {
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || restore_main_window(&app2));
    }

    let rgb = formats::rgba_to_rgb(&shot.image);
    let name = format!("全屏 {}", clock_now());
    create_capture_task(&app, rgb, name).map_err(err_str)
}

fn clock_now() -> String {
    let secs = jobs::now_ms() / 1000;
    let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    format!("{:02}:{:02}:{:02}", (h + 8) % 24, m, s)
}

// ---------------- 全局快捷键 ----------------

#[tauri::command]
fn apply_hotkeys(app: AppHandle, state: State<'_, SharedState>) -> Vec<String> {
    let settings = state.settings_snapshot();
    register_hotkeys(&app, &settings)
}

fn register_hotkeys(app: &AppHandle, settings: &Settings) -> Vec<String> {
    let sig = format!(
        "{}|{}",
        settings.hotkey_capture.trim(),
        settings.hotkey_fullscreen.trim()
    );
    {
        let state = app.state::<SharedState>();
        if let Ok(existing) = state.hotkey_sig.lock() {
            if existing.as_str() == sig {
                return Vec::new();
            }
        }
        {
            let mut guard = state.hotkey_sig.lock().unwrap_or_else(|e| e.into_inner());
            *guard = sig.clone();
        }
    }


    let manager = app.global_shortcut();
    let _ = manager.unregister_all();
    let mut warnings = Vec::new();
    let shortcuts = [
        ("框选截屏", settings.hotkey_capture.trim().to_string()),
        ("全屏识别", settings.hotkey_fullscreen.trim().to_string()),
    ];
    for (label, shortcut) in shortcuts {
        if shortcut.is_empty() {
            continue;
        }
        if let Err(e) = manager.register(shortcut.as_str()) {
            warnings.push(format!("{label} 快捷键 {shortcut} 注册失败: {e}"));
        }
    }
    warnings
}

fn handle_hotkey(app: &AppHandle, shortcut: &str) {
    let state = app.state::<SharedState>();
    let settings = state.settings_snapshot();
    let pressed = shortcut.to_ascii_lowercase();
    if pressed == settings.hotkey_capture.trim().to_ascii_lowercase() {
        if let Err(e) = start_region_capture(app) {
            eprintln!("截图失败: {e:#}");
        }
    } else if pressed == settings.hotkey_fullscreen.trim().to_ascii_lowercase() {
        let hidden = if settings.hide_on_fullscreen_capture {
            hide_main_window(app)
        } else {
            false
        };
        let cursor = app.cursor_position().ok().map(|p| (p.x as i32, p.y as i32));
        let result = formats::screen::capture_monitor_at(cursor);
        if hidden {
            restore_main_window(app);
        }
        match result {
            Ok(shot) => {
                let rgb = formats::rgba_to_rgb(&shot.image);
                let name = format!("全屏 {}", clock_now());
                if let Err(e) = create_capture_task(app, rgb, name) {
                    eprintln!("全屏识别失败: {e:#}");
                }
            }
            Err(e) => eprintln!("截屏失败: {e:#}"),
        }
    }
}

// ---------------- 入口 ----------------

fn resolve_resources(app: &AppHandle) -> PathBuf {
    if let Ok(dir) = app.path().resource_dir() {
        if dir.join("models").join("mobile").join("rec.onnx").is_file() {
            return dir;
        }
        if dir.join("resources").join("models").is_dir() {
            return dir.join("resources");
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources")
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        handle_hotkey(app, &shortcut.to_string());
                    }
                })
                .build(),
        )
        .setup(|app| {
            let handle = app.handle().clone();
            let resources = resolve_resources(&handle);
            paths::init(resources);

            let data_dir = handle
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| Path::new(".").to_path_buf());
            std::fs::create_dir_all(&data_dir).ok();

            // 显式设置窗口/任务栏图标，避免偶发退回系统默认白方块
            if let Some(win) = app.get_webview_window("main") {
                let png: &[u8] = include_bytes!("../icons/128x128@2x.png");
                if let Ok(icon) = tauri::image::Image::from_bytes(png) {
                    let _ = win.set_icon(icon);
                }
            }

            logging::init(&data_dir);
            let state = AppState::new(data_dir);
            state.set_concurrency(state.settings_snapshot().resolved_concurrency());
            app.manage(Arc::clone(&state));
            jobs::spawn_worker(handle.clone(), Arc::clone(&state));

            let settings = state.settings_snapshot();
            for warning in register_hotkeys(&handle, &settings) {
                crate::logln!("{warning}");
            }

            // 命令行 / 文件关联启动：直接加入队列并开始识别
            let args: Vec<String> = std::env::args()
                .skip(1)
                .filter(|a| !a.starts_with('-'))
                .collect();
            if !args.is_empty() {
                let added = collect_tasks(&state, &args);
                if !added.is_empty() {
                    let ids: Vec<String> = added.iter().map(|t| t.id.clone()).collect();
                    let _ = handle.emit("task-list", state.tasks.lock().map(|t| t.clone()).unwrap_or_default());
                    jobs::enqueue(&state, ids);
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_env,
            env_refresh,
            log_tail,
            ocr_stats,
            list_models,
            download_models,
            download_component,
            get_tasks,
            add_paths,
            remove_task,
            clear_tasks,
            remove_finished,
            start_tasks,
            cancel_task,
            cancel_all,
            get_settings,
            save_settings,
            export_task,
            export_all,
            capture_region,
            capture_data,
            finish_capture,
            cancel_capture,
            capture_fullscreen,
            apply_hotkeys,
        ])
        .run(tauri::generate_context!())
        .expect("error while running CrOCR");
}

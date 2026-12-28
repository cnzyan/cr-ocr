//! 前后端共享的数据结构。

use serde::{Deserialize, Serialize};

use crate::ocr::TextLine;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TaskKind {
    Image,
    Pdf,
    Ofd,
    Doc,
    Video,
    Capture,
}

impl TaskKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskKind::Image => "image",
            TaskKind::Pdf => "pdf",
            TaskKind::Ofd => "ofd",
            TaskKind::Doc => "doc",
            TaskKind::Video => "video",
            TaskKind::Capture => "capture",
        }
    }

    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "bmp" | "webp" | "tif" | "tiff" | "gif" | "jfif" | "avif" => {
                Some(TaskKind::Image)
            }
            "pdf" => Some(TaskKind::Pdf),
            "ofd" => Some(TaskKind::Ofd),
            "cbz" | "epub" | "fb2" | "xps" | "oxps" | "mobi" | "azw" | "azw3" | "ps" | "eps" => {
                Some(TaskKind::Doc)
            }
            "mp4" | "mov" | "mkv" | "avi" | "webm" | "flv" | "wmv" | "m4v" | "ts" | "mpg"
            | "mpeg" => Some(TaskKind::Video),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Pending,
    Running,
    Done,
    Failed,
    Canceled,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrUnit {
    pub index: u32,
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub elapsed_ms: u64,
    pub lines: Vec<TextLine>,
    pub preview: Option<String>,
    /// 按原图版式还原的文本（缩进/多列/段落）
    pub layout_text: String,
    /// 该图/页/帧中的条码结果
    pub barcodes: Vec<crate::barcode::BarcodeHit>,
}

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TaskResult {
    pub units: Vec<OcrUnit>,
    pub text: String,
    pub elapsed_ms: u64,
    pub total_units: u32,
    pub skipped_units: u32,
}

impl TaskResult {
    pub fn build(mut units: Vec<OcrUnit>, elapsed_ms: u64, total_units: u32, skipped: u32) -> Self {
        units.sort_by_key(|u| u.index);
        let text = if units.len() <= 1 {
            units
                .first()
                .map(|u| u.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"))
                .unwrap_or_default()
        } else {
            units
                .iter()
                .map(|u| {
                    format!(
                        "【{}】\n{}",
                        u.label,
                        u.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        Self { units, text, elapsed_ms, total_units, skipped_units: skipped }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInfo {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: TaskKind,
    pub size: u64,
    pub status: TaskStatus,
    pub progress: f32,
    pub stage: String,
    pub message: Option<String>,
    pub result: Option<TaskResult>,
    pub created_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub text_score: f32,
    pub use_cls: bool,
    pub det_limit_side_len: u32,
    /// 检测缩放策略: max（大图缩到该边长，PaddleOCR 默认）| min（短边放大，RapidOCR 默认）
    pub det_limit_type: String,
    pub det_box_thresh: f32,
    pub det_unclip_ratio: f32,
    pub max_side_len: u32,
    pub pdf_dpi: u32,
    pub pdf_use_text_layer: bool,
    pub pdf_pages: String,
    pub video_fps: f32,
    pub video_dedupe: bool,
    pub video_dedupe_threshold: u32,
    pub video_max_frames: u32,
    pub ffmpeg_path: String,
    /// Ghostscript 路径（PS/EPS 渲染用，留空自动探测）
    pub ghostscript_path: String,
    pub hotkey_capture: String,
    pub hotkey_fullscreen: String,
    pub output_format: String,
    pub save_dir: String,
    /// 模型档案: mobile | server | custom
    pub model_profile: String,
    /// 自定义模型目录（profile = custom 时生效）
    pub custom_model_dir: String,
    /// 界面主题: dark | light | system
    pub theme: String,
    /// 是否同时识别条码/二维码
    pub enable_barcodes: bool,
    /// GPU 策略: auto（高精度模型时自动开）| on | off
    pub gpu_mode: String,
    /// GPU 适配器序号：-1 自动（DirectX 默认适配器），0/1/2 指定
    pub gpu_device: i32,
    /// 并发识别任务数：0 = 自动（按 CPU 核心数），1-4 = 手动
    pub concurrency: u32,
    /// 框选截屏前隐藏本程序窗口
    pub hide_on_region_capture: bool,
    /// 全屏识别前隐藏本程序窗口
    pub hide_on_fullscreen_capture: bool,
    /// 结果面板是否显示「诊断」「日志」等排障按钮
    pub show_debug_tools: bool,
}

/// 逻辑核心数（上限按 32 处理，避免超大机器开太多会话）
pub fn cpu_cores() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 32))
        .unwrap_or(4)
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            text_score: 0.5,
            use_cls: true,
            det_limit_side_len: 1280,
            det_limit_type: "max".to_string(),
            det_box_thresh: 0.5,
            det_unclip_ratio: 1.6,
            max_side_len: 2000,
            pdf_dpi: 200,
            pdf_use_text_layer: false,
            pdf_pages: String::new(),
            video_fps: 1.0,
            video_dedupe: true,
            video_dedupe_threshold: 6,
            video_max_frames: 900,
            ffmpeg_path: String::new(),
            ghostscript_path: String::new(),
            hotkey_capture: "Alt+Shift+A".to_string(),
            hotkey_fullscreen: "Alt+Shift+Q".to_string(),
            output_format: "txt".to_string(),
            save_dir: String::new(),
            model_profile: "mobile".to_string(),
            custom_model_dir: String::new(),
            theme: "dark".to_string(),
            enable_barcodes: true,
            gpu_mode: "auto".to_string(),
            gpu_device: -1,
            concurrency: 0,
            hide_on_region_capture: true,
            hide_on_fullscreen_capture: true,
            show_debug_tools: false,
        }
    }
}

impl Settings {
    /// GPU 是否启用：auto 时高精度（server）模型自动开启
    pub fn gpu_enabled(&self) -> bool {
        match self.gpu_mode.as_str() {
            "on" => true,
            "off" => false,
            "auto" => true,
            _ => false,
        }
    }

    /// 实际并发数：0 表示自动——每 4 个逻辑核心上一个队列，最多 4 个
    pub fn resolved_concurrency(&self) -> usize {
        // GPU 模式固定 2 路：每路会话各自加载一份权重并占显存，
        // 再多只会互相拖慢甚至触发 887A0006（设备挂起）。
        if self.gpu_enabled() {
            // GPU 单线程：一个会话就能吃满显卡，多会话只会互相抢显存/队列
            return 1;
        }
        if self.concurrency == 0 {
            // CPU 下单个会话已经把核心用满了，再叠并发只会互相抢核；
            // 想强制并行可以手动设 2-4（适合图片很小、单张用不满 CPU 的情况）。
            1
        } else {
            (self.concurrency as usize).clamp(1, 4)
        }
    }

    /// 单个会话可用的线程数：总线程控制在核心数附近
    pub fn session_threads(&self) -> usize {
        let cores = cpu_cores();
        (cores / self.resolved_concurrency()).clamp(1, 8)
    }

    pub fn ocr_config(&self) -> crate::ocr::OcrConfig {
        crate::ocr::OcrConfig {
            use_gpu: self.gpu_enabled(),
            gpu_device: self.gpu_device,
            threads: self.session_threads(),
            text_score: self.text_score,
            use_cls: self.use_cls,
            det_limit_side_len: self.det_limit_side_len.clamp(320, 1600),
            det_limit_type: self.det_limit_type.clone(),
            det_box_thresh: self.det_box_thresh.clamp(0.1, 0.95),
            det_unclip_ratio: self.det_unclip_ratio.clamp(1.0, 3.0),
            // GPU（DirectML）下把输入边长压到 1280，避免单次内核过久触发 TDR(887A0006)
            max_side_len: if self.gpu_enabled() {
                // 核显/独显都可能因单次内核过久触发 TDR(887A0006)，GPU 下压到 960
                self.max_side_len.clamp(720, 960)
            } else {
                self.max_side_len.clamp(720, 4000)
            },
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvInfo {
    pub models: bool,
    pub onnx: bool,
    pub pdfium: bool,
    pub ghostscript: Option<String>,
    /// 下载后端: curl | powershell | none
    pub download_backend: String,
    /// 启动时快捷键注册失败的原因
    pub hotkey_warnings: Vec<String>,
    /// DirectML.dll 是否就绪（GPU 可用的前提）
    pub gpu_available: bool,
    /// 当前设置下是否会走 GPU
    pub gpu_active: bool,
    /// GPU 是否因 DirectML 异常被本次会话禁用
    pub gpu_disabled: bool,
    /// 逻辑核心数
    pub cpu_cores: u32,
    /// 当前生效的并发任务数
    pub concurrency: u32,
    /// 系统里的显示适配器名称（用于让用户选择 GPU）
    pub gpu_devices: Vec<String>,
    /// 是否已完成探测（false 表示仍在后台检测，界面显示「检测中」）
    pub probed: bool,
    pub ffmpeg: Option<String>,
    pub version: String,
    pub data_dir: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureData {
    pub image: String,
    pub width: u32,
    pub height: u32,
    pub logical_width: u32,
    pub logical_height: u32,
    pub monitor_x: i32,
    pub monitor_y: i32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

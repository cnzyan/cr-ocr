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
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            text_score: 0.5,
            use_cls: true,
            det_limit_side_len: 736,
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
        }
    }
}

impl Settings {
    pub fn ocr_config(&self) -> crate::ocr::OcrConfig {
        crate::ocr::OcrConfig {
            text_score: self.text_score,
            use_cls: self.use_cls,
            det_limit_side_len: self.det_limit_side_len.clamp(320, 1600),
            det_box_thresh: self.det_box_thresh.clamp(0.1, 0.95),
            det_unclip_ratio: self.det_unclip_ratio.clamp(1.0, 3.0),
            max_side_len: self.max_side_len.clamp(720, 4000),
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

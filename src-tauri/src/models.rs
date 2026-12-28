//! OCR 模型档案（轻量 / 高精度）的发现、解析与按需下载。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{anyhow, Result};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::paths;

/// 内置档案定义：id、展示名、子目录、说明
const BUILTIN: &[(&str, &str, &str, &str)] = &[
    (
        "mobile",
        "PP-OCRv4 轻量版",
        "mobile",
        "内置 · 约 16 MB · 速度快，适合截屏与批量图片",
    ),
    (
        "server",
        "PP-OCRv4 服务器版（高精度）",
        "server",
        "需下载 · 约 200 MB · 识别更准；自动搭配轻量检测模型以保住小字召回",
    ),
];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProfile {
    pub id: String,
    pub name: String,
    pub dir: String,
    pub available: bool,
    pub size_mb: f32,
    pub note: String,
    pub builtin: bool,
}

fn profile_dir_ready(dir: &Path) -> bool {
    dir.join("det.onnx").is_file() && dir.join("rec.onnx").is_file()
}

fn dir_size_mb(dir: &Path) -> f32 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    total += meta.len();
                }
            }
        }
    }
    total as f32 / (1024.0 * 1024.0)
}

/// 在两个根目录里找某个档案的实际位置
pub fn locate(data_dir: &Path, id: &str) -> Option<PathBuf> {
    for root in paths::model_roots(data_dir) {
        let dir = root.join(id);
        if profile_dir_ready(&dir) {
            return Some(dir);
        }
    }
    None
}

/// 解析设置里选中的档案目录（custom 时用自定义路径）
pub fn resolve_dir(data_dir: &Path, profile: &str, custom_dir: &str) -> PathBuf {
    if profile == "custom" {
        let custom = custom_dir.trim();
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }
    if let Some(dir) = locate(data_dir, profile) {
        return dir;
    }
    // 找不到时给一个可写目录，便于提示「请下载模型」
    data_dir.join("models").join(profile)
}

pub fn list(data_dir: &Path, custom_dir: &str) -> Vec<ModelProfile> {
    let mut out = Vec::new();
    for (id, name, sub, note) in BUILTIN {
        let dir = locate(data_dir, id);
        out.push(ModelProfile {
            id: id.to_string(),
            name: name.to_string(),
            dir: dir
                .clone()
                .map(|d| d.to_string_lossy().to_string())
                .unwrap_or_else(|| paths::models_dir().join(sub).to_string_lossy().to_string()),
            available: dir.is_some(),
            size_mb: dir.as_ref().map(|d| dir_size_mb(d)).unwrap_or(0.0),
            note: note.to_string(),
            builtin: *id == "mobile",
        });
    }

    let custom = custom_dir.trim();
    if !custom.is_empty() {
        let dir = PathBuf::from(custom);
        let ready = profile_dir_ready(&dir);
        out.push(ModelProfile {
            id: "custom".to_string(),
            name: "自定义模型目录".to_string(),
            dir: custom.to_string(),
            available: ready,
            size_mb: if ready { dir_size_mb(&dir) } else { 0.0 },
            note: if ready {
                "使用 det.onnx / rec.onnx / cls.onnx".to_string()
            } else {
                "目录中缺少 det.onnx 或 rec.onnx".to_string()
            },
            builtin: false,
        });
    }
    out
}

struct DownloadSpec {
    url: &'static str,
    /// 备用源（镜像），与 url 同为官方/镜像，下载前会测速择优
    mirror: &'static str,
    file: &'static str,
    bytes: u64,
}

fn specs(profile: &str) -> Option<Vec<DownloadSpec>> {
    match profile {
        "server" => Some(vec![
            DownloadSpec {
                url: "https://hf-mirror.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_server_infer.onnx",
                mirror: "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_server_infer.onnx",
                file: "det.onnx",
                bytes: 113_352_104,
            },
            DownloadSpec {
                url: "https://hf-mirror.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_server_infer.onnx",
                mirror: "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_server_infer.onnx",
                file: "rec.onnx",
                bytes: 90_530_732,
            },
        ]),
        _ => None,
    }
}

fn emit(app: &AppHandle, profile: &str, progress: f32, message: &str) {
    emit_state(app, profile, progress, message, "downloading");
}

fn emit_state(app: &AppHandle, profile: &str, progress: f32, message: &str, state: &str) {
    let _ = app.emit(
        "model-download",
        serde_json::json!({
            "profile": profile,
            "progress": progress,
            "message": message,
            "state": state,
        }),
    );
}

/// 后台下载并安装某个档案（依赖系统自带的 curl.exe）
pub fn start_download(app: AppHandle, data_dir: PathBuf, profile: String) {
    static BUSY: Mutex<bool> = Mutex::new(false);
    {
        let Ok(mut guard) = BUSY.lock() else { return };
        if *guard {
            return;
        }
        *guard = true;
    }

    std::thread::spawn(move || {
        let result = download_inner(&app, &data_dir, &profile);
        match result {
            Ok(()) => emit_state(&app, &profile, 1.0, "下载完成", "done"),
            Err(e) => emit_state(&app, &profile, 0.0, &format!("{e:#}"), "error"),
        }
        if let Ok(mut guard) = BUSY.lock() {
            *guard = false;
        }
    });
}

/// 模型各源测速后按快慢排序（hf-mirror 在国内通常更快）
fn rank_sources(urls: Vec<&'static str>) -> Vec<String> {
    let urls: Vec<String> = urls.into_iter().map(|u| u.to_string()).collect();
    if urls.len() < 2 {
        return urls;
    }
    crate::netutil::rank(&urls)
        .into_iter()
        .map(|r| r.url)
        .collect()
}

fn download_inner(app: &AppHandle, data_dir: &Path, profile: &str) -> Result<()> {
    let specs = specs(profile).ok_or_else(|| anyhow!("该模型无需下载"))?;
    let target_dir = data_dir.join("models").join(profile);
    std::fs::create_dir_all(&target_dir)?;

    let total: u64 = specs.iter().map(|s| s.bytes).sum();
    let mut done: u64 = 0;

    for spec in &specs {
        let dest = target_dir.join(spec.file);
        if dest.is_file() {
            let size = std::fs::metadata(&dest)?.len();
            if size == spec.bytes {
                done += spec.bytes;
                continue;
            }
            // 尺寸不符（旧的残缺文件）直接丢弃
            let _ = std::fs::remove_file(&dest);
        }

        // 保留 .part 文件，配合 curl -C - 实现断点续传
        let part = target_dir.join(format!(".{}.part", spec.file));
        let mut existing = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if existing >= spec.bytes {
            if existing == spec.bytes {
                std::fs::rename(&part, &dest)?;
                done += spec.bytes;
                continue;
            }
            let _ = std::fs::remove_file(&part);
            existing = 0;
        }

        let resume = existing > 0;
        let base = done;
        let message = if resume {
            format!(
                "断点续传 {} （已下载 {:.1} MB）",
                spec.file,
                existing as f32 / (1024.0 * 1024.0)
            )
        } else {
            format!("下载 {}", spec.file)
        };
        emit(app, profile, (done + existing) as f32 / total as f32, &message);

        // 两个源先测速，再按快慢顺序尝试；第一个源可续传
        let sources = rank_sources(vec![spec.url, spec.mirror]);
        let mut last_err: Option<anyhow::Error> = None;
        for (i, url) in sources.iter().enumerate() {
            let use_resume = resume && i == 0;
            if i > 0 {
                let _ = std::fs::remove_file(&part);
            }
            let expect = spec.bytes;
            let result = crate::netutil::download(url, &part, use_resume, &mut |now: u64| {
                let overall = base + now.min(expect);
                let p = (overall as f32 / total as f32).min(0.99);
                emit(app, profile, p, "下载模型文件…");
            });
            match result {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        if let Some(err) = last_err {
            return Err(anyhow!(
                "{err:#}（下载后端: {}）",
                crate::netutil::backend()
            ));
        }

        let size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if size < spec.bytes {
            return Err(anyhow!(
                "{} 未下载完整（{:.1}/{:.1} MB），可再次点击下载继续",
                spec.file,
                size as f32 / (1024.0 * 1024.0),
                spec.bytes as f32 / (1024.0 * 1024.0)
            ));
        }
        std::fs::rename(&part, &dest)?;
        done += spec.bytes;
    }

    // 分类模型沿用轻量版的即可
    let cls_src = locate(data_dir, "mobile").map(|d| d.join("cls.onnx"));
    if let Some(src) = cls_src {
        if src.is_file() {
            let _ = std::fs::copy(src, target_dir.join("cls.onnx"));
        }
    }
    Ok(())
}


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
        "需下载 · 约 200 MB · 识别更准，速度较慢",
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
    file: &'static str,
    bytes: u64,
}

fn specs(profile: &str) -> Option<Vec<DownloadSpec>> {
    match profile {
        "server" => Some(vec![
            DownloadSpec {
                url: "https://hf-mirror.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_server_infer.onnx",
                file: "det.onnx",
                bytes: 113_352_104,
            },
            DownloadSpec {
                url: "https://hf-mirror.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_server_infer.onnx",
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

        // 先尝试续传；服务端不支持 Range 时退回整包重下
        let result = run_curl(&spec.url, &part, resume, Some((app, profile, base, total, spec.bytes)));
        if let Err(err) = result {
            if resume {
                let _ = std::fs::remove_file(&part);
                emit(app, profile, done as f32 / total as f32, "续传失败，改为重新下载");
                run_curl(&spec.url, &part, false, Some((app, profile, done, total, spec.bytes)))
                    .map_err(|e| anyhow!("{err:#}；重试也失败: {e:#}"))?;
            } else {
                return Err(err);
            }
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

fn run_curl(
    url: &str,
    dest: &Path,
    resume: bool,
    progress: Option<(&AppHandle, &str, u64, u64, u64)>,
) -> Result<()> {
    let mut cmd = std::process::Command::new("curl.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.arg("-L").arg("--fail").arg("--silent").arg("--show-error");
    if resume {
        // -C - : 从已下载字节处继续
        cmd.arg("-C").arg("-");
    }
    cmd.arg("-o")
        .arg(dest)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| anyhow!("无法启动 curl.exe: {e}"))?;

    // 轮询文件大小回报进度（续传时以 .part 实际大小为准）
    loop {
        if let Some((app, profile, base, total, expect)) = progress {
            // dest 是 .part 文件，续传时它已包含之前下载的字节，因此直接用其大小
            let now = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
            let overall = base + now.min(expect);
            let p = overall as f32 / total as f32;
            emit(app, profile, p.min(0.99), "下载模型文件…");
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let mut msg = String::new();
                    if let Some(mut err) = child.stderr.take() {
                        use std::io::Read;
                        let _ = err.read_to_string(&mut msg);
                    }
                    return Err(anyhow!("curl 退出码 {:?} {}", status.code(), msg.trim()));
                }
                break;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(500)),
            Err(e) => return Err(anyhow!("等待下载失败: {e}")),
        }
    }
    Ok(())
}

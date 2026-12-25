//! 视频逐帧识别：ffmpeg 流式抽取 RGB 帧 → 差值哈希去重 → OCR。

use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use image::RgbImage;

use crate::formats::RunCtx;
use crate::model::{OcrUnit, TaskResult};
use crate::ocr::imageops::{dhash64, gray_stddev, hamming};

const MAX_WIDTH: u32 = 1280;

/// Windows 下隐藏子进程控制台窗口（否则调用 ffmpeg 会闪出一个黑框）
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub fn run(ctx: &mut RunCtx, path: &Path) -> Result<TaskResult> {
    let started = Instant::now();
    let ffmpeg = resolve_ffmpeg(&ctx.settings.ffmpeg_path)
        .ok_or_else(|| anyhow!("未找到 ffmpeg，请安装后在设置中指定路径（视频识别依赖 ffmpeg）"))?;
    let ffprobe = resolve_tool("ffprobe", ffmpeg.parent());

    let (src_w, src_h) = probe_size(&ffprobe, path).unwrap_or((1920, 1080));
    let duration = probe_duration(&ffprobe, path).unwrap_or(0.0);

    // 目标尺寸：限制宽度，保持比例，高度取偶数
    let out_w = src_w.min(MAX_WIDTH).max(16);
    let ratio = out_w as f32 / src_w.max(1) as f32;
    let out_h = (((src_h as f32 * ratio) / 2.0).round() as u32 * 2).max(16);
    let frame_bytes = (out_w as usize) * (out_h as usize) * 3;

    let fps = ctx.settings.video_fps.clamp(0.1, 10.0);
    let dedupe = ctx.settings.video_dedupe;
    let threshold = ctx.settings.video_dedupe_threshold;
    let max_frames = ctx.settings.video_max_frames.clamp(10, 10000);

    ctx.report(0.02, "启动 ffmpeg");

    let mut ffmpeg_cmd = Command::new(&ffmpeg);
    let mut child = hidden(&mut ffmpeg_cmd)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
        ])
        .arg(path)
        .args([
            "-an",
            "-vf",
            &format!("fps={fps},scale={out_w}:{out_h}"),
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .context("启动 ffmpeg 失败")?;

    let stderr_buf = drain_stderr(&mut child);

    let stdout = child.stdout.take().ok_or_else(|| anyhow!("无法读取 ffmpeg 输出"))?;
    let mut reader = BufReader::with_capacity(frame_bytes * 2, stdout);
    let mut buffer = vec![0u8; frame_bytes];

    let expected_frames = if duration > 0.0 { (duration * fps).max(1.0) } else { 0.0 };
    let mut units: Vec<OcrUnit> = Vec::new();
    let mut frame_index: u32 = 0;
    let mut kept: u32 = 0;
    let mut skipped: u32 = 0;
    let mut prev_hash: Option<u64> = None;

    loop {
        if ctx.cancelled() {
            let _ = child.kill();
            break;
        }
        match reader.read_exact(&mut buffer) {
            Ok(_) => {}
            Err(_) => break,
        }
        let time_s = frame_index as f32 / fps;
        frame_index += 1;

        let img = match RgbImage::from_raw(out_w, out_h, buffer.clone()) {
            Some(i) => i,
            None => continue,
        };

        // 近似帧过滤：画面几乎没变化就跳过
        if dedupe {
            let hash = dhash64(&img);
            let near = prev_hash.map(|p| hamming(p, hash) <= threshold).unwrap_or(false);
            prev_hash = Some(hash);
            if near {
                skipped += 1;
                continue;
            }
        }

        if kept >= max_frames {
            let _ = child.kill();
            break;
        }

        // 纯色/极低对比度画面没有识别价值
        if gray_stddev(&img) < 3.0 {
            skipped += 1;
            continue;
        }

        let progress = if expected_frames > 0.0 {
            (frame_index as f32 / expected_frames).min(0.99)
        } else {
            0.0
        };
        ctx.report(progress, &format!("第 {} 帧 · {:.1}s", kept + 1, time_s));

        let label = format!("{:.1}s", time_s);
        match ctx.ocr_unit(&img, kept, &label) {
            Ok(unit) => units.push(unit),
            Err(err) => {
                let _ = child.kill();
                let tail = stderr_buf.lock().map(|s| s.clone()).unwrap_or_default();
                return Err(anyhow!("{err}{}", if tail.is_empty() { String::new() } else { format!(" ({tail})") }));
            }
        }
        kept += 1;
    }

    let _ = child.kill();
    let _ = child.wait();

    if units.is_empty() {
        let tail = stderr_buf.lock().map(|s| s.clone()).unwrap_or_default();
        return Err(anyhow!(
            "未能从视频中取到可识别画面{}",
            if tail.is_empty() { String::new() } else { format!(": {tail}") }
        ));
    }

    ctx.report(1.0, "完成");
    let elapsed = started.elapsed().as_millis() as u64;
    let total = units.len() as u32;
    Ok(TaskResult::build(units, elapsed, total, skipped))
}

fn drain_stderr(child: &mut Child) -> Arc<Mutex<String>> {
    let buf = Arc::new(Mutex::new(String::new()));
    if let Some(stderr) = child.stderr.take() {
        let buf2 = Arc::clone(&buf);
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.take(8192).read_to_string(&mut s);
            if let Ok(mut guard) = buf2.lock() {
                *guard = s.lines().last().unwrap_or("").to_string();
            }
        });
    }
    buf
}

fn probe_size(ffprobe: &Option<PathBuf>, path: &Path) -> Option<(u32, u32)> {
    let exe = ffprobe.as_ref()?;
    let mut cmd = Command::new(exe);
    let out = hidden(&mut cmd)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains(','))?;
    let mut parts = line.split(',');
    let w = parts.next()?.trim().parse::<u32>().ok()?;
    let h = parts.next()?.trim().parse::<u32>().ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h))
}

fn probe_duration(ffprobe: &Option<PathBuf>, path: &Path) -> Option<f32> {
    let exe = ffprobe.as_ref()?;
    let mut cmd = Command::new(exe);
    let out = hidden(&mut cmd)
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse::<f32>().ok()
}

/// 清空 ffmpeg 探测缓存（「重新检测环境」时调用）
pub fn invalidate_ffmpeg_cache() {
    static CACHE: std::sync::Mutex<Option<(String, Option<PathBuf>)>> = std::sync::Mutex::new(None);
    if let Ok(mut guard) = CACHE.lock() {
        *guard = None;
    }
}

pub fn resolve_ffmpeg(configured: &str) -> Option<PathBuf> {
    // 结果缓存，避免每次 app_env() 都去探测一遍（也减少子进程创建）
    static CACHE: std::sync::Mutex<Option<(String, Option<PathBuf>)>> = std::sync::Mutex::new(None);
    if let Ok(guard) = CACHE.lock() {
        if let Some((key, value)) = guard.as_ref() {
            if key == configured {
                return value.clone();
            }
        }
    }

    let found = {
        let configured = configured.trim();
        if !configured.is_empty() {
            let p = PathBuf::from(configured);
            if p.is_file() {
                Some(p)
            } else {
                resolve_tool("ffmpeg", None)
            }
        } else {
            resolve_tool("ffmpeg", None)
        }
    };

    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((configured.to_string(), found.clone()));
    }
    found
}

fn resolve_tool(name: &str, prefer_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = prefer_dir {
        for ext in ["exe", ""] {
            let candidate = if ext.is_empty() { dir.join(name) } else { dir.join(format!("{name}.{ext}")) };
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Ok(out) = crate::netutil::quiet_command(name).arg("-version").output() {
        if out.status.success() {
            return Some(PathBuf::from(name));
        }
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for ext in ["exe", "cmd", ""] {
            let candidate = if ext.is_empty() { dir.join(name) } else { dir.join(format!("{name}.{ext}")) };
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn ffmpeg_available(configured: &str) -> Option<String> {
    resolve_ffmpeg(configured).map(|p| p.to_string_lossy().to_string())
}

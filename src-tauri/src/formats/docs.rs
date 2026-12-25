//! 电子书 / 版式文档（CBZ、EPUB、FB2、XPS、MOBI、PS）识别。
//!
//! 策略：
//! - 有文本层的（EPUB / FB2 / XPS / MOBI）优先抽文本，抽不到再对包内图片做 OCR；
//! - 纯图片的（CBZ）直接逐图 OCR；
//! - PS/EPS 交给本机 Ghostscript 渲染成图片后再 OCR（与 ffmpeg 类似的“可选外部依赖”）。

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;

use crate::formats::RunCtx;
use crate::model::{OcrUnit, TaskResult};
use crate::ocr::TextLine;

pub fn run(ctx: &mut RunCtx, path: &Path) -> Result<TaskResult> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "cbz" => run_cbz(ctx, path),
        "epub" => run_epub(ctx, path),
        "fb2" => run_fb2(ctx, path),
        "xps" | "oxps" => run_xps(ctx, path),
        "mobi" | "azw" | "azw3" => run_mobi(ctx, path),
        "ps" | "eps" => run_ps(ctx, path),
        _ => Err(anyhow!("不支持的文档格式: {ext}")),
    }
}

// ---------------- CBZ：图片压缩包 ----------------

fn run_cbz(ctx: &mut RunCtx, path: &Path) -> Result<TaskResult> {
    let started = Instant::now();
    let file = File::open(path).with_context(|| format!("无法打开 {}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("CBZ 不是有效的 zip 包")?;

    let mut images: BTreeMap<String, usize> = BTreeMap::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".png")
                || lower.ends_with(".jpg")
                || lower.ends_with(".jpeg")
                || lower.ends_with(".webp")
                || lower.ends_with(".bmp")
            {
                images.insert(name, i);
            }
        }
    }
    if images.is_empty() {
        return Err(anyhow!("CBZ 中没有图片"));
    }

    let total = images.len();
    let mut units = Vec::new();
    for (i, (name, _)) in images.into_iter().enumerate() {
        if ctx.cancelled() {
            anyhow::bail!("已取消");
        }
        ctx.report(i as f32 / total as f32, &format!("第 {}/{} 页", i + 1, total));
        let mut buf = Vec::new();
        if let Ok(mut entry) = archive.by_name(&name) {
            entry.read_to_end(&mut buf).ok();
        }
        let img = match image::load_from_memory(&buf) {
            Ok(img) => img.to_rgb8(),
            Err(_) => continue,
        };
        let unit = ctx.ocr_unit(&img, i as u32, &format!("第 {} 页", i + 1))?;
        units.push(unit);
    }
    ctx.report(1.0, "完成");
    let elapsed = started.elapsed().as_millis() as u64;
    Ok(TaskResult::build(units, elapsed, total as u32, 0))
}

// ---------------- EPUB：xhtml 文本 / 内嵌图片 ----------------

fn run_epub(ctx: &mut RunCtx, path: &Path) -> Result<TaskResult> {
    let started = Instant::now();
    ctx.report(0.05, "解析 EPUB");
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file).context("EPUB 不是有效的 zip 包")?;

    let mut pages: BTreeMap<String, usize> = BTreeMap::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".xhtml") || lower.ends_with(".html") || lower.ends_with(".htm") {
                pages.insert(name, i);
            }
        }
    }

    let mut units: Vec<OcrUnit> = Vec::new();
    for (i, (name, _)) in pages.into_iter().enumerate() {
        let mut xml = String::new();
        if let Ok(mut entry) = archive.by_name(&name) {
            entry.read_to_string(&mut xml).ok();
        }
        let lines = strip_markup(&xml);
        if lines.is_empty() {
            continue;
        }
        units.push(text_unit(i as u32, &format!("第 {} 节", i + 1), lines));
    }

    if total_chars(&units) < 10 {
        // 图文混排的 EPUB：退回图片 OCR
        units.clear();
        if let Some(result) = ocr_images_in_zip(ctx, &mut archive, started)? {
            return Ok(result);
        }
        return Err(anyhow!("EPUB 中没有可提取的文本或图片"));
    }

    ctx.report(1.0, "完成");
    let elapsed = started.elapsed().as_millis() as u64;
    let total = units.len() as u32;
    Ok(TaskResult::build(units, elapsed, total, 0))
}

// ---------------- FB2：单文件 XML ----------------

fn run_fb2(ctx: &mut RunCtx, path: &Path) -> Result<TaskResult> {
    let started = Instant::now();
    ctx.report(0.05, "解析 FB2");
    let xml = std::fs::read_to_string(path).with_context(|| "FB2 需要 UTF-8 编码（可先转码）")?;

    let mut reader = Reader::from_str(&xml);
    reader.config_mut().trim_text(true);
    let mut lines: Vec<String> = Vec::new();
    let mut buf = String::new();
    let mut in_paragraph = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                if local == "p" || local == "v" {
                    in_paragraph = true;
                    buf.clear();
                }
            }
            Ok(Event::Text(t)) => {
                if in_paragraph {
                    buf.push_str(&t.unescape().unwrap_or_default());
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                if local == "p" || local == "v" {
                    in_paragraph = false;
                    let text = buf.trim().to_string();
                    if !text.is_empty() {
                        lines.push(text);
                    }
                    buf.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }

    if lines.is_empty() {
        return Err(anyhow!("FB2 中没有可提取的文本"));
    }
    let unit = text_unit(0, "正文", lines);
    let elapsed = started.elapsed().as_millis() as u64;
    Ok(TaskResult::build(vec![unit], elapsed, 1, 0))
}

// ---------------- XPS：FixedPage 的 Glyphs ----------------

fn run_xps(ctx: &mut RunCtx, path: &Path) -> Result<TaskResult> {
    let started = Instant::now();
    ctx.report(0.05, "解析 XPS");
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file).context("XPS 不是有效的 zip 包")?;

    let mut pages: BTreeMap<String, usize> = BTreeMap::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            if name.to_ascii_lowercase().ends_with(".fpage") {
                pages.insert(name, i);
            }
        }
    }

    let mut units: Vec<OcrUnit> = Vec::new();
    for (i, (name, _)) in pages.into_iter().enumerate() {
        let mut xml = String::new();
        if let Ok(mut entry) = archive.by_name(&name) {
            entry.read_to_string(&mut xml).ok();
        }
        let lines = extract_glyphs(&xml);
        if !lines.is_empty() {
            units.push(text_unit(i as u32, &format!("第 {} 页", i + 1), lines));
        }
    }

    if total_chars(&units) < 10 {
        units.clear();
        if let Some(result) = ocr_images_in_zip(ctx, &mut archive, started)? {
            return Ok(result);
        }
        return Err(anyhow!("XPS 中没有可提取的文本或图片"));
    }

    ctx.report(1.0, "完成");
    let elapsed = started.elapsed().as_millis() as u64;
    let total = units.len() as u32;
    Ok(TaskResult::build(units, elapsed, total, 0))
}

fn extract_glyphs(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut lines = Vec::new();
    let mut current = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                if local == "Glyphs" {
                    for attr in e.attributes().flatten() {
                        let key = String::from_utf8_lossy(attr.key.as_ref()).to_string();
                        if key.ends_with("UnicodeString") {
                            if let Ok(value) = attr.decode_and_unescape_value(reader.decoder()) {
                                current.push_str(&value);
                            }
                        }
                    }
                } else if local == "Path" && !current.trim().is_empty() {
                    lines.push(current.trim().to_string());
                    current.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    if !current.trim().is_empty() {
        lines.push(current.trim().to_string());
    }
    lines
}

// ---------------- MOBI：PalmDOC ----------------

fn run_mobi(ctx: &mut RunCtx, path: &Path) -> Result<TaskResult> {
    let started = Instant::now();
    ctx.report(0.05, "解析 MOBI");
    let data = std::fs::read(path)?;
    if data.len() < 100 || &data[60..68] != b"BOOKMOBI" {
        return Err(anyhow!("不是受支持的 MOBI/AZW 文件"));
    }

    let record_count = be_u16(&data, 76) as usize;
    let mut offsets = Vec::with_capacity(record_count);
    for i in 0..record_count {
        let pos = 78 + i * 8;
        if pos + 4 > data.len() {
            break;
        }
        offsets.push(be_u32(&data, pos) as usize);
    }
    if offsets.is_empty() {
        return Err(anyhow!("MOBI 记录表损坏"));
    }

    let rec0 = offsets[0];
    if rec0 + 16 > data.len() {
        return Err(anyhow!("MOBI 头损坏"));
    }
    let compression = be_u16(&data, rec0);
    let text_length = be_u32(&data, rec0 + 4) as usize;

    let mut raw: Vec<u8> = Vec::new();
    for i in 1..offsets.len() {
        let start = offsets[i];
        let end = offsets.get(i + 1).copied().unwrap_or(data.len());
        if start >= end || end > data.len() {
            break;
        }
        let chunk = &data[start..end];
        match compression {
            1 => raw.extend_from_slice(chunk),
            2 => raw.extend_from_slice(&palmdoc_decompress(chunk)),
            17480 => {
                return Err(anyhow!(
                    "该 MOBI 使用 HUFF/CDIC 压缩，暂不支持；请先用 Calibre 转成 EPUB"
                ))
            }
            other => return Err(anyhow!("不支持的 MOBI 压缩方式: {other}")),
        }
        if raw.len() >= text_length {
            break;
        }
    }
    if raw.len() > text_length && text_length > 0 {
        raw.truncate(text_length);
    }

    let html = decode_mobi_text(&raw);
    let lines = strip_markup(&html);
    if lines.is_empty() {
        return Err(anyhow!("MOBI 中没有可提取的文本"));
    }
    let unit = text_unit(0, "正文", lines);
    ctx.report(1.0, "完成");
    let elapsed = started.elapsed().as_millis() as u64;
    Ok(TaskResult::build(vec![unit], elapsed, 1, 0))
}

fn decode_mobi_text(raw: &[u8]) -> String {
    // MOBI 文本常见 UTF-8 与 CP1252，先尝试 UTF-8，失败按字节替换
    match std::str::from_utf8(raw) {
        Ok(s) => s.to_string(),
        Err(_) => raw.iter().map(|&b| b as char).collect(),
    }
}

fn palmdoc_decompress(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(data.len() * 4);
    let mut i = 0usize;
    while i < data.len() {
        let c = data[i];
        i += 1;
        match c {
            0 => out.push(0),
            1..=8 => {
                let end = (i + c as usize).min(data.len());
                out.extend_from_slice(&data[i..end]);
                i = end;
            }
            9..=0x7f => out.push(c),
            0x80..=0xbf => {
                if i >= data.len() {
                    break;
                }
                let pair = ((c as usize) << 8) | data[i] as usize;
                i += 1;
                let distance = (pair >> 3) & 0x7ff;
                let length = (pair & 0x07) + 3;
                if distance == 0 || distance > out.len() {
                    continue;
                }
                let start = out.len() - distance;
                for k in 0..length {
                    let byte = out[start + k];
                    out.push(byte);
                }
            }
            _ => {
                out.push(b' ');
                out.push(c ^ 0x80);
            }
        }
    }
    out
}

// ---------------- PS / EPS：交给 Ghostscript ----------------

fn run_ps(ctx: &mut RunCtx, path: &Path) -> Result<TaskResult> {
    let started = Instant::now();
    let gs = find_ghostscript(&ctx.settings.ghostscript_path).ok_or_else(|| {
        anyhow!("PS/EPS 需要 Ghostscript 渲染：请在设置 → 文档中指定 gswin64c.exe，或先转成 PDF")
    })?;

    let tmp = std::env::temp_dir().join(format!("crocr-ps-{}", crate::jobs::now_ms()));
    std::fs::create_dir_all(&tmp)?;
    ctx.report(0.05, "Ghostscript 渲染中");

    let pattern = tmp.join("page-%03d.png");
    let mut cmd = Command::new(&gs);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd
        .args(["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=png16m", "-r150"])
        .arg(format!("-sOutputFile={}", pattern.display()))
        .arg(path)
        .output()
        .map_err(|e| anyhow!("启动 Ghostscript 失败: {e}"))?;

    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr).to_string();
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(anyhow!("Ghostscript 渲染失败: {}", msg.trim()));
    }

    let mut files: Vec<PathBuf> = std::fs::read_dir(&tmp)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().map(|e| e == "png").unwrap_or(false))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    if files.is_empty() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(anyhow!("Ghostscript 没有输出页面"));
    }

    let mut units = Vec::new();
    for (i, file) in files.iter().enumerate() {
        if ctx.cancelled() {
            break;
        }
        ctx.report(i as f32 / files.len() as f32, &format!("第 {} 页", i + 1));
        let img = match image::open(file) {
            Ok(img) => img.to_rgb8(),
            Err(_) => continue,
        };
        if let Ok(unit) = ctx.ocr_unit(&img, i as u32, &format!("第 {} 页", i + 1)) {
            units.push(unit);
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);

    if units.is_empty() {
        return Err(anyhow!("PS 没有可识别的页面"));
    }
    ctx.report(1.0, "完成");
    let elapsed = started.elapsed().as_millis() as u64;
    let total = units.len() as u32;
    Ok(TaskResult::build(units, elapsed, total, 0))
}

/// 清空 Ghostscript 探测缓存（安装完 / 手动点「重新检测环境」时调用）
pub fn invalidate_ghostscript_cache() {
    static CACHE: std::sync::Mutex<Option<(String, Option<PathBuf>)>> = std::sync::Mutex::new(None);
    if let Ok(mut guard) = CACHE.lock() {
        *guard = None;
    }
}

pub fn find_ghostscript(configured: &str) -> Option<PathBuf> {
    // 结果缓存：避免每次 app_env() 都去 spawn 多个进程探测
    static CACHE: std::sync::Mutex<Option<(String, Option<PathBuf>)>> = std::sync::Mutex::new(None);
    let key = configured.trim().to_string();
    if let Ok(guard) = CACHE.lock() {
        if let Some((cached_key, value)) = guard.as_ref() {
            if cached_key == &key {
                return value.clone();
            }
        }
    }
    let found = find_ghostscript_inner(&key);
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((key, found.clone()));
    }
    found
}

fn find_ghostscript_inner(configured: &str) -> Option<PathBuf> {
    let configured = configured.trim();
    if !configured.is_empty() {
        let p = PathBuf::from(configured);
        if p.is_file() {
            return Some(p);
        }
    }
    // 常见安装位置（含 per-user 安装与自定义目录）
    let mut roots: Vec<PathBuf> = vec![
        PathBuf::from(r"C://Program Files//gs"),
        PathBuf::from(r"C://Program Files (x86)//gs"),
        PathBuf::from(r"C://Program Files//Ghostscript"),
        PathBuf::from(r"C://Program Files (x86)//Ghostscript"),
    ];
    for var in ["LOCALAPPDATA", "APPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = std::env::var_os(var) {
            let base = PathBuf::from(base);
            roots.push(base.join("gs"));
            roots.push(base.join("Ghostscript"));
            roots.push(base.join("Programs").join("gs"));
        }
    }

    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        dirs.reverse();
        for dir in dirs {
            for exe in ["gswin64c.exe", "gswin32c.exe"] {
                for candidate in [dir.join("bin").join(exe), dir.join(exe)] {
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    for name in ["gswin64c.exe", "gswin32c.exe", "gs.exe", "gs"] {
        if let Ok(out) = crate::netutil::quiet_command(name).arg("--version").output() {
            if out.status.success() {
                return Some(PathBuf::from(name));
            }
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            for name in ["gswin64c.exe", "gswin32c.exe", "gs.exe"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

// ---------------- 公共工具 ----------------

fn text_unit(index: u32, label: &str, lines: Vec<String>) -> OcrUnit {
    let lines: Vec<TextLine> = lines
        .into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .map(|text| TextLine { text, score: 1.0, polygon: Vec::new() })
        .collect();
    let layout_text = lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
    OcrUnit {
        index,
        label: label.to_string(),
        width: 0,
        height: 0,
        elapsed_ms: 0,
        lines,
        preview: None,
        layout_text,
        barcodes: Vec::new(),
    }
}

fn total_chars(units: &[OcrUnit]) -> usize {
    units
        .iter()
        .map(|u| u.lines.iter().map(|l| l.text.chars().count()).sum::<usize>())
        .sum()
}

/// 兜底：把压缩包里的图片逐张 OCR
fn ocr_images_in_zip(
    ctx: &mut RunCtx,
    archive: &mut zip::ZipArchive<File>,
    started: Instant,
) -> Result<Option<TaskResult>> {
    let mut images: BTreeMap<String, ()> = BTreeMap::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let lower = entry.name().to_ascii_lowercase();
            if lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
                images.insert(entry.name().to_string(), ());
            }
        }
    }
    if images.is_empty() {
        return Ok(None);
    }
    let total = images.len();
    let mut units = Vec::new();
    for (i, name) in images.keys().enumerate() {
        if ctx.cancelled() {
            break;
        }
        let mut buf = Vec::new();
        if let Ok(mut entry) = archive.by_name(name) {
            entry.read_to_end(&mut buf).ok();
        }
        let Ok(img) = image::load_from_memory(&buf) else { continue };
        ctx.report(i as f32 / total as f32, &format!("图片 {}/{}", i + 1, total));
        if let Ok(unit) = ctx.ocr_unit(&img.to_rgb8(), i as u32, &format!("图片 {}", i + 1)) {
            units.push(unit);
        }
    }
    if units.is_empty() {
        return Ok(None);
    }
    let elapsed = started.elapsed().as_millis() as u64;
    let count = units.len() as u32;
    Ok(Some(TaskResult::build(units, elapsed, count, 0)))
}

/// 极简 HTML/XHTML 文本抽取：块级标签断行，去掉脚本样式与实体
fn strip_markup(html: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut in_tag = false;
    let mut skip_depth = 0usize;
    let mut tag = String::new();

    let bytes: Vec<char> = html.chars().collect();
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i];
        if c == '<' {
            in_tag = true;
            tag.clear();
            i += 1;
            continue;
        }
        if in_tag {
            if c == '>' {
                in_tag = false;
                let lower = tag.trim().to_ascii_lowercase();
                let name = lower.trim_start_matches('/').split_whitespace().next().unwrap_or("");
                let closing = lower.starts_with('/');
                if matches!(name, "script" | "style") {
                    if closing {
                        skip_depth = skip_depth.saturating_sub(1);
                    } else {
                        skip_depth += 1;
                    }
                }
                if skip_depth == 0
                    && (closing || lower.ends_with('/'))
                    && matches!(
                        name,
                        "p" | "div" | "br" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "tr" | "section" | "blockquote"
                    )
                {
                    flush(&mut text, &mut out);
                }
            } else {
                tag.push(c);
            }
            i += 1;
            continue;
        }
        if skip_depth == 0 {
            text.push(c);
        }
        i += 1;
    }
    flush(&mut text, &mut out);
    out
}

fn flush(text: &mut String, out: &mut Vec<String>) {
    let cleaned = decode_entities(text.trim());
    if !cleaned.is_empty() {
        out.push(cleaned);
    }
    text.clear();
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let end = tail.find(';').filter(|e| *e <= 10);
        match end {
            Some(e) => {
                let entity = &tail[1..e];
                let ch = match entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    other => {
                        if let Some(hex) = other.strip_prefix("#x").or_else(|| other.strip_prefix("#X")) {
                            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                        } else if let Some(dec) = other.strip_prefix('#') {
                            dec.parse::<u32>().ok().and_then(char::from_u32)
                        } else {
                            None
                        }
                    }
                };
                if let Some(c) = ch {
                    out.push(c);
                }
                rest = &tail[e + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn be_u16(data: &[u8], pos: usize) -> u16 {
    u16::from_be_bytes([data[pos], data[pos + 1]])
}

fn be_u32(data: &[u8], pos: usize) -> u32 {
    u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_installed_ghostscript() {
        // 仅在系统已安装时校验探测逻辑
        let base = PathBuf::from(r"C://Program Files//gs");
        if !base.is_dir() {
            return;
        }
        crate::formats::docs::invalidate_ghostscript_cache();
        let found = find_ghostscript("");
        println!("找到: {found:?}");
        assert!(found.is_some(), "已安装 Ghostscript 但未被探测到");
        let path = found.unwrap();
        assert!(path.ends_with("bin\\gswin64c.exe") || path.ends_with("bin/gswin64c.exe"), "{path:?}");
    }

    #[test]
    fn strips_html() {
        let html = "<html><head><style>p{color:red}</style></head><body><p>第一段 &amp; 内容</p><p>第二段</p></body></html>";
        let lines = strip_markup(html);
        assert_eq!(lines, vec!["第一段 & 内容", "第二段"]);
    }

    #[test]
    fn palmdoc_roundtrip() {
        // 纯文本（无压缩标记）应原样输出
        let data = b"hello world";
        assert_eq!(palmdoc_decompress(data), data.to_vec());
    }
}

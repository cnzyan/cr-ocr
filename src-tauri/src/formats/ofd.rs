//! OFD（GB/T 33190 版式文档）识别。
//!
//! OFD 是 zip + XML 结构：优先读取 `Pages/Page_N/Content.xml` 中的 TextCode 文本对象，
//! 若文档是扫描件（没有文本对象），则对包内的图片资源做 OCR。

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;

use crate::formats::RunCtx;
use crate::model::{OcrUnit, TaskResult};
use crate::ocr::TextLine;

struct PageText {
    index: u32,
    lines: Vec<String>,
}

pub fn run(ctx: &mut RunCtx, path: &Path) -> Result<TaskResult> {
    let started = Instant::now();
    ctx.report(0.05, "解析 OFD");

    let file = File::open(path).with_context(|| format!("无法打开 OFD: {}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("OFD 不是有效的 zip 包")?;

    let mut names: Vec<String> = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            names.push(entry.name().to_string());
        }
    }

    let mut page_names: Vec<(u32, String)> = names
        .iter()
        .filter(|n| n.ends_with("Content.xml") && n.contains("/Pages/Page_"))
        .filter_map(|n| page_number(n).map(|idx| (idx, n.clone())))
        .collect();
    page_names.sort_by_key(|(idx, _)| *idx);

    let mut pages: Vec<PageText> = Vec::new();
    for (idx, name) in &page_names {
        let mut xml = String::new();
        if let Ok(mut entry) = archive.by_name(name) {
            entry.read_to_string(&mut xml).ok();
        }
        let lines = extract_text_lines(&xml);
        pages.push(PageText { index: *idx, lines });
    }

    let text_total: usize = pages.iter().map(|p| p.lines.iter().map(|l| l.chars().count()).sum::<usize>()).sum();

    // 扫描件：直接 OCR 包内图片
    if text_total < 10 {
        let images: Vec<String> = names
            .iter()
            .filter(|n| {
                let lower = n.to_ascii_lowercase();
                lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".bmp")
            })
            .cloned()
            .collect();
        if images.is_empty() {
            return Err(anyhow!("OFD 中没有可提取的文本或图片"));
        }
        let mut units = Vec::new();
        for (i, name) in images.iter().enumerate() {
            if ctx.cancelled() {
                anyhow::bail!("已取消");
            }
            ctx.report(i as f32 / images.len() as f32, &format!("图片资源 {}/{}", i + 1, images.len()));
            let mut buf = Vec::new();
            if let Ok(mut entry) = archive.by_name(name) {
                entry.read_to_end(&mut buf).ok();
            }
            let img = match image::load_from_memory(&buf) {
                Ok(img) => img.to_rgb8(),
                Err(_) => continue,
            };
            let unit = ctx.ocr_unit(&img, i as u32, &format!("图片 {}", i + 1))?;
            units.push(unit);
        }
        let elapsed = started.elapsed().as_millis() as u64;
        let total = units.len() as u32;
        return Ok(TaskResult::build(units, elapsed, total, 0));
    }

    let mut units: Vec<OcrUnit> = Vec::new();
    for (i, page) in pages.iter().enumerate() {
        if ctx.cancelled() {
            anyhow::bail!("已取消");
        }
        ctx.report(i as f32 / pages.len() as f32, &format!("第 {} 页", page.index + 1));
        let lines: Vec<TextLine> = page
            .lines
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .map(|text| TextLine { text, score: 1.0, polygon: Vec::new() })
            .collect();
        let layout_text = lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
        units.push(OcrUnit {
            index: i as u32,
            label: format!("第 {} 页", page.index + 1),
            width: 0,
            height: 0,
            elapsed_ms: 0,
            lines,
            preview: None,
            layout_text,
            barcodes: Vec::new(),
        });
    }

    ctx.report(1.0, "完成");
    let elapsed = started.elapsed().as_millis() as u64;
    let total = units.len() as u32;
    Ok(TaskResult::build(units, elapsed, total, 0))
}

fn page_number(name: &str) -> Option<u32> {
    let idx = name.rfind("Page_")?;
    let rest = &name[idx + 5..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// 从页面 XML 中提取所有 TextCode 文本（每个 TextCode 视为一行）
fn extract_text_lines(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut lines: Vec<String> = Vec::new();
    let mut in_text = false;
    let mut buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let name = e.local_name();
                let local = String::from_utf8_lossy(name.as_ref()).to_string();
                if local == "TextCode" {
                    in_text = true;
                    buf.clear();
                }
            }
            Ok(Event::Text(t)) => {
                if in_text {
                    buf.push_str(&t.unescape().unwrap_or_default());
                }
            }
            Ok(Event::CData(t)) => {
                if in_text {
                    buf.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                if local == "TextCode" {
                    in_text = false;
                    if !buf.trim().is_empty() {
                        lines.push(buf.clone());
                    }
                    buf.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    lines
}

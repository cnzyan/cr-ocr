//! PDF 识别：pdfium 渲染每一页 → OCR；可选直接提取文本层。

use std::cell::RefCell;
use std::path::Path;
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use image::RgbImage;
use pdfium_render::prelude::{PdfRenderConfig, Pdfium};

use crate::formats::{parse_page_range, RunCtx};
use crate::model::{OcrUnit, TaskResult};
use crate::ocr::TextLine;

thread_local! {
    static PDFIUM: RefCell<Option<Pdfium>> = const { RefCell::new(None) };
}

fn with_pdfium<T>(f: impl FnOnce(&Pdfium) -> Result<T>) -> Result<T> {
    PDFIUM.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let dir = crate::paths::resources_dir();
            let dll = Pdfium::pdfium_platform_library_name_at_path(&dir);
            let bindings = Pdfium::bind_to_library(&dll)
                .or_else(|_| Pdfium::bind_to_system_library())
                .map_err(|e| {
                    anyhow!(
                        "无法加载 pdfium ({}): {e}",
                        dll.display()
                    )
                })?;
            *slot = Some(Pdfium::new(bindings));
        }
        let pdfium = slot.as_ref().unwrap();
        f(pdfium)
    })
}

pub fn run(ctx: &mut RunCtx, path: &Path) -> Result<TaskResult> {
    let started = Instant::now();
    let dpi = ctx.settings.pdf_dpi.clamp(96, 400);
    let use_text_layer = ctx.settings.pdf_use_text_layer;
    let page_spec = ctx.settings.pdf_pages.clone();

    let mut units: Vec<OcrUnit> = Vec::new();
    let mut total_units = 0u32;

    with_pdfium(|pdfium| {
        let doc = pdfium
            .load_pdf_from_file(path, None)
            .with_context(|| format!("无法解析 PDF: {}", path.display()))?;
        let page_count = doc.pages().len() as usize;
        if page_count == 0 {
            return Err(anyhow!("PDF 中没有页面"));
        }
        let pages = parse_page_range(&page_spec, page_count);
        total_units = pages.len() as u32;

        for (step, &page_index) in pages.iter().enumerate() {
            if ctx.cancelled() {
                anyhow::bail!("已取消");
            }
            let label = format!("第 {} 页", page_index + 1);
            ctx.report(step as f32 / pages.len() as f32, &format!("{label} 渲染中"));

            let page = doc
                .pages()
                .get(page_index as i32)
                .with_context(|| format!("读取 {label} 失败"))?;

            // 文本层可直接提取（多见于电子版 PDF）
            if use_text_layer {
                let text = page.text().map(|t| t.all()).unwrap_or_default();
                let lines: Vec<TextLine> = text
                    .lines()
                    .map(|l| l.trim_end().to_string())
                    .filter(|l| !l.trim().is_empty())
                    .map(|text| TextLine { text, score: 1.0, polygon: Vec::new() })
                    .collect();
                if !lines.is_empty() {
                    let (w, h) = page_size(&page);
                    let layout_text =
                        lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
                    units.push(OcrUnit {
                        index: step as u32,
                        label,
                        width: w,
                        height: h,
                        elapsed_ms: 0,
                        lines,
                        preview: None,
                        layout_text,
                        barcodes: Vec::new(),
                    });
                    continue;
                }
            }

            let config = PdfRenderConfig::new().scale_page_by_factor(dpi as f32 / 72.0);
            let bitmap = page
                .render_with_config(&config)
                .with_context(|| format!("渲染 {label} 失败"))?;
            let (w, h) = (bitmap.width() as u32, bitmap.height() as u32);
            let rgba = bitmap.as_rgba_bytes();
            let img = RgbImage::from_raw(w, h, rgba_to_rgb_vec(&rgba))
                .ok_or_else(|| anyhow!("{label} 位图转换失败"))?;

            ctx.report(step as f32 / pages.len() as f32, &format!("{label} 识别中"));
            let unit = ctx.ocr_unit(&img, step as u32, &label)?;
            units.push(unit);
        }
        Ok(())
    })?;

    ctx.report(1.0, "完成");
    let elapsed = started.elapsed().as_millis() as u64;
    Ok(TaskResult::build(units, elapsed, total_units, 0))
}

fn rgba_to_rgb_vec(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4).flat_map(|c| [c[0], c[1], c[2]]).collect()
}

/// 页面尺寸（点 → 像素近似），仅用于前端画布比例
fn page_size(page: &pdfium_render::prelude::PdfPage<'_>) -> (u32, u32) {
    let w = page.width().value as u32;
    let h = page.height().value as u32;
    (w.max(1), h.max(1))
}

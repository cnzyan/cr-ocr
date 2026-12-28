//! 单张 / 多张图片识别。

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};

use crate::formats::RunCtx;
use crate::model::TaskResult;

pub fn run(ctx: &mut RunCtx, path: &Path) -> Result<TaskResult> {
    let started = Instant::now();
    ctx.report(0.05, "解码图片");

    let img = image::open(path)
        .with_context(|| format!("无法打开图片: {}", path.display()))?
        .to_rgb8();

    if ctx.cancelled() {
        anyhow::bail!("已取消");
    }

    ctx.report(0.2, "识别中");
    let t_ocr = std::time::Instant::now();
    let unit = ctx.ocr_unit(&img, 0, "整图")?;
    crate::logln!(
        "[task] {} 解码 {:?} 识别 {:?} 行数 {} 条码 {}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        t_ocr.duration_since(started),
        t_ocr.elapsed(),
        unit.lines.len(),
        unit.barcodes.len()
    );
    ctx.report(1.0, "完成");

    let elapsed = started.elapsed().as_millis() as u64;
    Ok(TaskResult::build(vec![unit], elapsed, 1, 0))
}

/// 供截屏识别复用：内存中的图片 → 结果
pub fn run_from_rgb(ctx: &mut RunCtx, img: &image::RgbImage, label: &str) -> Result<TaskResult> {
    let started = Instant::now();
    ctx.report(0.2, "识别中");
    let unit = ctx.ocr_unit(img, 0, label)?;
    ctx.report(1.0, "完成");
    let elapsed = started.elapsed().as_millis() as u64;
    Ok(TaskResult::build(vec![unit], elapsed, 1, 0))
}

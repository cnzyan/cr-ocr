//! 各类输入（图片 / PDF / OFD / 视频 / 截屏）到 OCR 结果的适配层。

pub mod docs;
pub mod image;
pub mod ofd;
pub mod pdf;
pub mod screen;
pub mod video;

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use base64::Engine;
use ::image::{DynamicImage, RgbImage, RgbaImage};

use crate::model::{OcrUnit, Settings};
use crate::ocr::OcrEngine;

/// 相同画面结果缓存：批量里重复图片 / 视频里静止画面可直接复用，省掉整轮推理
static RESULT_CACHE: std::sync::Mutex<std::collections::VecDeque<(u64, Vec<crate::ocr::TextLine>)>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

const CACHE_CAP: usize = 32;

pub fn clear_ocr_cache() {
    if let Ok(mut cache) = RESULT_CACHE.lock() {
        cache.clear();
    }
}

/// 快速整图哈希（FNV-1a），精确到像素，避免 dhash 误命中
fn image_hash(img: &RgbImage) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in img.as_raw() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h ^= (img.width() as u64) << 32 ^ img.height() as u64;
    h
}

fn cache_get(key: u64) -> Option<Vec<crate::ocr::TextLine>> {
    let mut cache = RESULT_CACHE.lock().ok()?;
    if let Some(pos) = cache.iter().position(|(k, _)| *k == key) {
        let item = cache.remove(pos)?;
        let lines = item.1.clone();
        cache.push_back(item);
        return Some(lines);
    }
    None
}

fn cache_put(key: u64, lines: &[crate::ocr::TextLine]) {
    if let Ok(mut cache) = RESULT_CACHE.lock() {
        cache.push_back((key, lines.to_vec()));
        while cache.len() > CACHE_CAP {
            cache.pop_front();
        }
    }
}

pub struct RunCtx<'a> {
    pub engine: &'a mut OcrEngine,
    pub settings: &'a Settings,
    pub cancel: Arc<AtomicBool>,
    pub progress: Box<dyn FnMut(f32, &str) + 'a>,
    pub preview_budget: usize,
}

impl<'a> RunCtx<'a> {
    pub fn new(
        engine: &'a mut OcrEngine,
        settings: &'a Settings,
        cancel: Arc<AtomicBool>,
        progress: Box<dyn FnMut(f32, &str) + 'a>,
    ) -> Self {
        Self { engine, settings, cancel, progress, preview_budget: 6 }
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn report(&mut self, progress: f32, stage: &str) {
        (self.progress)(progress.clamp(0.0, 1.0), stage);
    }

    pub fn ocr_unit(&mut self, img: &RgbImage, index: u32, label: &str) -> Result<OcrUnit> {
        let started = Instant::now();
        let key = image_hash(img);
        let lines = match cache_get(key) {
            Some(cached) => {
                crate::logln!("[cache] 画面未变化，复用识别结果（{} 行）", cached.len());
                cached
            }
            None => {
                let lines = self.engine.recognize(img)?;
                cache_put(key, &lines);
                lines
            }
        };
        let preview = if self.preview_budget > 0 {
            self.preview_budget -= 1;
            make_preview(img)
        } else {
            None
        };
        let layout_text = crate::ocr::layout::layout_text(&lines);
        let barcodes = if self.settings.enable_barcodes {
            crate::barcode::scan(img)
        } else {
            Vec::new()
        };
        Ok(OcrUnit {
            index,
            label: label.to_string(),
            width: img.width(),
            height: img.height(),
            elapsed_ms: started.elapsed().as_millis() as u64,
            lines,
            preview,
            layout_text,
            barcodes,
        })
    }
}

/// 生成压缩预览图（data URL），供前端做叠框展示
pub fn make_preview(img: &RgbImage) -> Option<String> {
    let max_w = 1100u32;
    let source = if img.width() > max_w {
        let ratio = max_w as f32 / img.width() as f32;
        let h = (img.height() as f32 * ratio).max(1.0) as u32;
        ::image::imageops::resize(img, max_w, h, ::image::imageops::FilterType::Triangle)
    } else {
        img.clone()
    };
    let mut buf = Cursor::new(Vec::new());
    let encoder = ::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 78);
    DynamicImage::ImageRgb8(source).write_with_encoder(encoder).ok()?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(buf.get_ref());
    Some(format!("data:image/jpeg;base64,{b64}"))
}

/// 截屏遮罩用的预览图：JPEG data URL（比 PNG 小一个数量级，避免卡顿）
pub fn rgba_preview_data_url(img: &RgbaImage, quality: u8) -> Option<String> {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return None;
    }
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in img.pixels() {
        rgb.push(px[0]);
        rgb.push(px[1]);
        rgb.push(px[2]);
    }
    let mut buf = Cursor::new(Vec::new());
    let mut encoder = ::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    encoder
        .encode(&rgb, w, h, ::image::ExtendedColorType::Rgb8)
        .ok()?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(buf.get_ref());
    Some(format!("data:image/jpeg;base64,{b64}"))
}

pub fn rgba_to_rgb(img: &RgbaImage) -> RgbImage {
    let (w, h) = (img.width(), img.height());
    let mut out = RgbImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels() {
        out.put_pixel(x, y, ::image::Rgb([px[0], px[1], px[2]]));
    }
    out
}

/// 解析 "1-3,5,8" 形式的页码范围（1 基）
pub fn parse_page_range(spec: &str, total: usize) -> Vec<usize> {
    let spec = spec.trim();
    if spec.is_empty() {
        return (0..total).collect();
    }
    let mut out: Vec<usize> = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((a, b)) = part.split_once('-') {
            let a = a.trim().parse::<usize>().unwrap_or(1).max(1);
            let b = b.trim().parse::<usize>().unwrap_or(a).max(a);
            for p in a..=b.min(total) {
                if p >= 1 && p <= total {
                    out.push(p - 1);
                }
            }
        } else if let Ok(p) = part.parse::<usize>() {
            if p >= 1 && p <= total {
                out.push(p - 1);
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    if out.is_empty() {
        (0..total).collect()
    } else {
        out
    }
}

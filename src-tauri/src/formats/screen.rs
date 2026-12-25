//! 屏幕截取：抓取鼠标所在显示器，并按选区裁剪。

use anyhow::{anyhow, Result};
use image::RgbaImage;
use xcap::Monitor;

pub struct MonitorShot {
    pub image: RgbaImage,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
}

pub fn capture_monitor_at(cursor: Option<(i32, i32)>) -> Result<MonitorShot> {
    let monitor = match cursor {
        Some((x, y)) => Monitor::from_point(x, y)
            .or_else(|_| {
                Monitor::all().and_then(|list| {
                    Ok(list
                        .into_iter()
                        .find(|m| m.is_primary().unwrap_or(false))
                        .unwrap_or_else(|| Monitor::from_point(0, 0).unwrap()))
                })
            })
            .map_err(|e| anyhow!("获取显示器失败: {e}"))?,
        None => Monitor::all()
            .and_then(|list| {
                if list.is_empty() {
                    return Err(xcap::XCapError::new("没有可用显示器"));
                }
                Ok(list
                    .into_iter()
                    .find(|m| m.is_primary().unwrap_or(false))
                    .unwrap_or_else(|| Monitor::from_point(0, 0).unwrap()))
            })
            .map_err(|e| anyhow!("获取显示器失败: {e}"))?,
    };

    let x = monitor.x().unwrap_or(0);
    let y = monitor.y().unwrap_or(0);
    let width = monitor.width().unwrap_or(0);
    let height = monitor.height().unwrap_or(0);
    let scale = monitor.scale_factor().unwrap_or(1.0);
    let image = monitor
        .capture_image()
        .map_err(|e| anyhow!("截屏失败: {e}"))?;

    Ok(MonitorShot { image, x, y, width, height, scale })
}

/// 按物理像素裁剪
pub fn crop(image: &RgbaImage, x: i32, y: i32, w: i32, h: i32) -> Result<RgbaImage> {
    let img_w = image.width() as i32;
    let img_h = image.height() as i32;
    let x = x.clamp(0, img_w.saturating_sub(1));
    let y = y.clamp(0, img_h.saturating_sub(1));
    let w = w.min(img_w - x).max(1);
    let h = h.min(img_h - y).max(1);
    let mut out = RgbaImage::new(w as u32, h as u32);
    for yy in 0..h {
        for xx in 0..w {
            let px = image.get_pixel((x + xx) as u32, (y + yy) as u32);
            out.put_pixel(xx as u32, yy as u32, *px);
        }
    }
    Ok(out)
}

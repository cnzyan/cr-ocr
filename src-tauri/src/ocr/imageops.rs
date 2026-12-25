//! 图像处理基础操作（等价于 RapidOCR 中用到的 cv2 功能子集）。

use image::imageops::FilterType;
use image::{GrayImage, RgbImage};
use crate::ocr::geometry::Pt;

pub fn resize_rgb(img: &RgbImage, w: u32, h: u32) -> RgbImage {
    if w == 0 || h == 0 {
        return RgbImage::new(1, 1);
    }
    if img.width() == w && img.height() == h {
        return img.clone();
    }
    image::imageops::resize(img, w, h, FilterType::Triangle)
}

/// RGB → NCHW float，按 (x/255 - mean) / std 归一化
pub fn to_nchw(img: &RgbImage, mean: f32, std: f32) -> Vec<f32> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut out = vec![0f32; 3 * w * h];
    let raw = img.as_raw();
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            for c in 0..3 {
                out[c * w * h + y * w + x] = ((raw[i + c] as f32) / 255.0 - mean) / std;
            }
        }
    }
    out
}

/// 上下补边（黑色），返回 (新图, 上方补充高度)
pub fn letterbox_vertical(img: &RgbImage, pad: u32) -> (RgbImage, u32) {
    if pad == 0 {
        return (img.clone(), 0);
    }
    let mut out = RgbImage::new(img.width(), img.height() + pad * 2);
    image::imageops::overlay(&mut out, img, 0, pad as i64);
    (out, pad)
}

pub fn rotate180(img: &RgbImage) -> RgbImage {
    image::imageops::rotate180(img)
}

pub fn rotate90(img: &RgbImage) -> RgbImage {
    image::imageops::rotate90(img)
}

pub fn limit_max_side(img: &RgbImage, max_side: u32) -> RgbImage {
    let (w, h) = (img.width(), img.height());
    if w.max(h) <= max_side {
        return img.clone();
    }
    let ratio = max_side as f32 / w.max(h) as f32;
    resize_rgb(img, (w as f32 * ratio).max(1.0) as u32, (h as f32 * ratio).max(1.0) as u32)
}

/// 四点透视裁剪：quad 为原图上的 左上/右上/右下/左下
pub fn warp_quad(img: &RgbImage, quad: &[Pt; 4], out_w: u32, out_h: u32) -> RgbImage {
    let (out_w, out_h) = (out_w.max(1), out_h.max(1));
    let dst = [(0.0, 0.0), (out_w as f32, 0.0), (out_w as f32, out_h as f32), (0.0, out_h as f32)];
    // 求 dst -> src 的单应矩阵
    let h = match homography(&dst, quad) {
        Some(m) => m,
        None => return RgbImage::new(out_w, out_h),
    };

    let src = img.as_raw();
    let (sw, sh) = (img.width() as i32, img.height() as i32);
    let mut out = RgbImage::new(out_w, out_h);
    for y in 0..out_h {
        for x in 0..out_w {
            let dx = x as f32 + 0.5;
            let dy = y as f32 + 0.5;
            let denom = h[6] * dx + h[7] * dy + h[8];
            if denom.abs() < 1e-9 {
                continue;
            }
            let sx = (h[0] * dx + h[1] * dy + h[2]) / denom - 0.5;
            let sy = (h[3] * dx + h[4] * dy + h[5]) / denom - 0.5;
            let px = sample_bilinear(src, sw, sh, sx, sy);
            out.put_pixel(x, y, image::Rgb(px));
        }
    }
    out
}

fn sample_bilinear(src: &[u8], w: i32, h: i32, x: f32, y: f32) -> [u8; 3] {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let idx = |xx: i32, yy: i32| ((yy * w + xx) * 3) as usize;
    let mut out = [0u8; 3];
    for c in 0..3 {
        let p00 = src[idx(x0, y0) + c] as f32;
        let p10 = src[idx(x1, y0) + c] as f32;
        let p01 = src[idx(x0, y1) + c] as f32;
        let p11 = src[idx(x1, y1) + c] as f32;
        let v = p00 * (1.0 - fx) * (1.0 - fy)
            + p10 * fx * (1.0 - fy)
            + p01 * (1.0 - fx) * fy
            + p11 * fx * fy;
        out[c] = v.round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// 由四组对应点 (src -> dst) 求 3x3 单应矩阵（h[8] 归一为 1）
pub fn homography(src: &[Pt; 4], dst: &[Pt; 4]) -> Option<[f32; 9]> {
    let mut a = [[0f64; 9]; 8];
    for i in 0..4 {
        let (x, y) = src[i];
        let (u, v) = dst[i];
        let (x, y, u, v) = (x as f64, y as f64, u as f64, v as f64);
        a[i * 2] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        a[i * 2 + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }
    // 高斯消元
    for col in 0..8 {
        let mut pivot = col;
        for r in col + 1..8 {
            if a[r][col].abs() > a[pivot][col].abs() {
                pivot = r;
            }
        }
        if a[pivot][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, pivot);
        let pv = a[col][col];
        for c in col..9 {
            a[col][c] /= pv;
        }
        for r in 0..8 {
            if r != col && a[r][col].abs() > 0.0 {
                let f = a[r][col];
                for c in col..9 {
                    a[r][c] -= f * a[col][c];
                }
            }
        }
    }
    let mut h = [0f32; 9];
    for i in 0..8 {
        h[i] = a[i][8] as f32;
    }
    h[8] = 1.0;
    Some(h)
}

/// 差值哈希 (dhash) 64 位，用于判断相邻帧是否近似
pub fn dhash64(img: &RgbImage) -> u64 {
    let small = image::imageops::resize(&image::DynamicImage::ImageRgb8(img.clone()).to_luma8(), 9, 8, FilterType::Triangle);
    let mut hash = 0u64;
    for y in 0..8u32 {
        for x in 0..8u32 {
            let a = small.get_pixel(x, y)[0];
            let b = small.get_pixel(x + 1, y)[0];
            if a > b {
                hash |= 1 << (y * 8 + x);
            }
        }
    }
    hash
}

pub fn gray_stddev(img: &RgbImage) -> f32 {
    let g: GrayImage = image::DynamicImage::ImageRgb8(img.clone()).to_luma8();
    let (w, h) = (g.width() as usize, g.height() as usize);
    let n = (w * h) as f32;
    if n == 0.0 {
        return 0.0;
    }
    let sum: f32 = g.as_raw().iter().map(|&v| v as f32).sum();
    let mean = sum / n;
    let var: f32 = g
        .as_raw()
        .iter()
        .map(|&v| {
            let d = v as f32 - mean;
            d * d
        })
        .sum::<f32>()
        / n;
    var.sqrt()
}

pub fn hamming(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homography_identity() {
        let p: [Pt; 4] = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let h = homography(&p, &p).unwrap();
        assert!((h[0] - 1.0).abs() < 1e-5 && (h[4] - 1.0).abs() < 1e-5 && h[8] == 1.0);
    }

    #[test]
    fn dhash_differs() {
        let mut a = RgbImage::new(64, 32);
        let mut b = RgbImage::new(64, 32);
        for (x, _y, p) in a.enumerate_pixels_mut() {
            *p = image::Rgb([if x % 8 == 0 { 255 } else { 0 }, 0, 0]);
        }
        for (x, y, p) in b.enumerate_pixels_mut() {
            *p = image::Rgb([if (y + x) % 4 == 0 { 255 } else { 0 }, 0, 0]);
        }
        assert!(hamming(dhash64(&a), dhash64(&b)) > 0);
    }
}

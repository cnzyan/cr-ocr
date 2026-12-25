//! DB (Differentiable Binarization) 后处理，等价于 RapidOCR 的 `DBPostProcess`。

use crate::ocr::geometry::{
    box_score_fast, get_mini_boxes, offset_convex, order_points_clockwise, polygon_area,
    polygon_perimeter, Pt,
};

#[derive(Clone, Debug)]
pub struct DbParams {
    pub thresh: f32,
    pub box_thresh: f32,
    pub max_candidates: usize,
    pub unclip_ratio: f32,
    pub use_dilation: bool,
    pub min_size: f32,
}

impl Default for DbParams {
    fn default() -> Self {
        Self {
            thresh: 0.3,
            box_thresh: 0.5,
            max_candidates: 1000,
            unclip_ratio: 1.6,
            use_dilation: true,
            min_size: 3.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DetBox {
    pub quad: [Pt; 4],
    pub score: f32,
}

/// `map`: 概率图 (h * w)，行优先；返回值已按 `dest_w`/`dest_h` 缩放并裁剪
pub fn postprocess(
    map: &[f32],
    w: usize,
    h: usize,
    dest_w: usize,
    dest_h: usize,
    p: &DbParams,
) -> Vec<DetBox> {
    if w == 0 || h == 0 || map.len() < w * h {
        return Vec::new();
    }

    let mut mask = vec![0u8; w * h];
    for i in 0..w * h {
        if map[i] > p.thresh {
            mask[i] = 1;
        }
    }
    if p.use_dilation {
        mask = dilate_2x2(&mask, w, h);
    }

    let comps = connected_components(&mask, w, h);
    let mut out = Vec::new();
    for comp in comps.iter().take(p.max_candidates) {
        if comp.len() < 4 {
            continue;
        }
        let pts: Vec<Pt> = comp.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
        let (quad, sside) = get_mini_boxes(&pts);
        if sside < p.min_size {
            continue;
        }
        let score = box_score_fast(map, w, h, &quad);
        if score < p.box_thresh {
            continue;
        }
        let distance = polygon_area(&quad) * p.unclip_ratio / polygon_perimeter(&quad).max(1e-3);
        let expanded = offset_convex(&quad, distance);
        let (unclipped, sside2) = get_mini_boxes(&expanded);
        if sside2 < p.min_size + 2.0 {
            continue;
        }
        let mut scaled = unclipped;
        for pt in scaled.iter_mut() {
            pt.0 = (pt.0 / w as f32 * dest_w as f32).round().clamp(0.0, dest_w as f32);
            pt.1 = (pt.1 / h as f32 * dest_h as f32).round().clamp(0.0, dest_h as f32);
        }
        let ordered = order_points_clockwise(&scaled);
        // 过滤细碎框（RapidOCR filter_tag_det_res）
        let rw = ((ordered[1].0 - ordered[0].0).powi(2) + (ordered[1].1 - ordered[0].1).powi(2)).sqrt();
        let rh = ((ordered[3].0 - ordered[0].0).powi(2) + (ordered[3].1 - ordered[0].1).powi(2)).sqrt();
        if rw <= 3.0 || rh <= 3.0 {
            continue;
        }
        out.push(DetBox { quad: ordered, score });
    }
    out
}

/// cv2.dilate(kernel=ones(2,2))，锚点取左上
fn dilate_2x2(mask: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut v = mask[y * w + x];
            if v == 0 && x + 1 < w {
                v = mask[y * w + x + 1];
            }
            if v == 0 && y + 1 < h {
                v = mask[(y + 1) * w + x];
            }
            if v == 0 && x + 1 < w && y + 1 < h {
                v = mask[(y + 1) * w + x + 1];
            }
            out[y * w + x] = v;
        }
    }
    out
}

/// 8 邻域连通域（对应 cv2.findContours 的连通性）
fn connected_components(mask: &[u8], w: usize, h: usize) -> Vec<Vec<(u32, u32)>> {
    let mut visited = vec![false; w * h];
    let mut comps: Vec<Vec<(u32, u32)>> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();

    for start in 0..w * h {
        if mask[start] == 0 || visited[start] {
            continue;
        }
        visited[start] = true;
        stack.push(start);
        let mut comp = Vec::new();
        while let Some(idx) = stack.pop() {
            let x = idx % w;
            let y = idx / w;
            comp.push((x as u32, y as u32));
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let nidx = ny as usize * w + nx as usize;
                    if mask[nidx] == 1 && !visited[nidx] {
                        visited[nidx] = true;
                        stack.push(nidx);
                    }
                }
            }
        }
        comps.push(comp);
    }
    comps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_single_box() {
        let (w, h) = (100usize, 60usize);
        let mut map = vec![0.0f32; w * h];
        for y in 20..40 {
            for x in 10..80 {
                map[y * w + x] = 0.95;
            }
        }
        let boxes = postprocess(&map, w, h, 200, 120, &DbParams::default());
        assert_eq!(boxes.len(), 1);
        let b = &boxes[0];
        assert!(b.quad[0].0 < 60.0 && b.quad[2].0 > 100.0, "{:?}", b.quad);
        assert!(b.score > 0.6, "score={}", b.score);
    }
}

//! 几何工具：凸包、最小外接矩形、凸多边形外扩、点多边形测试。
//! 对应 RapidOCR 后处理里用到的 cv2.minAreaRect / cv2.boxPoints / pyclipper / cv2.fillPoly。

pub type Pt = (f32, f32);

pub fn dist(a: Pt, b: Pt) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// 四边形排序：返回 左上, 右上, 右下, 左下
pub fn order_points_clockwise(pts: &[Pt]) -> [Pt; 4] {
    let mut min_sum = f32::MAX;
    let mut max_sum = f32::MIN;
    let mut min_diff = f32::MAX;
    let mut max_diff = f32::MIN;
    let (mut tl, mut br, mut tr, mut bl) = (pts[0], pts[0], pts[0], pts[0]);

    for &p in pts {
        let sum = p.0 + p.1;
        let diff = p.0 - p.1;
        if sum < min_sum {
            min_sum = sum;
            tl = p;
        }
        if sum > max_sum {
            max_sum = sum;
            br = p;
        }
        if diff > max_diff {
            max_diff = diff;
            tr = p;
        }
        if diff < min_diff {
            min_diff = diff;
            bl = p;
        }
    }
    [tl, tr, br, bl]
}

pub fn polygon_area(poly: &[Pt]) -> f32 {
    let mut area = 0.0;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        area += a.0 * b.1 - b.0 * a.1;
    }
    area.abs() / 2.0
}

pub fn polygon_perimeter(poly: &[Pt]) -> f32 {
    let mut len = 0.0;
    for i in 0..poly.len() {
        len += dist(poly[i], poly[(i + 1) % poly.len()]);
    }
    len
}

pub fn convex_hull(points: &[Pt]) -> Vec<Pt> {
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
    });
    pts.dedup();
    if pts.len() <= 2 {
        return pts;
    }
    let cross = |o: Pt, a: Pt, b: Pt| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let mut lower: Vec<Pt> = Vec::new();
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<Pt> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// 最小外接矩形（旋转卡壳），返回 (四个角点, 最小边长)
pub fn min_area_rect(points: &[Pt]) -> ([Pt; 4], f32) {
    let hull = convex_hull(points);
    if hull.len() < 3 {
        let (mut minx, mut miny, mut maxx, mut maxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in points {
            minx = minx.min(p.0);
            miny = miny.min(p.1);
            maxx = maxx.max(p.0);
            maxy = maxy.max(p.1);
        }
        let quad = [(minx, miny), (maxx, miny), (maxx, maxy), (minx, maxy)];
        return (quad, (maxx - minx).min(maxy - miny));
    }

    let mut best_area = f32::MAX;
    let mut best: ([Pt; 4], f32) = ([(0.0, 0.0); 4], 0.0);

    for i in 0..hull.len() {
        let a = hull[i];
        let b = hull[(i + 1) % hull.len()];
        let mut ex = b.0 - a.0;
        let mut ey = b.1 - a.1;
        let len = (ex * ex + ey * ey).sqrt();
        if len < 1e-6 {
            continue;
        }
        ex /= len;
        ey /= len;
        let nx = -ey;
        let ny = ex;

        let mut dmin = f32::MAX;
        let mut dmax = f32::MIN;
        let mut nmin = f32::MAX;
        let mut nmax = f32::MIN;
        for p in &hull {
            let d = p.0 * ex + p.1 * ey;
            let n = p.0 * nx + p.1 * ny;
            dmin = dmin.min(d);
            dmax = dmax.max(d);
            nmin = nmin.min(n);
            nmax = nmax.max(n);
        }
        let w = dmax - dmin;
        let h = nmax - nmin;
        let area = w * h;
        if area < best_area {
            best_area = area;
            let corner = |d: f32, n: f32| (ex * d + nx * n, ey * d + ny * n);
            best = (
                [
                    corner(dmin, nmin),
                    corner(dmax, nmin),
                    corner(dmax, nmax),
                    corner(dmin, nmax),
                ],
                w.min(h),
            );
        }
    }
    if best_area == f32::MAX {
        best = ([(0.0, 0.0); 4], 0.0);
    }
    best
}

/// 对应 PaddleOCR 的 get_mini_boxes：把矩形四角按 左上/右上/右下/左下 排序
pub fn get_mini_boxes(points: &[Pt]) -> ([Pt; 4], f32) {
    let (corners, sside) = min_area_rect(points);
    let mut p = corners.to_vec();
    p.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let (i1, i4) = if p[1].1 > p[0].1 { (0, 1) } else { (1, 0) };
    let (i2, i3) = if p[3].1 > p[2].1 { (2, 3) } else { (3, 2) };
    ([p[i1], p[i2], p[i3], p[i4]], sside)
}

/// 凸多边形定距外扩（等价于 pyclipper 的 JT_ROUND 近似）
pub fn offset_convex(poly: &[Pt], distance: f32) -> Vec<Pt> {
    let n = poly.len();
    if n < 3 {
        return poly.to_vec();
    }
    // 保证逆时针（正面积），让外法线方向一致
    let mut pts = poly.to_vec();
    let signed: f32 = (0..n)
        .map(|i| {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            a.0 * b.1 - b.0 * a.1
        })
        .sum::<f32>()
        / 2.0;
    if signed < 0.0 {
        pts.reverse();
    }

    // 每条边向外平移 distance，再求相邻直线的交点
    let mut lines: Vec<((f32, f32), Pt)> = Vec::new(); // (方向, 线上一点)
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        let mut ex = b.0 - a.0;
        let mut ey = b.1 - a.1;
        let len = (ex * ex + ey * ey).sqrt();
        if len < 1e-6 {
            continue;
        }
        ex /= len;
        ey /= len;
        // 逆时针多边形的外法线
        let nx = ey;
        let ny = -ex;
        lines.push(((ex, ey), (a.0 + nx * distance, a.1 + ny * distance)));
    }
    if lines.len() < 3 {
        return poly.to_vec();
    }

    let mut out = Vec::with_capacity(lines.len());
    for i in 0..lines.len() {
        let (d1, p1) = lines[i];
        let (d2, p2) = lines[(i + 1) % lines.len()];
        let denom = d1.0 * d2.1 - d1.1 * d2.0;
        if denom.abs() < 1e-6 {
            out.push(p1);
            continue;
        }
        let t = ((p2.0 - p1.0) * d2.1 - (p2.1 - p1.1) * d2.0) / denom;
        out.push((p1.0 + d1.0 * t, p1.1 + d1.1 * t));
    }
    out
}

/// cv2.fillPoly + cv2.mean 的均值打分
pub fn box_score_fast(map: &[f32], w: usize, h: usize, quad: &[Pt; 4]) -> f32 {
    if w == 0 || h == 0 {
        return 0.0;
    }
    let mut minx = f32::MAX;
    let mut maxx = f32::MIN;
    let mut miny = f32::MAX;
    let mut maxy = f32::MIN;
    for p in quad {
        minx = minx.min(p.0);
        maxx = maxx.max(p.0);
        miny = miny.min(p.1);
        maxy = maxy.max(p.1);
    }
    let xmin = (minx.floor() as i32).clamp(0, w as i32 - 1) as usize;
    let xmax = (maxx.ceil() as i32).clamp(0, w as i32 - 1) as usize;
    let ymin = (miny.floor() as i32).clamp(0, h as i32 - 1) as usize;
    let ymax = (maxy.ceil() as i32).clamp(0, h as i32 - 1) as usize;

    let mut sum = 0.0f64;
    let mut count = 0u64;
    for y in ymin..=ymax {
        for x in xmin..=xmax {
            if point_in_poly((x as f32 + 0.5, y as f32 + 0.5), quad) {
                sum += map[y * w + x] as f64;
                count += 1;
            }
        }
    }
    if count == 0 {
        return 0.0;
    }
    (sum / count as f64) as f32
}

pub fn point_in_poly(p: Pt, poly: &[Pt]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if (yi > p.1) != (yj > p.1) {
            let x = (xj - xi) * (p.1 - yi) / (yj - yi) + xi;
            if p.0 < x {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_axis_aligned() {
        let pts: Vec<Pt> = vec![(10.0, 10.0), (30.0, 12.0), (30.0, 30.0), (10.0, 28.0)];
        let (quad, sside) = min_area_rect(&pts);
        let area = polygon_area(&quad);
        assert!((area - 20.0 * 18.0).abs() < 60.0, "area={area}");
        assert!(sside > 15.0);
    }

    #[test]
    fn offset_grows_rect() {
        let quad: [Pt; 4] = [(0.0, 0.0), (10.0, 0.0), (10.0, 5.0), (0.0, 5.0)];
        let out = offset_convex(&quad, 1.0);
        assert!(polygon_area(&out) > polygon_area(&quad));
    }

    #[test]
    fn clock_order() {
        let quad = order_points_clockwise(&[(10.0, 10.0), (30.0, 10.0), (30.0, 20.0), (10.0, 20.0)]);
        assert!((quad[0].0 - 10.0).abs() < 0.01 && (quad[0].1 - 10.0).abs() < 0.01);
        assert!(quad[2].0 > 20.0 && quad[2].1 > 15.0);
    }
}

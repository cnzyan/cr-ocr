//! 按原图版式还原文本：按行聚类、按列缩进、按行距留白。
//!
//! 目标不是精确排版，而是让「多列」「缩进」「分段」这类结构在纯文本里还能看出来，
//! 便于和「逐行直出」的结果做对比。

use crate::ocr::TextLine;

struct Item {
    x0: f32,
    x1: f32,
    text: String,
}

struct Row {
    x0: f32,
    y0: f32,
    y1: f32,
    items: Vec<Item>,
}

pub fn layout_text(lines: &[TextLine]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    // 缺少坐标（PDF / OFD 文本层）时退化为逐行直出
    if lines.iter().any(|l| l.polygon.len() < 8) {
        return lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
    }

    let mut rows: Vec<Row> = Vec::new();
    for line in lines {
        let (x0, y0, x1, y1) = bbox(&line.polygon);
        let cy = (y0 + y1) / 2.0;
        let h = (y1 - y0).max(1.0);

        // 垂直中心足够接近 → 同一行（兼容轻微倾斜）
        let idx = rows.iter().position(|r| {
            let rh = (r.y1 - r.y0).max(1.0);
            let rcy = (r.y0 + r.y1) / 2.0;
            (cy - rcy).abs() < rh.min(h) * 0.55
        });

        match idx {
            Some(i) => {
                let row = &mut rows[i];
                row.x0 = row.x0.min(x0);
                row.y0 = row.y0.min(y0);
                row.y1 = row.y1.max(y1);
                row.items.push(Item { x0, x1, text: line.text.clone() });
            }
            None => rows.push(Row {
                x0,
                y0,
                y1,
                items: vec![Item { x0, x1, text: line.text.clone() }],
            }),
        }
    }

    rows.sort_by(|a, b| a.y0.partial_cmp(&b.y0).unwrap_or(std::cmp::Ordering::Equal));
    for row in rows.iter_mut() {
        row.items.sort_by(|a, b| a.x0.partial_cmp(&b.x0).unwrap_or(std::cmp::Ordering::Equal));
    }

    // 估算单个字符宽度（取中位数），用于把像素差值折算成空格
    let mut widths: Vec<f32> = Vec::new();
    for row in &rows {
        for item in &row.items {
            let chars = item.text.chars().count().max(1) as f32;
            let w = (item.x1 - item.x0) / chars;
            if w > 1.0 {
                widths.push(w);
            }
        }
    }
    widths.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let char_w = widths.get(widths.len() / 2).copied().unwrap_or(12.0).max(4.0);

    let left = rows.iter().map(|r| r.x0).fold(f32::MAX, f32::min);
    let mut out = String::new();
    let mut prev_y1: Option<f32> = None;
    let mut prev_h = 1.0f32;

    for row in &rows {
        if let Some(y1) = prev_y1 {
            let gap = row.y0 - y1;
            if gap > prev_h * 1.7 {
                out.push('\n');
            }
            if gap > prev_h * 2.8 {
                out.push('\n');
            }
        }

        let indent = ((row.x0 - left) / char_w).round().max(0.0) as usize;
        for _ in 0..indent.min(32) {
            out.push(' ');
        }

        for (i, item) in row.items.iter().enumerate() {
            if i > 0 {
                let gap = (item.x0 - row.items[i - 1].x1).max(0.0);
                let spaces = ((gap / char_w).round() as usize).clamp(1, 6);
                for _ in 0..spaces {
                    out.push(' ');
                }
            }
            out.push_str(&item.text);
        }
        out.push('\n');

        prev_y1 = Some(row.y1);
        prev_h = (row.y1 - row.y0).max(1.0);
    }
    out.trim_end().to_string()
}

fn bbox(polygon: &[f32]) -> (f32, f32, f32, f32) {
    let mut x0 = f32::MAX;
    let mut y0 = f32::MAX;
    let mut x1 = f32::MIN;
    let mut y1 = f32::MIN;
    for pair in polygon.chunks_exact(2) {
        x0 = x0.min(pair[0]);
        y0 = y0.min(pair[1]);
        x1 = x1.max(pair[0]);
        y1 = y1.max(pair[1]);
    }
    (x0, y0, x1, y1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: f32, y: f32, w: f32, h: f32) -> TextLine {
        TextLine {
            text: text.to_string(),
            score: 0.99,
            polygon: vec![x, y, x + w, y, x + w, y + h, x, y + h],
        }
    }

    #[test]
    fn indents_and_groups() {
        let lines = vec![
            line("标题", 100.0, 10.0, 60.0, 20.0),
            line("第一段第一行", 100.0, 40.0, 200.0, 20.0),
            line("第一段第二行", 100.0, 65.0, 200.0, 20.0),
            line("缩进的一行", 160.0, 95.0, 120.0, 20.0),
        ];
        let text = layout_text(&lines);
        assert!(text.lines().count() >= 3, "{text}");
        let indented = text.lines().find(|l| l.contains("缩进")).unwrap();
        assert!(indented.starts_with(' '), "缺少缩进: {indented:?}");
    }

    #[test]
    fn merges_same_row() {
        let lines = vec![
            line("左栏", 10.0, 10.0, 60.0, 20.0),
            line("右栏", 300.0, 11.0, 60.0, 20.0),
            line("下一行", 10.0, 40.0, 80.0, 20.0),
        ];
        let text = layout_text(&lines);
        assert_eq!(text.lines().count(), 2, "{text}");
        let first = text.lines().next().unwrap();
        assert!(first.contains("左栏") && first.contains("右栏"), "{text}");
    }
}

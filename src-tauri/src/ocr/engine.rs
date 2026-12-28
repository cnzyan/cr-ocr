//! RapidOCR 引擎：检测 (DB) + 方向分类 + CTC 识别，全部在本地 ONNX Runtime 上执行。

use std::path::Path;

use anyhow::{anyhow, Context, Result};
use image::RgbImage;
use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;

use crate::ocr::ctc::{vocab_from_metadata, RecVocab};
use crate::ocr::db::{self, DbParams};
use crate::ocr::geometry::{dist, order_points_clockwise, Pt};
use crate::ocr::imageops;

#[derive(Clone, Debug)]
pub struct OcrConfig {
    pub text_score: f32,
    pub use_cls: bool,
    pub det_limit_side_len: u32,
    /// "max"：长边超过限制就缩小（PaddleOCR 默认，大图快很多）；"min"：短边不足则放大（RapidOCR 默认）
    pub det_limit_type: String,
    pub det_box_thresh: f32,
    pub det_unclip_ratio: f32,
    pub max_side_len: u32,
    pub min_height: u32,
    /// 检测是否做多尺度补检（更慢一点，但小字/表格单元格召回更好）
    pub multi_scale_det: bool,
    pub width_height_ratio: f32,
    pub threads: usize,
    /// 是否使用 DirectML（GPU）推理
    pub use_gpu: bool,
    /// DirectML 适配器序号：-1 = 默认适配器
    pub gpu_device: i32,
    /// DirectML.dll 所在目录（GPU 模式需要预先加载）
    pub directml_dir: Option<std::path::PathBuf>,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            text_score: 0.5,
            use_cls: true,
            det_limit_side_len: 1280,
            det_limit_type: "max".to_string(),
            det_box_thresh: 0.5,
            det_unclip_ratio: 1.6,
            max_side_len: 2000,
            min_height: 30,
            multi_scale_det: false,
            width_height_ratio: 8.0,
            threads: 0,
            use_gpu: false,
            gpu_device: -1,
            directml_dir: None,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct TextLine {
    pub text: String,
    pub score: f32,
    /// 左上, 右上, 右下, 左下 的 x/y 共 8 个数
    pub polygon: Vec<f32>,
}

pub struct OcrEngine {
    det: Session,
    rec: Session,
    cls: Option<Session>,
    vocab: RecVocab,
    pub cfg: OcrConfig,
}

/// 全局共享的 ONNX Runtime 环境（动态加载 DLL，只初始化一次）
/// 最近一次识别的统计（检出框数 / 被阈值丢弃的行），供界面诊断使用
pub static LAST_STATS: std::sync::Mutex<Option<(usize, Vec<(String, f32)>)>> =
    std::sync::Mutex::new(None);

/// 最近一次识别的检测统计：检出框数 + 被分数阈值丢弃的候选行
pub fn last_stats() -> Option<(usize, Vec<(String, f32)>)> {
    LAST_STATS.lock().ok().and_then(|g| g.clone())
}

pub fn shared_environment() -> Result<&'static Environment> {
    use std::sync::OnceLock;
    static ENV: OnceLock<Result<&'static Environment, String>> = OnceLock::new();
    let result = ENV.get_or_init(|| {
        let dll = crate::paths::resources_dir().join("onnxruntime.dll");
        let builder = if dll.is_file() {
            ort::init_from(&dll).map_err(|e| format!("加载 onnxruntime.dll 失败: {e}"))?
        } else {
            ort::init()
        };
        let env = builder
            .with_name("cr-ocr")
            .build()
            .map_err(|e| format!("初始化 ONNX Runtime 失败: {e}"))?;
        Ok(Box::leak(Box::new(env)) as &'static Environment)
    });
    result.clone().map_err(|e| anyhow!(e))
}

pub fn create_engine(model_dir: &Path, cfg: OcrConfig) -> Result<OcrEngine> {
    let env = shared_environment()?;

    // 服务器版 det 对小字号单字符（如床位号）容易漏检，而识别才是它的优势，
    // 因此「服务器版」统一使用轻量版 det + 服务器版 rec/cls。
    let det_src = if model_dir.file_name().map(|n| n == "server").unwrap_or(false) {
        let bundled = crate::paths::models_dir().join("mobile").join("det.onnx");
        let sibling = model_dir.parent().map(|p| p.join("mobile").join("det.onnx"));
        match sibling {
            Some(p) if p.is_file() => p,
            _ if bundled.is_file() => bundled,
            _ => model_dir.join("det.onnx"),
        }
    } else {
        model_dir.join("det.onnx")
    };

    let build = |cfg: OcrConfig| -> Result<OcrEngine> {
        OcrEngine::with_paths(
            env,
            det_src.clone(),
            model_dir.join("rec.onnx"),
            model_dir.join("cls.onnx"),
            cfg,
        )
    };

    if cfg.use_gpu {
        match build(cfg.clone()) {
            Ok(engine) => Ok(engine),
            Err(err) => {
                eprintln!("[gpu] DirectML 初始化失败，回退 CPU: {err:#}");
                let mut cpu_cfg = cfg;
                cpu_cfg.use_gpu = false;
                build(cpu_cfg)
            }
        }
    } else {
        build(cfg)
    }
}

impl OcrEngine {
    pub fn new(env: &Environment, model_dir: &Path, cfg: OcrConfig) -> Result<Self> {
        Self::with_paths(
            env,
            model_dir.join("det.onnx"),
            model_dir.join("rec.onnx"),
            model_dir.join("cls.onnx"),
            cfg,
        )
    }

    /// 允许检测 / 识别来自不同目录（例如「轻量检测 + 服务器识别」）
    pub fn with_paths(
        env: &Environment,
        det_path: std::path::PathBuf,
        rec_path: std::path::PathBuf,
        cls_path: std::path::PathBuf,
        cfg: OcrConfig,
    ) -> Result<Self> {
        let model_dir = det_path.parent().map(|p| p.to_path_buf()).unwrap_or_default();

        if !det_path.exists() || !rec_path.exists() {
            return Err(anyhow!(
                "缺少 OCR 模型（det.onnx / rec.onnx）：{} / {}",
                det_path.display(),
                rec_path.display()
            ));
        }

        let threads = if cfg.threads > 0 {
            cfg.threads
        } else {
            std::thread::available_parallelism()
                .map(|n| n.get().clamp(1, 8))
                .unwrap_or(4)
        };

        if cfg.use_gpu {
            preload_directml(cfg.directml_dir.as_deref());
        }

        // 检测（DB 检测头）固定用 CPU：DirectML 的数值差异会让临界小框（表格里的
        // 姓名/单字符）随机消失；识别/方向分类仍走 GPU，速度优势保留。
        let det = build_session(env, &det_path, threads, false, cfg.gpu_device)
            .context("加载检测模型失败")?;
        let rec = build_session(env, &rec_path, threads, cfg.use_gpu, cfg.gpu_device)
            .context("加载识别模型失败")?;
        let cls = if cfg.use_cls && cls_path.exists() {
            Some(
                build_session(env, &cls_path, threads, cfg.use_gpu, cfg.gpu_device)
                    .context("加载方向分类模型失败")?,
            )
        } else {
            None
        };

        let rec_bytes = std::fs::read(&rec_path)?;
        let vocab = vocab_from_metadata(&rec_bytes)
            .ok_or_else(|| anyhow!("识别模型缺少字符表(character)元数据"))?;

        Ok(Self { det, rec, cls, vocab, cfg })
    }

    pub fn vocab_len(&self) -> usize {
        self.vocab.len()
    }

    /// 实际是否使用 GPU 推理（回退 CPU 时为 false）
    pub fn gpu_active(&self) -> bool {
        self.cfg.use_gpu
    }

    /// 对整张图做检测 + 识别，返回按 上→下、左→右 排序的文本行
    pub fn recognize(&mut self, img: &RgbImage) -> Result<Vec<TextLine>> {
        if img.width() < 4 || img.height() < 4 {
            return Ok(Vec::new());
        }

        // 1) 超大图先缩小
        let mut ratio_h = 1.0f32;
        let mut ratio_w = 1.0f32;
        let limited = if img.width().max(img.height()) > self.cfg.max_side_len {
            let l = imageops::limit_max_side(img, self.cfg.max_side_len);
            ratio_h = img.height() as f32 / l.height() as f32;
            ratio_w = img.width() as f32 / l.width() as f32;
            l
        } else {
            img.clone()
        };

        // 2) 细长/过矮的图上下补边，提升检测效果
        let (work, pad_top) = self.maybe_letterbox(&limited);

        let (w, h) = (work.width(), work.height());

        // 3) 检测
        let mut boxes = self.detect(&work)?;
        crate::logln!(
            "[det] 主检测 {}x{}（上限 {}）→ {} 框",
            work.width(),
            work.height(),
            self.cfg.det_limit_side_len,
            boxes.len()
        );
        // 多尺度补检：放大 1.5 倍、且不受 det_limit_side_len 限制再检测一次。
        // DB 检测头对小字（表格里的姓名/单字符）在 1280 下响应不稳定，放大后召回明显更好。
        if self.cfg.multi_scale_det && work.width().min(work.height()) >= 200 {
            let sw = ((work.width() as f32 * 1.5) as u32).max(1);
            let sh = ((work.height() as f32 * 1.5) as u32).max(1);
            let scaled = imageops::resize_rgb(&work, sw, sh);
            let native = sw.max(sh) as f32;
            if let Ok(more) = self.detect_at(&scaled, native) {
                crate::logln!("[det] 补检 {}x{} → {} 框", sw, sh, more.len());
                let mut added = 0usize;
                for quad in more {
                    let mut q = quad;
                    for pt in q.iter_mut() {
                        pt.0 /= 1.5;
                        pt.1 /= 1.5;
                    }
                    if !overlaps_existing(&boxes, &q) {
                        boxes.push(q);
                        added += 1;
                    }
                }
                crate::logln!("[det] 补检新增 {} 框，合并后 {} 框", added, boxes.len());
                sort_boxes(&mut boxes);
            }
        }
        if boxes.is_empty() {
            return Ok(Vec::new());
        }

        // 4) 裁剪文本行
        let mut crops: Vec<RgbImage> = Vec::with_capacity(boxes.len());
        for quad in &boxes {
            crops.push(crop_text_line(&work, quad));
        }

        // 5) 方向分类
        if self.cls.is_some() {
            for crop in crops.iter_mut() {
                if self.is_upside_down(crop)? {
                    *crop = imageops::rotate180(crop);
                }
            }
        }

        // 6) 识别
        if std::env::var_os("CR_OCR_DEBUG").is_some() {
            eprintln!("[dbg] quads={} crops={}", boxes.len(), crops.len());
            for (i, q) in boxes.iter().enumerate().take(6) {
                eprintln!("[dbg] quad{} {:?}", i, q);
            }
        }
        let mut results = self.recognize_crops(&crops)?;

        // 低分补救：表格里的短单元格（姓名/单字）常被 DB 框切掉边缘，
        // 识别出来只剩一两个字、分数被阈值挡掉。这里把框外扩一点重新裁一次再识别，
        // 取两次里分数高的结果。只对低分框做，代价很小。
        let weak: Vec<usize> = results
            .iter()
            .enumerate()
            .filter(|(_, (t, s))| s < &self.cfg.text_score || t.trim().is_empty())
            .map(|(i, _)| i)
            .collect();
        if !weak.is_empty() {
            let mut retry_crops = Vec::with_capacity(weak.len());
            for &i in &weak {
                retry_crops.push(crop_expanded(&work, &boxes[i], 0.15, 0.18));
            }
            if let Ok(retried) = self.recognize_crops(&retry_crops) {
                let mut recovered = 0usize;
                for (k, (text, score)) in retried.into_iter().enumerate() {
                    let i = weak[k];
                    if score > results[i].1 && !text.trim().is_empty() {
                        crate::logln!(
                            "[rec] 补救 {:.1}% -> {:.1}% {:?}",
                            results[i].1 * 100.0,
                            score * 100.0,
                            text
                        );
                        results[i] = (text, score);
                        recovered += 1;
                    }
                }
                if recovered > 0 {
                    crate::logln!("[rec] 低分补救成功 {}/{}", recovered, weak.len());
                }
            }
        }

        if std::env::var_os("CR_OCR_DEBUG").is_some() {
            for r in &results {
                eprintln!("[dbg] rec '{:?}' score={:.3}", r.0, r.1);
            }
        }

        // 7) 坐标还原到原图
        let mut dropped_sink: Vec<(String, f32)> = Vec::new();
        let mut lines = Vec::new();
        for (quad, (text, score)) in boxes.iter().zip(results.into_iter()) {
            if text.trim().is_empty() || score < self.cfg.text_score {
                dropped_sink.push((text.clone(), score));
                crate::logln!(
                    "[rec] 丢弃 {:.1}% {:?}（阈值 {:.2}）",
                    score * 100.0,
                    text,
                    self.cfg.text_score
                );
                continue;
            }
            let mut poly = Vec::with_capacity(8);
            for p in quad {
                let x = (p.0 * ratio_w).clamp(0.0, img.width() as f32);
                let y = ((p.1 - pad_top as f32) * ratio_h).clamp(0.0, img.height() as f32);
                poly.push(x);
                poly.push(y);
            }
            lines.push(TextLine { text, score, polygon: poly });
        }

        if let Ok(mut slot) = LAST_STATS.lock() {
            *slot = Some((boxes.len(), dropped_sink));
        }
        let _ = (w, h);
        Ok(lines)
    }

    fn maybe_letterbox(&self, img: &RgbImage) -> (RgbImage, u32) {
        let (h, w) = (img.height(), img.width());
        if h == 0 || w == 0 {
            return (img.clone(), 0);
        }
        let use_limit_ratio = w as f32 / h as f32 > self.cfg.width_height_ratio;
        if h > self.cfg.min_height && !use_limit_ratio {
            return (img.clone(), 0);
        }
        let new_h = ((w as f32 / self.cfg.width_height_ratio) as u32).max(self.cfg.min_height) * 2;
        let pad = (new_h.saturating_sub(h)) / 2;
        let (padded, top) = imageops::letterbox_vertical(img, pad);
        (padded, top)
    }

    fn detect(&mut self, img: &RgbImage) -> Result<Vec<[Pt; 4]>> {
        let limit = self.cfg.det_limit_side_len as f32;
        self.detect_at(img, limit)
    }

    /// limit 为送进检测网络的长边上限：补检时必须显式放大，
    /// 否则会被 det_limit_side_len 再缩回去，等于没做。
    fn detect_at(&mut self, img: &RgbImage, limit: f32) -> Result<Vec<[Pt; 4]>> {
        let (w, h) = (img.width() as f32, img.height() as f32);
        let ratio = if self.cfg.det_limit_type == "min" {
            // 短边不足则放大
            if w.min(h) < limit {
                if h < w { limit / h } else { limit / w }
            } else {
                1.0
            }
        } else {
            // 长边超限则缩小（与 PaddleOCR 默认一致，显著降低耗时）
            if w.max(h) > limit {
                if h > w { limit / h } else { limit / w }
            } else {
                1.0
            }
        };
        let resize_h = (((h * ratio) / 32.0).round() * 32.0).max(32.0) as u32;
        let resize_w = (((w * ratio) / 32.0).round() * 32.0).max(32.0) as u32;

        let resized = imageops::resize_rgb(img, resize_w, resize_h);
        let data = imageops::to_nchw(&resized, 0.5, 0.5);

        let tensor = Tensor::from_array((
            [1usize, 3, resize_h as usize, resize_w as usize],
            data.into_boxed_slice(),
        ))
        .map_err(ort_err)?;
        let outputs = self.det.run(ort::inputs![tensor]).map_err(ort_err)?;
        let (shape, raw) = outputs[0].try_extract_tensor::<f32>().map_err(ort_err)?;
        let dims: Vec<i64> = shape.iter().copied().collect();
        let out_h = *dims.get(2).unwrap_or(&(resize_h as i64)) as usize;
        let out_w = *dims.get(3).unwrap_or(&(resize_w as i64)) as usize;
        let mut map: Vec<f32> = raw.to_vec();

        // 兼容未内置 sigmoid 的模型
        let maxv = map.iter().cloned().fold(f32::MIN, f32::max);
        let minv = map.iter().cloned().fold(f32::MAX, f32::min);
        if maxv > 1.0001 || minv < -0.0001 {
            for v in map.iter_mut() {
                *v = 1.0 / (1.0 + (-*v).exp());
            }
        }

        let params = DbParams {
            box_thresh: self.cfg.det_box_thresh,
            unclip_ratio: self.cfg.det_unclip_ratio,
            ..DbParams::default()
        };
        let boxes = db::postprocess(&map, out_w, out_h, w as usize, h as usize, &params);
        if std::env::var_os("CR_OCR_DEBUG").is_some() {
            eprintln!(
                "[dbg] det input {}x{} -> out {}x{} map[{:.3},{:.3}] boxes={}",
                resize_w, resize_h, out_w, out_h, minv, maxv, boxes.len()
            );
        }
        let mut quads: Vec<[Pt; 4]> = boxes.into_iter().map(|b| b.quad).collect();
        sort_boxes(&mut quads);
        Ok(quads)
    }

    fn is_upside_down(&mut self, crop: &RgbImage) -> Result<bool> {
        let Some(cls) = self.cls.as_mut() else {
            return Ok(false);
        };
        let (h, w) = (crop.height().max(1), crop.width().max(1));
        let ratio = w as f32 / h as f32;
        let img_w = 192u32;
        let resized_w = ((48.0 * ratio).ceil() as u32).min(img_w).max(1);
        let resized = imageops::resize_rgb(crop, resized_w, 48);

        let mut data = vec![0f32; 3 * 48 * img_w as usize];
        let raw = resized.as_raw();
        for y in 0..48usize {
            for x in 0..resized_w as usize {
                let i = (y * resized_w as usize + x) * 3;
                for c in 0..3 {
                    data[c * 48 * img_w as usize + y * img_w as usize + x] =
                        (raw[i + c] as f32 / 255.0 - 0.5) / 0.5;
                }
            }
        }
        let tensor = Tensor::from_array(([1usize, 3, 48, img_w as usize], data.into_boxed_slice()))
            .map_err(ort_err)?;
        let outputs = cls.run(ort::inputs![tensor]).map_err(ort_err)?;
        let (_, probs) = outputs[0].try_extract_tensor::<f32>().map_err(ort_err)?;
        if probs.len() < 2 {
            return Ok(false);
        }
        // label_list = ["0", "180"]
        Ok(probs[1] > 0.9 && probs[1] > probs[0])
    }

    fn recognize_crops(&mut self, crops: &[RgbImage]) -> Result<Vec<(String, f32)>> {
        const BATCH: usize = 6;
        const REC_H: u32 = 48;
        let mut out: Vec<(String, f32)> = vec![(String::new(), 0.0); crops.len()];

        // 按宽高比排序可提升批处理效率
        let mut indices: Vec<usize> = (0..crops.len()).collect();
        indices.sort_by(|&a, &b| {
            let ra = crops[a].width() as f32 / crops[a].height().max(1) as f32;
            let rb = crops[b].width() as f32 / crops[b].height().max(1) as f32;
            ra.partial_cmp(&rb).unwrap_or(std::cmp::Ordering::Equal)
        });

        for chunk in indices.chunks(BATCH) {
            let mut max_wh_ratio = 320.0f32 / REC_H as f32;
            for &i in chunk {
                let c = &crops[i];
                max_wh_ratio = max_wh_ratio.max(c.width() as f32 / c.height().max(1) as f32);
            }
            let img_w = (REC_H as f32 * max_wh_ratio).ceil() as usize;
            let img_w = img_w.max(REC_H as usize);

            let mut batch = vec![0f32; chunk.len() * 3 * REC_H as usize * img_w];
            for (bi, &i) in chunk.iter().enumerate() {
                let c = &crops[i];
                let ratio = c.width() as f32 / c.height().max(1) as f32;
                let resized_w = (((REC_H as f32 * ratio).ceil() as u32).min(img_w as u32)).max(1);
                let resized = imageops::resize_rgb(c, resized_w, REC_H);
                let raw = resized.as_raw();
                let offset = bi * 3 * REC_H as usize * img_w;
                for y in 0..REC_H as usize {
                    for x in 0..resized_w as usize {
                        let src = (y * resized_w as usize + x) * 3;
                        for ch in 0..3 {
                            batch[offset + ch * REC_H as usize * img_w + y * img_w + x] =
                                (raw[src + ch] as f32 / 255.0 - 0.5) / 0.5;
                        }
                    }
                }
            }

            let tensor = Tensor::from_array((
                [chunk.len(), 3, REC_H as usize, img_w],
                batch.into_boxed_slice(),
            ))
            .map_err(ort_err)?;
            let outputs = self.rec.run(ort::inputs![tensor]).map_err(ort_err)?;
            let (shape, logits) = outputs[0].try_extract_tensor::<f32>().map_err(ort_err)?;
            let dims: Vec<i64> = shape.iter().copied().collect();
            let steps = *dims.get(1).unwrap_or(&0) as usize;
            let classes = *dims.get(2).unwrap_or(&0) as usize;
            let expected_classes = self.vocab.len().max(1);
            let classes = if classes == 0 { expected_classes } else { classes };

            for (bi, &i) in chunk.iter().enumerate() {
                let start = bi * steps * classes;
                let end = (start + steps * classes).min(logits.len());
                let slice = &logits[start..end];
                let actual_steps = if classes == 0 { 0 } else { slice.len() / classes };
                out[i] = self.vocab.decode(slice, actual_steps, classes);
            }
        }
        Ok(out)
    }
}

/// 与已有框中心点接近即视为重复
fn overlaps_existing(existing: &[[Pt; 4]], cand: &[Pt; 4]) -> bool {
    let cx = (cand[0].0 + cand[2].0) / 2.0;
    let cy = (cand[0].1 + cand[2].1) / 2.0;
    existing.iter().any(|q| {
        let ex = (q[0].0 + q[2].0) / 2.0;
        let ey = (q[0].1 + q[2].1) / 2.0;
        let w = (q[1].0 - q[0].0).abs().max(cand[1].0 - cand[0].0).max(8.0);
        let h = (q[3].1 - q[0].1).abs().max(cand[3].1 - cand[0].1).max(8.0);
        (cx - ex).abs() < w * 0.5 && (cy - ey).abs() < h * 0.5
    })
}

fn ort_err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("ONNX Runtime 错误: {e}")
}

fn build_session(
    env: &Environment,
    path: &Path,
    threads: usize,
    gpu: bool,
    gpu_device: i32,
) -> Result<Session> {
    let mut builder = Session::builder(env).map_err(ort_err)?;
    if gpu {
        // DirectML 下关闭内存复用模式，可缓解长时间运行的内存/显存累积
        builder = builder.with_memory_pattern(false).map_err(ort_err)?;
        let ep = if gpu_device >= 0 {
            ort::ep::DirectML::default().with_device_id(gpu_device).build()
        } else {
            ort::ep::DirectML::default().build()
        };
        builder = builder.with_execution_providers([ep]).map_err(ort_err)?;
    }
    let builder = builder
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(ort_err)?;
    let mut builder = builder.with_intra_threads(threads).map_err(ort_err)?;
    let session = builder.commit_from_file(path).map_err(ort_err)?;
    Ok(session)
}

/// ORT 的 DirectML EP 会按文件名 LoadLibrary("DirectML.dll")，
/// 这里先按完整路径加载一次，让后续加载命中已加载模块（数据目录可能不在搜索路径里）。
#[cfg(windows)]
fn preload_directml(dir: Option<&Path>) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(path: *const u16) -> *mut core::ffi::c_void;
    }

    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(dir) = dir {
        candidates.push(dir.join("DirectML.dll"));
    }
    candidates.push(crate::paths::resources_dir().join("DirectML.dll"));

    for candidate in candidates {
        if !candidate.is_file() {
            continue;
        }
        let wide: Vec<u16> = OsStr::new(&candidate)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
        if !handle.is_null() {
            return;
        }
    }
}

#[cfg(not(windows))]
fn preload_directml(_dir: Option<&Path>) {}

/// RapidOCR 的 sorted_boxes：先按 y 再按 x，允许 10px 内的行内微调
fn sort_boxes(boxes: &mut Vec<[Pt; 4]>) {
    boxes.sort_by(|a, b| {
        a[0].1
            .partial_cmp(&b[0].1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a[0].0.partial_cmp(&b[0].0).unwrap_or(std::cmp::Ordering::Equal))
    });
    let n = boxes.len();
    for i in 0..n.saturating_sub(1) {
        let mut j = i as i32;
        while j >= 0 {
            let ju = j as usize;
            if (boxes[ju + 1][0].1 - boxes[ju][0].1).abs() < 10.0
                && boxes[ju + 1][0].0 < boxes[ju][0].0
            {
                boxes.swap(ju, ju + 1);
                j -= 1;
            } else {
                break;
            }
        }
    }
}

/// 把框按比例外扩后矩形裁剪（低分补救用：把被切掉的字边补回来）
fn crop_expanded(img: &RgbImage, quad: &[Pt; 4], dx: f32, dy: f32) -> RgbImage {
    let mut x0 = f32::MAX;
    let mut y0 = f32::MAX;
    let mut x1 = f32::MIN;
    let mut y1 = f32::MIN;
    for p in quad {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    let w = (x1 - x0).max(1.0);
    let h = (y1 - y0).max(1.0);
    let ex = (w * dx).max(2.0);
    let ey = (h * dy).max(2.0);
    let cx0 = (x0 - ex).max(0.0) as u32;
    let cy0 = (y0 - ey).max(0.0) as u32;
    let cx1 = ((x1 + ex).min(img.width() as f32)) as u32;
    let cy1 = ((y1 + ey).min(img.height() as f32)) as u32;
    let cw = cx1.saturating_sub(cx0).max(1);
    let ch = cy1.saturating_sub(cy0).max(1);
    image::imageops::crop_imm(img, cx0, cy0, cw, ch).to_image()
}

/// 对应 get_rotate_crop_image：透视裁剪，竖排文本旋转 90°
fn crop_text_line(img: &RgbImage, quad: &[Pt; 4]) -> RgbImage {
    let ordered = order_points_clockwise(quad);
    let w = dist(ordered[0], ordered[1]).max(dist(ordered[2], ordered[3]));
    let h = dist(ordered[0], ordered[3]).max(dist(ordered[1], ordered[2]));
    let cw = w.round().max(1.0) as u32;
    let ch = h.round().max(1.0) as u32;
    let crop = imageops::warp_quad(img, &ordered, cw, ch);
    if crop.height() as f32 / crop.width().max(1) as f32 >= 1.5 {
        imageops::rotate90(&crop)
    } else {
        crop
    }
}

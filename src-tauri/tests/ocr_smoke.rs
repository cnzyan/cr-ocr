//! 端到端冒烟测试：真实加载 ONNX 模型对样例图片做 OCR。
//! 运行：cargo test --test ocr_smoke -- --nocapture

use std::path::PathBuf;

fn resources_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources")
}

#[test]
fn recognizes_sample_image() {
    let res = resources_dir();
    if !res.join("models/mobile/rec.onnx").is_file() || !res.join("onnxruntime.dll").is_file() {
        eprintln!("跳过：resources 目录缺少模型或 onnxruntime.dll");
        return;
    }
    cr_ocr_lib::paths::init(res);

    let mut engine = cr_ocr_lib::ocr::create_engine(
        &cr_ocr_lib::paths::models_dir().join("mobile"),
        cr_ocr_lib::ocr::OcrConfig::default(),
    )
    .expect("引擎初始化失败");

    let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/assets/sample.png");
    let img = image::open(&sample).expect("读取样例图片失败").to_rgb8();
    let lines = engine.recognize(&img).expect("OCR 失败");

    for line in &lines {
        println!("{:>5.1}%  {}", line.score * 100.0, line.text);
    }

    assert!(lines.len() >= 4, "识别到的行数太少: {}", lines.len());
    let joined = lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("|");
    assert!(joined.contains("OCR"), "未识别到关键内容: {joined}");
    assert!(joined.contains("2026"), "数字识别异常: {joined}");
    assert!(lines[0].text.contains("本地") || lines[0].text.contains("离线"), "首行排序异常: {joined}");
    assert!(!lines[0].polygon.is_empty() && lines[0].polygon.len() == 8);
    println!("---- 逐行直出 ----\n{}", joined.replace('|', "\n"));
    println!("---- 版式还原 ----\n{}", cr_ocr_lib::ocr::layout::layout_text(&lines));
}

#[test]
fn recognizes_with_server_models() {
    // 服务器版模型由应用内下载，路径在用户数据目录
    let Some(appdata) = std::env::var_os("APPDATA") else { return };
    let dir = PathBuf::from(appdata).join("com.crocr.app").join("models").join("server");
    if !dir.join("det.onnx").is_file() || !dir.join("rec.onnx").is_file() {
        eprintln!("跳过：未下载服务器版模型");
        return;
    }
    cr_ocr_lib::paths::init(resources_dir());

    let started = std::time::Instant::now();
    let mut engine = cr_ocr_lib::ocr::create_engine(&dir, cr_ocr_lib::ocr::OcrConfig::default())
        .expect("服务器版模型加载失败");
    let load = started.elapsed();

    let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/assets/sample.png");
    let img = image::open(&sample).expect("读取样例图片失败").to_rgb8();
    let t0 = std::time::Instant::now();
    let lines = engine.recognize(&img).expect("OCR 失败");

    for line in &lines {
        println!("{:>5.1}%  {}", line.score * 100.0, line.text);
    }
    println!("模型加载 {:?}，识别 {:?}，共 {} 行", load, t0.elapsed(), lines.len());

    let joined = lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("|");
    assert!(lines.len() >= 4, "行数太少: {joined}");
    assert!(joined.contains("OCR"), "内容异常: {joined}");
}

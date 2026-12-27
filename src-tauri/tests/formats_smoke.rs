//! PDF / OFD 适配层的端到端测试。
//! 运行：cargo test --test formats_smoke -- --nocapture

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use cr_ocr_lib::formats::{self, RunCtx};
use cr_ocr_lib::model::Settings;

fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/assets")
}

fn setup() -> Option<cr_ocr_lib::ocr::OcrEngine> {
    let res = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources");
    if !res.join("models/mobile/rec.onnx").is_file() || !res.join("onnxruntime.dll").is_file() {
        eprintln!("跳过：缺少模型或 onnxruntime.dll");
        return None;
    }
    cr_ocr_lib::paths::init(res);
    Some(cr_ocr_lib::ocr::create_engine(&cr_ocr_lib::paths::models_dir().join("mobile"), Default::default()).expect("引擎初始化失败"))
}

#[test]
fn pdf_page_ocr() {
    let Some(mut engine) = setup() else { return };
    let mut settings = Settings::default();
    settings.pdf_dpi = 150;

    let cancel = Arc::new(AtomicBool::new(false));
    let mut ctx = RunCtx::new(&mut engine, &settings, cancel, Box::new(|_, _| {}));
    let result = formats::pdf::run(&mut ctx, &assets().join("sample.pdf")).expect("PDF 识别失败");

    println!("{}", result.text);
    assert_eq!(result.total_units, 1);
    assert!(result.text.contains("OCR"), "PDF 文本异常: {}", result.text);
}

#[test]
fn ofd_text_extraction() {
    let Some(mut engine) = setup() else { return };
    let settings = Settings::default();

    let cancel = Arc::new(AtomicBool::new(false));
    let mut ctx = RunCtx::new(&mut engine, &settings, cancel, Box::new(|_, _| {}));
    let result = formats::ofd::run(&mut ctx, &assets().join("sample.ofd")).expect("OFD 解析失败");

    println!("{}", result.text);
    assert_eq!(result.total_units, 1);
    assert!(result.text.contains("OFD-2026-1225"), "OFD 文本异常: {}", result.text);
}

fn run_doc(engine: &mut cr_ocr_lib::ocr::OcrEngine, name: &str) -> cr_ocr_lib::model::TaskResult {
    let settings = Settings::default();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut ctx = RunCtx::new(engine, &settings, cancel, Box::new(|_, _| {}));
    formats::docs::run(&mut ctx, &assets().join(name)).unwrap_or_else(|e| panic!("{name} 识别失败: {e:#}"))
}

#[test]
fn epub_text() {
    let Some(mut engine) = setup() else { return };
    let result = run_doc(&mut engine, "sample.epub");
    println!("{}", result.text);
    assert!(result.text.contains("EPUB"), "{}", result.text);
    assert!(result.text.contains("2026"), "{}", result.text);
}

#[test]
fn fb2_text() {
    let Some(mut engine) = setup() else { return };
    let result = run_doc(&mut engine, "sample.fb2");
    println!("{}", result.text);
    assert!(result.text.contains("FB2-2026-1225"), "{}", result.text);
}

#[test]
fn xps_text() {
    let Some(mut engine) = setup() else { return };
    let result = run_doc(&mut engine, "sample.xps");
    println!("{}", result.text);
    assert!(result.text.contains("XPS-2026"), "{}", result.text);
}

#[test]
fn cbz_pages_ocr() {
    let Some(mut engine) = setup() else { return };
    let result = run_doc(&mut engine, "sample.cbz");
    println!("{}", result.text);
    assert_eq!(result.total_units, 2);
    assert!(result.text.contains("OCR"), "{}", result.text);
}

#[test]
fn ps_render_and_ocr() {
    let Some(mut engine) = setup() else { return };
    if cr_ocr_lib::formats::docs::find_ghostscript("").is_none() {
        eprintln!("跳过：未安装 Ghostscript");
        return;
    }
    let result = run_doc(&mut engine, "sample.ps");
    println!("{}", result.text);
    assert!(result.text.contains("PS"), "PS 文本异常: {}", result.text);
}

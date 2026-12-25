//! 运行时路径解析：资源目录（模型、pdfium）。

use std::path::PathBuf;
use std::sync::OnceLock;

static RESOURCES: OnceLock<PathBuf> = OnceLock::new();

pub fn init(resources: PathBuf) {
    let _ = RESOURCES.set(resources);
}

pub fn resources_dir() -> PathBuf {
    RESOURCES
        .get()
        .cloned()
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources"))
}

pub fn models_dir() -> PathBuf {
    resources_dir().join("models")
}

/// 所有可用模型目录（内置 + 用户下载目录）
pub fn model_roots(data_dir: &std::path::Path) -> Vec<PathBuf> {
    vec![models_dir(), data_dir.join("models")]
}

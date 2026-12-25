//! OCR 引擎模块（RapidOCR 算法在 Rust 上的实现）。

pub mod ctc;
pub mod db;
pub mod engine;
pub mod geometry;
pub mod layout;
pub mod imageops;

pub use engine::{create_engine, shared_environment, OcrConfig, OcrEngine, TextLine};

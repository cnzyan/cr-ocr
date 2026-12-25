//! 条码 / 二维码识别（rxing，ZXing 的 Rust 移植）。
//!
//! 支持：QR、Aztec、DataMatrix、PDF417、Code39/93/128、Codabar、ITF、
//! EAN-8/13、UPC-A/E、DataBar(RSS-14)、DataBar Expanded。
//! 说明：Micro QR 与 MaxiCode 目前无解码实现（ZXing Java 亦不支持读取）。

use image::RgbImage;
use rxing::multi::{GenericMultipleBarcodeReader, MultipleBarcodeReader};
use rxing::{
    BarcodeFormat, BinaryBitmap, DecodeHintValue, DecodeHints, MultiFormatReader,
    RGBLuminanceSource,
};
use rxing::common::HybridBinarizer;
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BarcodeHit {
    pub format: String,
    pub text: String,
    /// 命中位置（8 个数：左上/右上/右下/左下），无坐标时为空
    pub polygon: Vec<f32>,
}

pub fn scan(img: &RgbImage) -> Vec<BarcodeHit> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w < 16 || h < 16 {
        return Vec::new();
    }

    // 转成 0x00RRGGBB 像素数组（rxing 的亮度源）
    let mut pixels: Vec<u32> = Vec::with_capacity(w * h);
    for px in img.pixels() {
        pixels.push(((px[0] as u32) << 16) | ((px[1] as u32) << 8) | (px[2] as u32));
    }
    let Ok(source) = RGBLuminanceSource::new_with_width_height_pixels(w, h, &pixels) else {
        return Vec::new();
    };

    let mut hints = DecodeHints::default().with(DecodeHintValue::TryHarder(true));
    hints.TryHarder = Some(true);

    let mut hits: Vec<BarcodeHit> = Vec::new();

    // 先尝试多码（一图多码的截屏很常见）
    {
        let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(source.clone()));
        let mut reader = MultiFormatReader::default();
        reader.set_hints(&hints);
        let mut multi = GenericMultipleBarcodeReader::new(reader);
        if let Ok(results) = multi.decode_multiple(&mut bitmap) {
            for r in results {
                push(&mut hits, r);
            }
        }
    }

    // 兜底：整体单码解码（对倾斜/大尺寸更稳）
    if hits.is_empty() {
        let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(source));
        let mut reader = MultiFormatReader::default();
        reader.set_hints(&hints);
        if let Ok(r) = reader.decode_with_state(&mut bitmap) {
            push(&mut hits, r);
        }
    }

    // 去重（同一内容同一格式）
    hits.sort_by(|a, b| a.format.cmp(&b.format).then(a.text.cmp(&b.text)));
    hits.dedup_by(|a, b| a.format == b.format && a.text == b.text);
    hits
}

fn push(out: &mut Vec<BarcodeHit>, result: rxing::RXingResult) {
    let text = result.getText().to_string();
    if text.is_empty() {
        return;
    }
    let format = format_name(result.getBarcodeFormat());
    let polygon = result
        .getRXingResultPoints()
        .iter()
        .map(|p| (p.x, p.y))
        .collect::<Vec<_>>();
    let polygon = if polygon.len() >= 2 {
        let xs: Vec<f32> = polygon.iter().map(|p| p.0).collect();
        let ys: Vec<f32> = polygon.iter().map(|p| p.1).collect();
        let (x0, x1) = (xs.iter().cloned().fold(f32::MAX, f32::min), xs.iter().cloned().fold(f32::MIN, f32::max));
        let (y0, y1) = (ys.iter().cloned().fold(f32::MAX, f32::min), ys.iter().cloned().fold(f32::MIN, f32::max));
        vec![x0, y0, x1, y0, x1, y1, x0, y1]
    } else {
        Vec::new()
    };
    out.push(BarcodeHit { format, text, polygon });
}

fn format_name(format: &BarcodeFormat) -> String {
    let name = match format {
        BarcodeFormat::QR_CODE => "QRCode",
        BarcodeFormat::MICRO_QR_CODE => "MicroQRCode",
        BarcodeFormat::AZTEC => "Aztec",
        BarcodeFormat::DATA_MATRIX => "DataMatrix",
        BarcodeFormat::PDF_417 => "PDF417",
        BarcodeFormat::CODE_39 => "Code39",
        BarcodeFormat::CODE_93 => "Code93",
        BarcodeFormat::CODE_128 => "Code128",
        BarcodeFormat::CODABAR => "Codabar",
        BarcodeFormat::ITF => "ITF",
        BarcodeFormat::EAN_8 => "EAN8",
        BarcodeFormat::EAN_13 => "EAN13",
        BarcodeFormat::UPC_A => "UPCA",
        BarcodeFormat::UPC_E => "UPCE",
        BarcodeFormat::RSS_14 => "DataBar",
        BarcodeFormat::RSS_EXPANDED => "DataBarExpanded",
        BarcodeFormat::MAXICODE => "MaxiCode",
        _ => "Unknown",
    };
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    /// 生成一个纯 QR 码位图（手工绘制对齐图案太麻烦，这里用 rxing 的写码器生成）
    fn qr_image(text: &str) -> Option<RgbImage> {
        use rxing::qrcode::QRCodeWriter;
        use rxing::Writer;
        let matrix = QRCodeWriter::default()
            .encode(text, &BarcodeFormat::QR_CODE, 240, 240)
            .ok()?;
        let (w, h) = (matrix.getWidth(), matrix.getHeight());
        let mut img = RgbImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                if matrix.get(x, y) {
                    img.put_pixel(x, y, Rgb([0, 0, 0]));
                } else {
                    img.put_pixel(x, y, Rgb([255, 255, 255]));
                }
            }
        }
        Some(img)
    }

    #[test]
    fn decodes_qr() {
        let Some(img) = qr_image("https://example.com/crocr") else {
            eprintln!("跳过：写码器不可用");
            return;
        };
        let hits = scan(&img);
        assert!(!hits.is_empty(), "未识别到二维码");
        assert_eq!(hits[0].format, "QRCode");
        assert_eq!(hits[0].text, "https://example.com/crocr");
    }
}

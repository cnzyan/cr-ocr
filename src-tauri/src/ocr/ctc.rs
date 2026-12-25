//! CTC 贪心解码 + ONNX 模型元数据（字符表）解析。

use std::collections::HashMap;

/// 字符表：索引 0 为 blank，末位为空格（与 RapidOCR 的 CTCLabelDecode 一致）
#[derive(Clone, Debug)]
pub struct RecVocab {
    chars: Vec<String>,
}

impl RecVocab {
    pub fn new(mut chars: Vec<String>) -> Self {
        chars.push(" ".to_string());
        chars.insert(0, "blank".to_string());
        Self { chars }
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    fn lookup(&self, idx: usize) -> Option<&str> {
        match self.chars.get(idx) {
            Some(s) if idx != 0 => Some(s.as_str()),
            _ => None,
        }
    }

    /// `logits`: [steps, classes]，softmax 之后的概率
    pub fn decode(&self, logits: &[f32], steps: usize, classes: usize) -> (String, f32) {
        if steps == 0 || classes == 0 {
            return (String::new(), 0.0);
        }
        let mut text = String::new();
        let mut confs: Vec<f32> = Vec::new();
        let mut prev = usize::MAX;

        for t in 0..steps {
            let base = t * classes;
            if base + classes > logits.len() {
                break;
            }
            let mut best = 0usize;
            let mut best_p = f32::MIN;
            for c in 0..classes {
                let v = logits[base + c];
                if v > best_p {
                    best_p = v;
                    best = c;
                }
            }
            if best != prev {
                if let Some(ch) = self.lookup(best) {
                    text.push_str(ch);
                    confs.push(best_p);
                }
            }
            prev = best;
        }

        if confs.is_empty() {
            return (String::new(), 0.0);
        }
        let mean = confs.iter().sum::<f32>() / confs.len() as f32;
        (text, mean.clamp(0.0, 1.0))
    }
}

/// 读取 ONNX 模型的 metadata_props，取其中的字符表（换行分隔）
pub fn parse_onnx_metadata(bytes: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(key) = read_varint(bytes, &mut i) else { break };
        let field = (key >> 3) as u32;
        let wire = (key & 0x7) as u8;
        match wire {
            0 => {
                if read_varint(bytes, &mut i).is_none() {
                    break;
                }
            }
            1 => i = i.saturating_add(8),
            5 => i = i.saturating_add(4),
            2 => {
                let Some(len) = read_varint(bytes, &mut i) else { break };
                let len = len as usize;
                if i + len > bytes.len() {
                    break;
                }
                if field == 14 {
                    let mut k = String::new();
                    let mut v = String::new();
                    let mut j = i;
                    let end = i + len;
                    while j < end {
                        let Some(sub) = read_varint(bytes, &mut j) else { break };
                        let sf = (sub >> 3) as u32;
                        let sw = (sub & 0x7) as u8;
                        if sw != 2 {
                            break;
                        }
                        let Some(slen) = read_varint(bytes, &mut j) else { break };
                        let slen = slen as usize;
                        if j + slen > end {
                            break;
                        }
                        let s = String::from_utf8_lossy(&bytes[j..j + slen]).to_string();
                        j += slen;
                        match sf {
                            1 => k = s,
                            2 => v = s,
                            _ => {}
                        }
                    }
                    if !k.is_empty() {
                        map.insert(k, v);
                    }
                }
                i += len;
            }
            _ => break,
        }
    }
    map
}

fn read_varint(buf: &[u8], i: &mut usize) -> Option<u64> {
    let mut result = 0u64;
    let mut shift = 0;
    while *i < buf.len() {
        let b = buf[*i];
        *i += 1;
        result |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Some(result);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
    None
}

pub fn vocab_from_metadata(bytes: &[u8]) -> Option<RecVocab> {
    let meta = parse_onnx_metadata(bytes);
    let raw = meta.get("character")?;
    let chars: Vec<String> = raw
        .split('\n')
        .map(|s| s.trim_end_matches('\r'))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    if chars.len() < 10 {
        return None;
    }
    Some(RecVocab::new(chars))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_greedy() {
        let v = RecVocab::new(vec!["a".into(), "b".into()]);
        // classes = 4: blank, a, b, space
        assert_eq!(v.len(), 4);
        let mut logits = vec![0f32; 4 * 4];
        let seq = [1usize, 1, 0, 2];
        for (t, &c) in seq.iter().enumerate() {
            for k in 0..4 {
                logits[t * 4 + k] = if k == c { 0.9 } else { 0.033 };
            }
        }
        let (text, score) = v.decode(&logits, 4, 4);
        assert_eq!(text, "ab");
        assert!(score > 0.8);
    }
}

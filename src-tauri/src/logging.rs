//! 极简文件日志：便于用户在无控制台的发布版里反馈问题。

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());

/// 单文件上限 512KB，保留一个备份，日志总量 ≤ 1MB
const MAX_FILE: u64 = 512 * 1024;

pub fn init(data_dir: &std::path::Path) {
    let path = data_dir.join("crocr.log");
    let _ = LOG_PATH.set(path.clone());
    rotate_if_needed(&path);
    log("==== CrOCR 启动 ====");
}

/// 超过 512KB 时把 crocr.log 改名为 crocr.log.1（覆盖旧备份），保证总量不超过 1MB
fn rotate_if_needed(path: &std::path::Path) {
    let Ok(meta) = std::fs::metadata(path) else { return };
    if meta.len() < MAX_FILE {
        return;
    }
    let backup = path.with_extension("log.1");
    let _ = std::fs::remove_file(&backup);
    let _ = std::fs::rename(path, &backup);
}

pub fn log(msg: &str) {
    let Some(path) = LOG_PATH.get() else {
        eprintln!("{msg}");
        return;
    };
    let _guard = LOCK.lock();
    rotate_if_needed(path);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let (h, m, s) = local_hms();
        let _ = writeln!(f, "[{h:02}:{m:02}:{s:02}] {msg}");
    }
}

/// 本地时间（时分秒）；Windows 下取系统本地时间，避免日志是 UTC
fn local_hms() -> (u32, u32, u32) {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetLocalTime(t: *mut SystemTime);
        }
        let mut st = SystemTime {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        };
        unsafe { GetLocalTime(&mut st) };
        return (st.hour as u32 % 24, st.minute as u32, st.second as u32);
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        ((secs / 3600) as u32 % 24, (secs / 60) as u32 % 60, secs as u32 % 60)
    }
}

#[macro_export]
macro_rules! logln {
    ($($arg:tt)*) => {
        $crate::logging::log(&format!($($arg)*))
    };
}

/// 读取日志末尾 n 行（供界面「导出日志」使用）
pub fn tail(n: usize) -> Vec<String> {
    let Some(path) = LOG_PATH.get() else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(n);
    all[start..].iter().map(|s| s.to_string()).collect()
}

//! 极简文件日志：便于用户在无控制台的发布版里反馈问题。

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());

pub fn init(data_dir: &std::path::Path) {
    let path = data_dir.join("crocr.log");
    let _ = LOG_PATH.set(path.clone());
    // 超过 2MB 先截断
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 2 * 1024 * 1024 {
            let _ = std::fs::write(&path, b"");
        }
    }
    log("==== CrOCR 启动 ====");
}

pub fn log(msg: &str) {
    let Some(path) = LOG_PATH.get() else {
        eprintln!("{msg}");
        return;
    };
    let _guard = LOCK.lock();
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

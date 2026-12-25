//! 下载工具：源测速择优 + curl/PowerShell 双后端下载（含断点续传）。
//!
//! Windows 10 1803+ 自带 curl.exe，优先用它（支持 `-C -` 续传）；
//! 若系统没有 curl，则退回系统自带的 PowerShell（`Invoke-WebRequest`，整包重下），
//! 保证在干净系统上「一键下载」仍然可用。

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{anyhow, Result};

#[derive(Clone, Debug)]
pub struct Ranked {
    pub url: String,
    /// 实测速度（字节/秒），探测失败为 0
    pub speed: f64,
    /// 首字节时间（秒）
    pub ttfb: f64,
    pub ok: bool,
}

fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// 创建一个隐藏窗口的子进程（GUI 程序调用控制台程序时必须这样做，否则会闪黑框）
pub fn quiet_command<S: AsRef<std::ffi::OsStr>>(program: S) -> Command {
    let mut cmd = Command::new(program);
    hidden(&mut cmd);
    cmd
}

fn curl_cmd() -> Command {
    let mut cmd = Command::new("curl.exe");
    hidden(&mut cmd);
    cmd
}

/// 系统是否自带 curl（Windows 10 1803+ 默认有）
pub fn curl_available() -> bool {
    static CACHE: OnceLock<bool> = OnceLock::new();
    *CACHE.get_or_init(|| {
        quiet_command("curl.exe")
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// 系统是否有 PowerShell（Windows 必带，用于 curl 缺失时托底）
pub fn shell_available() -> bool {
    static CACHE: OnceLock<bool> = OnceLock::new();
    *CACHE.get_or_init(|| {
        let mut cmd = Command::new("powershell.exe");
        hidden(&mut cmd);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// 当前使用的下载后端，便于在界面上提示
pub fn backend() -> &'static str {
    if curl_available() {
        "curl"
    } else if shell_available() {
        "powershell"
    } else {
        "none"
    }
}

/// 对单个地址做小样本探测，返回 (速度 B/s, 首字节秒, 是否成功)
fn probe(url: &str, probe_bytes: usize, timeout_secs: u64) -> (f64, f64, bool) {
    let range = format!("0-{}", probe_bytes.saturating_sub(1));
    let out = curl_cmd()
        .args([
            "-L",
            "--fail",
            "--silent",
            "--show-error",
            "--connect-timeout",
            "5",
            "--max-time",
            &timeout_secs.to_string(),
            "--range",
            &range,
            "-o",
            "-",
            "-w",
            "%{http_code} %{time_starttransfer} %{speed_download}",
        ])
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();

    let Ok(out) = out else { return (0.0, 0.0, false) };
    if !out.status.success() {
        return (0.0, 0.0, false);
    }
    parse_probe(&String::from_utf8_lossy(&out.stdout))
}

/// 解析 `curl -w "%{http_code} %{time_starttransfer} %{speed_download}"` 的输出
pub fn parse_probe(stdout: &str) -> (f64, f64, bool) {
    // 探测内容会写到 stdout，因此统计信息在最后一行
    let line = stdout.lines().last().unwrap_or("").trim();
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 3 {
        return (0.0, 0.0, false);
    }
    let code: u32 = parts[0].parse().unwrap_or(0);
    let ttfb: f64 = parts[1].parse().unwrap_or(0.0);
    let speed: f64 = parts[2].parse().unwrap_or(0.0);
    let ok = (200..400).contains(&code);
    (speed, ttfb, ok)
}

/// 并发测速并按速度降序排序；全部失败或无 curl 时保持原始顺序
pub fn rank(urls: &[String]) -> Vec<Ranked> {
    if urls.is_empty() {
        return Vec::new();
    }
    if urls.len() == 1 || !curl_available() {
        return urls
            .iter()
            .map(|u| Ranked { url: u.clone(), speed: 0.0, ttfb: 0.0, ok: true })
            .collect();
    }

    let mut handles = Vec::with_capacity(urls.len());
    for url in urls {
        let url = url.clone();
        handles.push(std::thread::spawn(move || {
            // 256KB 样本 + 最多 8 秒，足够区分快慢
            let (speed, ttfb, ok) = probe(&url, 256 * 1024, 8);
            Ranked { url, speed, ttfb, ok }
        }));
    }

    let mut ranked: Vec<Ranked> = handles.into_iter().filter_map(|h| h.join().ok()).collect();

    // 速度优先；速度接近时用首字节时间决胜；失败的排最后
    ranked.sort_by(|a, b| {
        score(b)
            .partial_cmp(&score(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    if ranked.iter().all(|r| !r.ok) {
        return urls
            .iter()
            .map(|u| Ranked { url: u.clone(), speed: 0.0, ttfb: 0.0, ok: false })
            .collect();
    }
    ranked
}

fn score(r: &Ranked) -> f64 {
    if !r.ok {
        return -1.0;
    }
    // 首字节时间作为轻微惩罚项，避免「峰值高但握手慢」的源
    r.speed - r.ttfb * 1024.0
}

pub fn human_speed(bytes_per_sec: f64) -> String {
    if bytes_per_sec <= 0.0 {
        return "未知".to_string();
    }
    let mb = bytes_per_sec / (1024.0 * 1024.0);
    if mb >= 1.0 {
        format!("{mb:.1} MB/s")
    } else {
        format!("{:.0} KB/s", bytes_per_sec / 1024.0)
    }
}

pub fn host_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|s| s.split('/').next())
        .unwrap_or(url)
        .to_string()
}

/// 供 UI 展示的简短描述
pub fn describe(r: &Ranked) -> String {
    format!("{}（{}）", host_of(&r.url), human_speed(r.speed))
}

/// 下载单个文件：优先 curl（支持续传），否则退回 PowerShell（整包重下）。
/// `on_progress` 回调当前文件已下载字节数。
pub fn download(
    url: &str,
    dest: &Path,
    resume: bool,
    on_progress: &mut dyn FnMut(u64),
) -> Result<()> {
    if curl_available() {
        download_curl(url, dest, resume, on_progress)
    } else if shell_available() {
        download_with_shell(url, dest, on_progress)
    } else {
        Err(anyhow!(
            "系统中既没有 curl.exe 也没有 PowerShell，无法自动下载，请手动指定本地路径"
        ))
    }
}

fn download_curl(
    url: &str,
    dest: &Path,
    resume: bool,
    on_progress: &mut dyn FnMut(u64),
) -> Result<()> {
    let mut cmd = curl_cmd();
    cmd.args([
        "-L",
        "--fail",
        "--silent",
        "--show-error",
        "--connect-timeout",
        "10",
        // 低于 4KB/s 持续 30s 视为卡住，交给上层换源
        "--speed-limit",
        "4096",
        "--speed-time",
        "30",
    ]);
    if resume {
        cmd.args(["-C", "-"]);
    }
    cmd.arg("-o")
        .arg(dest)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| anyhow!("无法启动 curl.exe: {e}"))?;
    loop {
        on_progress(std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0));
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let mut msg = String::new();
                    if let Some(mut err) = child.stderr.take() {
                        use std::io::Read;
                        let _ = err.read_to_string(&mut msg);
                    }
                    return Err(anyhow!("curl 退出码 {:?} {}", status.code(), msg.trim()));
                }
                return Ok(());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(400)),
            Err(e) => return Err(anyhow!("等待下载失败: {e}")),
        }
    }
}

/// 无 curl 时的托底方案：用系统 PowerShell 的 Invoke-WebRequest（不支持续传）
fn download_with_shell(url: &str, dest: &Path, on_progress: &mut dyn FnMut(u64)) -> Result<()> {
    let _ = std::fs::remove_file(dest);
    let script = format!(
        "$ProgressPreference='SilentlyContinue';$ErrorActionPreference='Stop';Invoke-WebRequest -UseBasicParsing -Uri '{}' -OutFile '{}'",
        url.replace('\'', "''"),
        dest.display().to_string().replace('\'', "''")
    );

    let mut cmd = Command::new("powershell.exe");
    hidden(&mut cmd);
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| anyhow!("无法启动 PowerShell: {e}"))?;
    loop {
        on_progress(std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0));
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let mut msg = String::new();
                    if let Some(mut err) = child.stderr.take() {
                        use std::io::Read;
                        let _ = err.read_to_string(&mut msg);
                    }
                    let tail: String = msg.lines().last().unwrap_or("").to_string();
                    return Err(anyhow!("PowerShell 下载失败: {tail}"));
                }
                return Ok(());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(400)),
            Err(e) => return Err(anyhow!("等待下载失败: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_curl_output() {
        let (speed, ttfb, ok) = parse_probe("binaryjunk\n200 0.123456 1048576\n");
        assert!(ok);
        assert!((speed - 1_048_576.0).abs() < 1.0);
        assert!((ttfb - 0.123456).abs() < 1e-6);
    }

    #[test]
    fn rejects_error_codes() {
        let (_, _, ok) = parse_probe("404 0.1 0");
        assert!(!ok);
        let (_, _, ok) = parse_probe("");
        assert!(!ok);
    }

    #[test]
    fn ranks_by_speed() {
        let mut items = vec![
            Ranked { url: "https://slow.example/a".into(), speed: 1024.0, ttfb: 0.5, ok: true },
            Ranked { url: "https://fast.example/b".into(), speed: 2_000_000.0, ttfb: 0.1, ok: true },
        ];
        items.sort_by(|a, b| score(b).partial_cmp(&score(a)).unwrap());
        assert_eq!(host_of(&items[0].url), "fast.example");
        assert_eq!(human_speed(items[0].speed), "1.9 MB/s");
    }
}

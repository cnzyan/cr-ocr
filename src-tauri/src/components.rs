//! 外挂组件（ffmpeg / Ghostscript）的一键下载安装，支持断点续传。
//!
//! 下载到 `<数据目录>/components/<id>/`，成功后自动写回设置里的可执行文件路径，
//! 作为「手动指定路径」的补充。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{anyhow, Result};
use tauri::{AppHandle, Emitter, Manager};

use crate::jobs::AppState;

struct Spec {
    id: &'static str,
    name: &'static str,
    /// 主下载地址（可多个，按顺序尝试）
    urls: &'static [&'static str],
    size: u64,
    archive: Archive,
    /// 安装后要查找的可执行文件名（相对 components/<id> 递归查找）
    exe: &'static str,
    setting: SettingKey,
}

enum Archive {
    Zip,
    /// NSIS 安装包，静默安装到指定目录
    Installer,
}

enum SettingKey {
    Ffmpeg,
    Ghostscript,
}

const SPECS: &[Spec] = &[
    Spec {
        id: "ffmpeg",
        name: "FFmpeg（视频逐帧）",
        urls: &[
            // GitHub 源可走 ghfast / gh-proxy 等镜像
            "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip",
            "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip",
        ],
        size: 207_972_602,
        archive: Archive::Zip,
        exe: "ffmpeg.exe",
        setting: SettingKey::Ffmpeg,
    },
    Spec {
        id: "ghostscript",
        name: "Ghostscript（PS/EPS 渲染）",
        urls: &["https://github.com/ArtifexSoftware/ghostpdl-downloads/releases/download/gs10081/gs10081w64.exe"],
        size: 65_097_816,
        archive: Archive::Installer,
        exe: "gswin64c.exe",
        setting: SettingKey::Ghostscript,
    },
];

/// GitHub 加速镜像（按顺序尝试，最后回退到官方直连）
const GITHUB_MIRRORS: &[&str] = &[
    "https://ghfast.top/",
    "https://gh-proxy.com/",
    "https://ghproxy.net/",
    "https://ghp.ci/",
    "https://mirror.ghproxy.com/",
];

fn spec(id: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.id == id)
}

/// 把 GitHub 地址展开成「镜像 + 官方」的候选列表
fn expand_urls(urls: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for url in urls {
        if url.contains("github.com/") && url.starts_with("https://") {
            for mirror in GITHUB_MIRRORS {
                out.push(format!("{mirror}{url}"));
            }
        }
        out.push((*url).to_string());
    }
    out
}

fn emit(app: &AppHandle, id: &str, progress: f32, message: &str, state: &str) {
    let _ = app.emit(
        "component-download",
        serde_json::json!({
            "id": id,
            "progress": progress,
            "message": message,
            "state": state,
        }),
    );
}

pub fn start(app: AppHandle, data_dir: PathBuf, id: String) {
    static BUSY: Mutex<Vec<String>> = Mutex::new(Vec::new());
    {
        let Ok(mut guard) = BUSY.lock() else { return };
        if guard.iter().any(|x| x == &id) {
            return;
        }
        guard.push(id.clone());
    }

    std::thread::spawn(move || {
        let app_for_progress = app.clone();
        let id_for_progress = id.clone();
        let result = install_with(&data_dir, &id, &mut |p, msg| {
            emit(&app_for_progress, &id_for_progress, p, msg, "downloading");
        })
        .and_then(|path| {
            if let Some(spec) = spec(&id) {
                update_setting(&app, spec, &path)?;
            }
            Ok(path)
        });

        match result {
            Ok(path) => emit(&app, &id, 1.0, &format!("已安装：{}", path.display()), "done"),
            Err(e) => emit(&app, &id, 0.0, &format!("{e:#}"), "error"),
        }
        if let Ok(mut guard) = BUSY.lock() {
            guard.retain(|x| x != &id);
        }
    });
}

/// 下载 + 解压/安装，返回可执行文件路径（不触碰设置，便于测试）
pub fn install_with(
    data_dir: &Path,
    id: &str,
    progress: &mut dyn FnMut(f32, &str),
) -> Result<PathBuf> {
    let spec = spec(id).ok_or_else(|| anyhow!("未知组件: {id}"))?;
    let target = data_dir.join("components").join(spec.id);
    std::fs::create_dir_all(&target)?;

    // 已经装过就直接复用
    if let Some(exe) = find_exe(&target, spec.exe) {
        progress(1.0, "已存在，直接复用");
        return Ok(exe);
    }

    let archive_path = target.join(archive_name(spec, 0));
    let part_path = archive_path.with_extension("part");
    let ready = std::fs::metadata(&archive_path).map(|m| m.len()).unwrap_or(0) > 1024 * 1024
        || std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0) > 1024 * 1024;
    if !ready {
        download(spec, &archive_path, progress)?;
    } else if !archive_path.is_file() {
        // 只有 .part 说明上次没下完，继续续传
        download(spec, &archive_path, progress)?;
    } else {
        progress(0.88, "复用已下载的安装包");
    }

    progress(0.9, "解压/安装中…");
    match spec.archive {
        Archive::Zip => extract_zip(&archive_path, &target)?,
        Archive::Installer => {
            let found = run_installer(&archive_path, &target, spec.exe, progress)?;
            let _ = std::fs::remove_file(&archive_path);
            return Ok(found);
        }
    }

    let exe = find_exe(&target, spec.exe)
        .ok_or_else(|| anyhow!("安装完成但未找到 {}，请手动指定路径", spec.exe))?;
    let _ = std::fs::remove_file(&archive_path);
    Ok(exe)
}

fn archive_name(spec: &Spec, _attempt: usize) -> String {
    match spec.archive {
        Archive::Zip => format!("{}.zip", spec.id),
        Archive::Installer => format!("{}-setup.exe", spec.id),
    }
}

fn update_setting(app: &AppHandle, spec: &Spec, exe: &Path) -> Result<()> {
    let state = app.state::<std::sync::Arc<AppState>>();
    let mut settings = state.settings_snapshot();
    match spec.setting {
        SettingKey::Ffmpeg => settings.ffmpeg_path = exe.to_string_lossy().to_string(),
        SettingKey::Ghostscript => settings.ghostscript_path = exe.to_string_lossy().to_string(),
    }
    crate::jobs::save_settings(&state.config_path, &settings)?;
    if let Ok(mut guard) = state.settings.lock() {
        *guard = settings.clone();
    }
    let _ = app.emit("settings-changed", settings);
    // 重新探测环境：否则界面上的 ffmpeg/Ghostscript 仍显示缺失，
    // 要等手动保存设置（保存时会清缓存并重探）才变绿。
    // refresh_env_async 内部会覆盖 env_cache 并推送 env-ready。
    crate::refresh_env_async(app);
    Ok(())
}

fn download(spec: &Spec, dest: &Path, progress: &mut dyn FnMut(f32, &str)) -> Result<()> {
    let part = dest.with_extension("part");
    let mut last_err: Option<anyhow::Error> = None;

    let mut candidates = expand_urls(spec.urls);
    if candidates.len() > 1 {
        progress(0.01, &format!("正在测速 {} 个下载源…", candidates.len()));
        let ranked = crate::netutil::rank(&candidates);
        if let Some(best) = ranked.iter().find(|r| r.ok) {
            progress(
                0.02,
                &format!("已选最快源 {}", crate::netutil::describe(best)),
            );
        }
        candidates = ranked.into_iter().map(|r| r.url).collect();
    }

    for url in &candidates {
        let existing = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        let resume = existing > 0;

        progress(
            if spec.size > 0 {
                (existing as f32 / spec.size as f32).min(0.89)
            } else {
                0.4
            },
            &if resume {
                format!("断点续传 {}…", spec.name)
            } else {
                format!("下载 {}…", spec.name)
            },
        );

        let size = spec.size;
        let name = spec.name;
        let result = crate::netutil::download(url, &part, resume, &mut |now: u64| {
            let p = if size > 0 {
                (now as f32 / size as f32).min(0.88)
            } else {
                0.4
            };
            progress(p, &format!("下载 {name}…"));
        });

        match result {
            Ok(()) => {
                if let Err(e) = std::fs::rename(&part, dest) {
                    // 目标存在时先删除再重命名
                    let _ = std::fs::remove_file(dest);
                    std::fs::rename(&part, dest).map_err(|_| anyhow!("保存安装包失败: {e}"))?;
                }
                return Ok(());
            }
            Err(e) => {
                last_err = Some(e);
                // 续传失败（源不支持 Range 等）时退回整包重来
                if resume {
                    let _ = std::fs::remove_file(&part);
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("下载失败，请检查网络或手动指定路径")))
}

fn extract_zip(archive: &Path, target: &Path) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file)?;
    for i in 0..zip.len() {
        let mut entry = match zip.by_index(i) {
            Ok(e) => e,
            Err(_) => continue,
        };
        let Some(name) = entry.enclosed_name() else { continue };
        let out_path = target.join(&name);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path).ok();
            continue;
        }
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let mut out = std::fs::File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

fn run_installer(
    archive: &Path,
    target: &Path,
    exe: &str,
    progress: &mut dyn FnMut(f32, &str),
) -> Result<PathBuf> {
    // Ghostscript 安装包必须管理员权限，且 `/S /D=` 会被忽略（表现为静默挂起），
    // 所以直接弹它自己的安装向导，装完再自动定位。
    elevate_install(archive, target, exe, progress)
}

/// 当前进程是否非管理员（非管理员时安装包一律走 UAC）
#[allow(dead_code)]
fn is_elevation_required_status() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "shell32")]
        extern "system" {
            fn IsUserAnAdmin() -> i32;
        }
        return unsafe { IsUserAnAdmin() } == 0;
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// 用 ShellExecuteExW("runas") 提起 UAC 运行安装包，并等待其结束。
///
/// Ghostscript 的安装包不支持真正的「静默安装到指定目录」（`/S` + `/D=` 会被忽略，
/// 表现为一直挂起），因此改为弹出它自己的安装向导，由用户点完，再自动定位安装结果。
#[cfg(windows)]
fn elevate_install(
    archive: &Path,
    target: &Path,
    exe: &str,
    progress: &mut dyn FnMut(f32, &str),
) -> Result<PathBuf> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct ShellExecuteInfo {
        cb_size: u32,
        f_mask: u32,
        hwnd: *mut core::ffi::c_void,
        lp_verb: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show: i32,
        h_inst_app: *mut core::ffi::c_void,
        lp_id_list: *mut core::ffi::c_void,
        lp_class: *const u16,
        hkey_class: *mut core::ffi::c_void,
        dw_hot_key: u32,
        h_icon: *mut core::ffi::c_void,
        h_process: *mut core::ffi::c_void,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteExW(info: *mut ShellExecuteInfo) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn WaitForSingleObject(handle: *mut core::ffi::c_void, millis: u32) -> u32;
        fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
        fn GetLastError() -> u32;
    }

    const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
    const SW_SHOWNORMAL: i32 = 1;
    const WAIT_OBJECT_0: u32 = 0;
    const ERROR_CANCELLED: u32 = 1223;

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    progress(
        0.92,
        "请在弹出的安装向导中完成 Ghostscript 安装（默认目录即可），装完会自动识别路径…",
    );

    let op = wide(OsStr::new("runas"));
    let file = wide(archive.as_os_str());
    let params = wide(OsStr::new(""));
    let dir = wide(archive.parent().unwrap_or(target).as_os_str());

    let mut info = ShellExecuteInfo {
        cb_size: std::mem::size_of::<ShellExecuteInfo>() as u32,
        f_mask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: std::ptr::null_mut(),
        lp_verb: op.as_ptr(),
        lp_file: file.as_ptr(),
        lp_parameters: params.as_ptr(),
        lp_directory: dir.as_ptr(),
        n_show: SW_SHOWNORMAL,
        h_inst_app: std::ptr::null_mut(),
        lp_id_list: std::ptr::null_mut(),
        lp_class: std::ptr::null(),
        hkey_class: std::ptr::null_mut(),
        dw_hot_key: 0,
        h_icon: std::ptr::null_mut(),
        h_process: std::ptr::null_mut(),
    };

    let ok = unsafe { ShellExecuteExW(&mut info) } != 0;
    if !ok {
        let code = unsafe { GetLastError() };
        if code == ERROR_CANCELLED {
            return Err(anyhow!(
                "已取消管理员授权。可稍后重试，或手动安装 Ghostscript 后在设置里指定 gswin64c.exe"
            ));
        }
        return Err(anyhow!(
            "无法启动安装程序（错误码 {code}）。可手动安装 Ghostscript 后指定 gswin64c.exe"
        ));
    }

    if !info.h_process.is_null() {
        // 最多等 10 分钟，期间每秒回报一次进度
        let mut waited = 0u32;
        loop {
            let r = unsafe { WaitForSingleObject(info.h_process, 1000) };
            waited += 1;
            if r == WAIT_OBJECT_0 {
                break;
            }
            if waited % 5 == 0 {
                progress(0.94, &format!("等待安装向导完成…（{waited} 秒）"));
            }
            if waited >= 600 {
                unsafe { CloseHandle(info.h_process) };
                return Err(anyhow!(
                    "等待安装向导超时（10 分钟）。请手动安装 Ghostscript 后在设置里指定 gswin64c.exe"
                ));
            }
        }
        unsafe { CloseHandle(info.h_process) };
    }

    progress(0.97, "安装结束，正在定位 Ghostscript…");
    crate::formats::docs::invalidate_ghostscript_cache();
    // 先看目标目录，再找系统默认安装位置
    for _ in 0..10 {
        if let Some(found) = find_exe(target, exe) {
            return Ok(found);
        }
        if let Some(found) = crate::formats::docs::find_ghostscript("") {
            return Ok(found);
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    Err(anyhow!(
        "安装向导已结束，但没有找到 {exe}。请在设置 → PS / EPS 里手动选择 gswin64c.exe"
    ))
}

#[cfg(not(windows))]
fn elevate_install(
    _archive: &Path,
    _target: &Path,
    _exe: &str,
    _progress: &mut dyn FnMut(f32, &str),
) -> Result<PathBuf> {
    Err(anyhow!("当前平台不支持提权安装，请手动安装后指定路径"))
}

fn find_exe(root: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![root.to_path_buf()];
    let mut best: Option<PathBuf> = None;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .file_name()
                .map(|n| n.eq_ignore_ascii_case(name))
                .unwrap_or(false)
            {
                // bin/ 下的优先
                if path.parent().map(|p| p.ends_with("bin")).unwrap_or(false) {
                    return Some(path);
                }
                if best.is_none() {
                    best = Some(path);
                }
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_precede_official() {
        let urls = expand_urls(&["https://github.com/a/b/releases/download/v1/x.exe"]);
        assert!(urls.len() >= GITHUB_MIRRORS.len() + 1);
        assert!(urls[0].starts_with(GITHUB_MIRRORS[0]));
        assert!(urls.last().unwrap().starts_with("https://github.com/"));
        // 非 GitHub 地址不参与镜像
        let other = expand_urls(&["https://www.gyan.dev/ffmpeg/builds/x.zip"]);
        assert_eq!(other.len(), 1);
    }

    #[test]
    #[ignore = "网络下载 100MB+，手动执行: cargo test --lib real_download -- --ignored --nocapture"]
    fn real_download_ffmpeg() {
        let dir = std::env::temp_dir().join(format!("crocr-ffmpeg-{}", crate::jobs::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut last = -1i32;
        let mut log = |p: f32, msg: &str| {
            let pct = (p * 100.0) as i32;
            if pct / 10 != last / 10 {
                last = pct;
                eprintln!("[{pct:>3}%] {msg}");
            }
        };
        let exe = install_with(&dir, "ffmpeg", &mut log).expect("ffmpeg 安装失败");
        println!("安装到: {}", exe.display());
        let out = std::process::Command::new(&exe).arg("-version").output().unwrap();
        assert!(out.status.success());
        println!("{}", String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or(""));
    }

    #[test]
    fn extracts_zip_and_finds_exe() {
        let dir = std::env::temp_dir().join(format!("crocr-comp-{}", crate::jobs::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("t.zip");
        {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            let opts: zip::write::FileOptions<'_, ()> =
                zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
            zw.start_file("ffmpeg-7/bin/ffmpeg.exe", opts).unwrap();
            std::io::Write::write_all(&mut zw, b"fake").unwrap();
            zw.finish().unwrap();
        }
        let target = dir.join("out");
        std::fs::create_dir_all(&target).unwrap();
        extract_zip(&zip_path, &target).unwrap();
        let exe = find_exe(&target, "ffmpeg.exe").expect("未找到 ffmpeg.exe");
        assert!(exe.ends_with("bin/ffmpeg.exe") || exe.ends_with("bin\\ffmpeg.exe"), "{:?}", exe);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

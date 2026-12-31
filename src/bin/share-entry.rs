//! 共享目标的进程入口。
//!
//! MSIX 清单把本程序声明为应用的 `Executable`，因此共享面板选中本应用时被系统激活的是本进程，
//! 激活上下文也只挂在本进程上。读取共享内容后以命令行参数拉起同目录的 `NotifyRelay.exe`：
//! jpackage 启动器会用 CreateProcess 再起 JVM 子进程，子进程没有激活上下文，
//! 直接由它读取只能拿到空结果。
//!
//! 非共享启动（开始菜单、开机自启）同样经本入口，此时只是转发拉起主程序。

#![cfg_attr(not(target_os = "windows"), allow(unused))]
// 发布构建不弹控制台窗口：共享面板拉起时不应闪出黑窗
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;

/// 主程序文件名；与本程序位于同一目录的相对位置。
const APP_EXE: &str = "NotifyRelay.exe";

/// 共享路径参数标记：主程序在其后读取一个路径，可重复出现。
pub const SHARE_PATH_ARG: &str = "--share-path";

fn main() {
    let paths: Vec<String> = winbridge::share::take_shared_paths()
        .split('\n')
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('!'))
        .map(str::to_string)
        .collect();
    let exe = app_exe();
    log(&format!(
        "INFO event=share_entry_start shared_paths={} exe={}",
        paths.len(),
        exe.to_string_lossy()
    ));
    // 每个路径前加标记参数：主程序据此与普通启动参数区分，
    // 路径本身可按原样传递，空格由命令行引号处理
    let mut args = Vec::with_capacity(paths.len() * 2);
    for path in &paths {
        args.push(SHARE_PATH_ARG.to_string());
        args.push(path.clone());
    }
    match std::process::Command::new(&exe).args(&args).spawn() {
        Ok(child) => log(&format!("INFO event=main_spawned pid={}", child.id())),
        Err(e) => log(&format!("ERROR event=main_spawn_failed error={e}")),
    }
}

/// 主程序路径：从本程序所在目录向上最多 3 层查找；找不到时回退到按名字查 PATH。
///
/// 本程序随原生库放在应用镜像的 `app/resources`，主程序在镜像根目录。
fn app_exe() -> PathBuf {
    let start = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from));
    let mut dir = start;
    for _ in 0..3 {
        let Some(current) = dir else { break };
        let candidate = current.join(APP_EXE);
        if candidate.is_file() {
            return candidate;
        }
        dir = current.parent().map(PathBuf::from);
    }
    PathBuf::from(APP_EXE)
}

/// 追加一行诊断日志到 `~/.notifyrelay/logs/share-entry.log`。
///
/// 本进程不初始化日志框架：它只活到拉起主程序为止，失败原因必须落在文件里，
/// 因为 MSIX 启动的进程没有控制台。行格式为 `ISO-8601 INFO/ERROR event=... k=v`，
/// 文件超过 1 MiB 时滚动为 `share-entry.log.1`，只保留一份旧分片。
fn log(message: &str) {
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
        return;
    };
    let dir = home.join(".notifyrelay").join("logs");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("share-entry.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() >= MAX_LOG_BYTES {
            let _ = std::fs::rename(&path, dir.join("share-entry.log.1"));
        }
    }
    let stamp = format_utc_now();
    use std::io::Write as _;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "{stamp} {message}");
    }
}

/// 单个日志分片上限。
const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// 以 `YYYY-MM-DDTHH:MM:SS.SSSZ` 输出当前 UTC 时间。
fn format_utc_now() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let millis = now.subsec_millis();
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// 把 1970-01-01 起的天数转为公历日期（Howard Hinnant 算法）。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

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
        "入口启动: 共享路径={} 主程序={}",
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
        Ok(child) => log(&format!("已拉起主程序 pid={}", child.id())),
        Err(e) => log(&format!("拉起主程序失败: {e}")),
    }
}

/// 主程序路径：从本程序所在目录向上最多 3 层查找；找不到时回退到按名字查 PATH。
///
/// 本程序随原生库放在应用镜像的 `app/resources`，主程序在镜像根目录。
fn app_exe() -> PathBuf {
    let start = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from));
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
/// 因为 MSIX 启动的进程没有控制台。
fn log(message: &str) {
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else { return };
    let dir = home.join(".notifyrelay").join("logs");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    use std::io::Write as _;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("share-entry.log"))
    {
        let _ = writeln!(file, "{stamp} {message}");
    }
}
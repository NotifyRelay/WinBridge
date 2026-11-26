//! 库日志桥。
//!
//! 与 `notify-relay-core` 的 `log_bridge` 同构：全局 logger 只能安装一次，
//! 本模块持有唯一安装点，日志经 `LogCb` 交给平台（KMP 侧的 `Logger`）。
//!
//! 转发全部记录而不按 target 过滤：`log::set_logger` 进程内只成功一次，
//! 本库与 core 谁先安装取决于启动顺序，过滤会让另一方的日志整体丢失。
//! 平台未安装回调时日志不落盘；`eprintln` 在 MSIX 启动的进程里没有控制台。

use std::ffi::CString;
use std::os::raw::c_char;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Once;

/// 日志回调签名：`(level, message)`，message 为以 NUL 结尾的 UTF-8 串。
pub type LogCb = extern "C" fn(i32, *const c_char);

static LOG_CB: AtomicUsize = AtomicUsize::new(0);
static INIT: Once = Once::new();

struct Bridge;

impl log::Log for Bridge {
    fn enabled(&self, _metadata: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        let val = LOG_CB.load(Ordering::Relaxed);
        if val == 0 {
            return;
        }
        let cb: LogCb = unsafe { std::mem::transmute(val) };
        if let Ok(msg) = CString::new(record.args().to_string()) {
            cb(record.level() as i32, msg.as_ptr());
        }
    }

    fn flush(&self) {}
}

static BRIDGE: Bridge = Bridge;

/// 安装全局 logger（进程内只生效一次）。
pub fn init() {
    INIT.call_once(|| {
        if log::set_logger(&BRIDGE).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }
    });
}

/// 安装或清除日志回调；`None` 表示停止转发。
pub fn set_callback(cb: Option<LogCb>) {
    let val = match cb {
        Some(f) => f as usize,
        None => 0,
    };
    LOG_CB.store(val, Ordering::Release);
}

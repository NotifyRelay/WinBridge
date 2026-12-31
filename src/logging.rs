//! 库日志桥。
//!
//! 与 `notify-relay-core` 的 `log_bridge` 同构：全局 logger 只能安装一次，
//! 本模块持有唯一安装点，日志经平台实现交给宿主日志。
//!
//! 转发全部记录而不按 target 过滤：`log::set_logger` 进程内只成功一次，
//! 本库与 core 谁先安装取决于启动顺序，过滤会让另一方的日志整体丢失。
//! 平台未注册回调时日志不落盘；`eprintln` 在 MSIX 启动的进程里没有控制台。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Once;

use crate::api::LogSink;

/// 日志回调签名：`(level, message)`；`message` 为以 NUL 结尾的 UTF-8 串。
pub type LogCb = extern "C" fn(i32, *const std::os::raw::c_char);

static LOG_CB: AtomicUsize = AtomicUsize::new(0);
static INIT: Once = Once::new();

struct Bridge;

/// 把一条日志格式化为平台回调消息；返回 `None` 表示不转发。
///
/// 消息统一为 `module=<target> <原始消息>`，平台侧据此按模块检索。
/// 跳过空消息与 vendor shairplay 的逐请求重复调试行：
/// 只保留带 `connection_id=` 的 `RTSP request` 与 `RTSP response`；
/// 同时过滤 `quinn` / `quinn_proto` 的 DEBUG。
fn format_record(record: &log::Record) -> Option<String> {
    let target = record.target();
    if (target.starts_with("quinn") || target.starts_with("quinn_proto"))
        && record.level() == log::Level::Debug
    {
        return None;
    }
    let msg = record.args().to_string();
    let trimmed = msg.trim();
    if trimmed.is_empty() {
        return None;
    }
    if target.contains("shairplay")
        && trimmed.starts_with("RTSP request")
        && !trimmed.contains("connection_id=")
    {
        return None;
    }
    Some(format!("module={} {}", target, msg))
}

impl log::Log for Bridge {
    fn enabled(&self, _metadata: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        let Some(message) = format_record(record) else {
            return;
        };
        let val = LOG_CB.load(Ordering::Relaxed);
        if val == 0 {
            return;
        }
        let cb: LogCb = unsafe { std::mem::transmute(val) };
        if let Ok(msg) = std::ffi::CString::new(message) {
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

/// 平台日志接收者：由 `api::WinBridge::set_log_sink` 保存。
static LOG_SINK: std::sync::OnceLock<Box<dyn LogSink>> = std::sync::OnceLock::new();

/// 安装日志回调：把 `log` 记录交给平台侧的 [`LogSink`]。
///
/// 全局 logger 只能安装一次且已由 [`init`] 装好，此处只把桥的回调指针指向转发函数；
/// 重复注册替换不了首个接收者，故以首次注册为准。
pub fn install_sink(sink: Box<dyn LogSink>) {
    let _ = LOG_SINK.set(sink);
    set_callback(Some(forward));
}

extern "C" fn forward(level: i32, message: *const std::os::raw::c_char) {
    let Some(sink) = LOG_SINK.get() else { return };
    let text = if message.is_null() {
        String::new()
    } else {
        unsafe { std::ffi::CStr::from_ptr(message) }
            .to_string_lossy()
            .into_owned()
    };
    sink.on_log(level, text);
}

#![allow(non_snake_case)]
//! Windows 原生能力的 UniFFI 导出层。
//!
//! 平台侧经生成的 Kotlin 绑定调用；各领域各自独立：
//! 系统媒体会话与控制（`media`、`media_control`）、本机通知（`notifications`）、
//! 系统声音采集（`audio`）、电源状态（`power`）、会话锁屏（`session`）、
//! 键盘钩子（`keyboard`）与共享目标激活（`share`）。

mod argb;
mod audio;
mod keyboard;
mod lighting;
mod screen;
mod logging;
mod media;
mod media_control;
mod notifications;
mod power;
mod session;
mod watch;
// 共享入口可执行程序复用激活读取，故公开
pub mod share;

/// UniFFI 导出面。
pub mod api;

// Kotlin 绑定由 gobley-uniffi-bindgen 0.3.7 从编译产物中读取。
uniffi::setup_scaffolding!("winbridge");

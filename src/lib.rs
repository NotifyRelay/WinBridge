#![allow(non_snake_case)]
//! Windows 原生能力的 UniFFI 导出层。
//!
//! 平台侧经生成的 Kotlin 绑定调用；四个领域各自独立：
//! 系统媒体会话（`media`）、本机通知（`notifications`）、系统声音采集（`audio`）与
//! 共享目标激活（`share`）。

mod audio;
mod logging;
mod media;
mod notifications;
// 共享入口可执行程序复用激活读取，故公开
pub mod share;

/// UniFFI 导出面。
pub mod api;

// Kotlin 绑定由 gobley-uniffi-bindgen 0.3.7 从编译产物中读取。
uniffi::setup_scaffolding!("winbridge");

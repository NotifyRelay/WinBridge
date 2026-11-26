#![allow(non_snake_case)]
mod audio;
mod jni;
mod log_sink;
mod logging;
mod notifications;
// 共享入口可执行程序复用激活读取，故公开
pub mod share;
mod smtc;
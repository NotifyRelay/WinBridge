//! 监听类能力的共用骨架。
//!
//! 电源状态监听与键盘钩子监听同构：都持有「运行标志 + 全局槽 + 平台接收者」，
//! 都在独立交付线程上回调平台侧。骨架在此集中，两者的领域逻辑留在各自模块。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// 监听的运行标志。
///
/// 幂等进入、停止与交付线程的退出判定共用它。
pub struct Running(AtomicBool);

impl Running {
    /// 新建标志：初始为未运行。
    pub const fn new() -> Self {
        Running(AtomicBool::new(false))
    }

    /// 置为运行中；返回此前是否已在运行。
    ///
    /// 此前已在运行时调用方应直接返回成功，不重复安装。
    pub fn enter(&self) -> bool {
        !self.swap_running(true)
    }

    /// 置为未运行；返回此前是否在运行。
    pub fn leave(&self) -> bool {
        self.swap_running(false)
    }

    /// 是否正在运行。
    pub fn is_running(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// 置位并返回此前的值。
    fn swap_running(&self, value: bool) -> bool {
        self.0.swap(value, Ordering::SeqCst)
    }
}

/// 监听的全局槽。
///
/// 槽内持有平台接收者与领域状态；交付线程取出接收者后即释放锁，
/// 平台回调在锁外执行。
pub struct Slot<T> {
    inner: OnceLock<Mutex<Option<T>>>,
}

impl<T> Slot<T> {
    /// 新建空槽。
    pub const fn new() -> Self {
        Slot {
            inner: OnceLock::new(),
        }
    }

    /// 加锁取用槽内容；槽尚未初始化时返回 None。
    pub fn lock(&self) -> Option<MutexGuard<'_, Option<T>>> {
        let inner = self.inner.get_or_init(|| Mutex::new(None));
        match inner.lock() {
            Ok(guard) => Some(guard),
            Err(_) => None,
        }
    }

    /// 放入监听内容；槽尚未初始化时返回 false。
    pub fn set(&self, value: T) -> bool {
        let inner = self.inner.get_or_init(|| Mutex::new(None));
        match inner.lock() {
            Ok(mut guard) => {
                *guard = Some(value);
                true
            }
            Err(_) => false,
        }
    }
}

/// 幂等进入监听；已在运行时返回成功。
///
/// 非 Windows 平台无此能力，直接返回拒绝文案。
///
/// `what` 为能力名称，用于拼装拒绝文案。
pub fn enter_or_reject(running: &Running, what: &str) -> Result<(), String> {
    if !running.enter() {
        return Ok(());
    }
    #[cfg(not(target_os = "windows"))]
    {
        running.leave();
        return Err(format!("非 Windows 平台无{what}"));
    }
    #[cfg(target_os = "windows")]
    {
        let _ = what;
        Ok(())
    }
}

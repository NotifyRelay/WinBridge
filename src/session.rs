//! 会话锁屏状态判定。
//!
//! 判据：能否打开输入桌面 `Default`。锁屏后输入桌面被系统切换到 `Winlogon`，
//! 故对 `Default` 的 OpenInputDesktop 会失败。

/// 桌面访问权限：`DESKTOP_SWITCHDESKTOP`，足以探测输入桌面归属。
#[cfg(target_os = "windows")]
const DESKTOP_SWITCHDESKTOP: windows::Win32::System::StationsAndDesktops::DESKTOP_ACCESS_FLAGS =
    windows::Win32::System::StationsAndDesktops::DESKTOP_SWITCHDESKTOP;

/// 是否已锁屏。
///
/// API 不可用或调用异常时返回 false：不把未知当锁屏。
#[cfg(target_os = "windows")]
pub fn is_locked() -> bool {
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, OpenInputDesktop, DESKTOP_CONTROL_FLAGS,
    };

    // SAFETY: 打开输入桌面只需权限检查，不读写任何外部缓冲区。
    let desktop = unsafe {
        OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            BOOL(0),
            DESKTOP_SWITCHDESKTOP,
        )
    };
    match desktop {
        // 打开失败即已切换到锁屏桌面。
        Err(_) => true,
        Ok(handle) => {
            // SAFETY: handle 来自本函数的成功打开。
            unsafe { CloseDesktop(handle) }.ok();
            false
        }
    }
}

/// 非 Windows 平台无锁屏概念，恒为未锁屏。
#[cfg(not(target_os = "windows"))]
pub fn is_locked() -> bool {
    false
}

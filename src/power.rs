//! 本机电源状态：读取与变化通知。
//!
//! 读取经 kernel32 的 `GetSystemPowerStatus`；变化通知经 powrprof 的
//! `PowerSettingRegisterNotification`，注册电池余量与交流电来源两项设置，
//! 系统在电源状态变化时回调本进程，无需轮询。
//!
//! 回调运行在系统投递的线程上，必须快速返回：回调内只置位信号，
//! 状态读取与平台回调都在独立交付线程上进行。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

/// 电源状态快照。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// 剩余电量百分比（0-100）。
    pub percent: u8,
    /// 是否处于充电状态。
    pub charging: bool,
}

/// 未知电量取值：系统给出的 `BatteryLifePercent` 为 255 时表示读不到电量。
const UNKNOWN_PERCENT: u8 = 255;

/// `ACLineStatus` 的「交流电在线」取值。
const AC_LINE_ONLINE: u8 = 1;

/// `BatteryFlag` 的「充电中」位。
const BATTERY_FLAG_CHARGING: u8 = 0x08;

/// 变化信号：交付线程据此唤醒。
static CHANGE_SIGNAL: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();

fn change_signal() -> &'static (Mutex<bool>, Condvar) {
    CHANGE_SIGNAL.get_or_init(|| (Mutex::new(false), Condvar::new()))
}

/// 监听是否运行中。
static RUNNING: AtomicBool = AtomicBool::new(false);

/// 订阅参数的可发送包装。
///
/// Win32 结构体内含回调指针，本身不是 `Send`。该结构体由本库独占持有，
/// 且在注销完成后不再被系统访问，故可跨线程持有。
#[cfg(target_os = "windows")]
struct SubscribeParams(windows::Win32::System::Power::DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS);

// SAFETY: 见类型说明：结构体由本库独占持有，注销后不再被系统访问。
#[cfg(target_os = "windows")]
unsafe impl Send for SubscribeParams {}
#[cfg(target_os = "windows")]
unsafe impl Sync for SubscribeParams {}

/// 监听的全局槽：订阅参数、注册句柄与平台接收者。
struct Watcher {
    /// 订阅参数：回调指针须在注销前保持有效，故与注册句柄同生命周期。
    ///
    /// 字段本身不读取：其作用是让系统持有的回调指针在注销前保持有效。
    #[cfg(target_os = "windows")]
    #[allow(dead_code)]
    parameters: SubscribeParams,
    /// 已注册的设置句柄。
    #[cfg(target_os = "windows")]
    handles: Vec<windows::Win32::System::Power::HPOWERNOTIFY>,
    /// 平台接收者；持 `Arc` 使交付线程调用期间不会被释放。
    sink: Arc<dyn crate::api::PowerStatusSink>,
}

/// 监听的全局槽；`Mutex` 保护回调与句柄的并发访问。
static WATCHER: OnceLock<Mutex<Option<Watcher>>> = OnceLock::new();

fn watcher_slot() -> &'static Mutex<Option<Watcher>> {
    WATCHER.get_or_init(|| Mutex::new(None))
}

/// 读取当前电源状态；读取失败时返回 `None`。
#[cfg(target_os = "windows")]
pub fn read() -> Option<Status> {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    let mut raw = SYSTEM_POWER_STATUS::default();
    // SAFETY: raw 是同类型结构体的有效存储，GetSystemPowerStatus 按值写入其中。
    unsafe { GetSystemPowerStatus(&mut raw).ok()? };

    let percent = raw.BatteryLifePercent;
    let percent = if percent == UNKNOWN_PERCENT {
        100
    } else {
        percent.min(100)
    };
    let charging =
        raw.ACLineStatus == AC_LINE_ONLINE || (raw.BatteryFlag & BATTERY_FLAG_CHARGING) != 0;
    Some(Status { percent, charging })
}

/// 非 Windows 平台无电源状态接口，恒为无结果。
#[cfg(not(target_os = "windows"))]
pub fn read() -> Option<Status> {
    None
}

/// 系统回调：只置位信号，不在回调线程内读取状态或调用平台。
#[cfg(target_os = "windows")]
unsafe extern "system" fn on_power_change(
    _context: *const core::ffi::c_void,
    _event_type: u32,
    _setting: *const core::ffi::c_void,
) -> u32 {
    let (lock, cond) = change_signal();
    if let Ok(mut pending) = lock.lock() {
        *pending = true;
        cond.notify_all();
    }
    0
}

/// 启动电源状态监听；已在运行时返回成功（幂等）。
///
/// 平台侧接收者在**独立交付线程**被调用，线程随监听停止而结束。
pub fn start(sink: Box<dyn crate::api::PowerStatusSink>) -> Result<(), String> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = sink;
        RUNNING.store(false, Ordering::SeqCst);
        return Err("非 Windows 平台无电源状态监听".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        use windows::core::GUID;
        use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
        use windows::Win32::System::Power::{
            PowerSettingRegisterNotification, DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            DEVICE_NOTIFY_CALLBACK, REGISTER_NOTIFICATION_FLAGS,
        };

        // 需要监听的设置：电池余量与交流电来源。
        let settings: [GUID; 2] = [
            GUID::from_u128(0xa7ad8041_b45a_4cae_87a3_eecbb468a9e1),
            GUID::from_u128(0x5d3e9a59_e9d5_4b00_a6bd_ff34ff516548),
        ];

        // 订阅参数与回调指针必须在注销前保持有效：放进 Watcher 与注册句柄一起存活。
        let mut parameters = SubscribeParams(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS::default());
        parameters.0.Callback = Some(on_power_change);

        let mut handles = Vec::new();
        for guid in settings {
            let mut handle = std::ptr::null_mut();
            // SAFETY: guid 与 parameters 在调用期间有效；recipient 指向 parameters。
            // handle 由系统分配并在注销时释放。
            let code = unsafe {
                PowerSettingRegisterNotification(
                    &guid,
                    REGISTER_NOTIFICATION_FLAGS(DEVICE_NOTIFY_CALLBACK.0),
                    HANDLE(
                        &parameters.0 as *const DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS
                            as *mut core::ffi::c_void,
                    ),
                    &mut handle,
                )
            };
            if code != ERROR_SUCCESS {
                for registered in &handles {
                    // SAFETY: handle 来自本函数的成功注册。
                    unsafe {
                        let _ =
                            windows::Win32::System::Power::PowerSettingUnregisterNotification(*registered);
                    };
                }
                RUNNING.store(false, Ordering::SeqCst);
                return Err(format!("电源设置注册失败: {code:?}"));
            }
            handles.push(windows::Win32::System::Power::HPOWERNOTIFY(handle as isize));
        }

        let watcher =
            Watcher {
                parameters,
                handles,
                sink: Arc::from(sink),
            };
        match watcher_slot().lock() {
            Ok(mut slot) => *slot = Some(watcher),
            Err(_) => {
                RUNNING.store(false, Ordering::SeqCst);
                return Err("电源状态全局槽加锁失败".to_string());
            }
        }

        // 交付线程：系统回调只置位信号，实际的状态读取与平台回调在此进行。
        thread::Builder::new()
            .name("power-status".to_string())
            .spawn(delivery_loop)
            .map_err(|e| {
                RUNNING.store(false, Ordering::SeqCst);
                format!("电源状态交付线程启动失败: {e}")
            })?;

        Ok(())
    }
}

/// 交付线程：等待变化信号，读取新状态并回调平台侧。
fn delivery_loop() {
    let mut previous = read();
    loop {
        if !RUNNING.load(Ordering::SeqCst) {
            return;
        }
        {
            let (lock, cond) = change_signal();
            let Ok(mut pending) = lock.lock() else {
                return;
            };
            while !*pending {
                if !RUNNING.load(Ordering::SeqCst) {
                    return;
                }
                // 超时只为检查停止标志，不产生状态回调。
                let Ok((guard, _)) = cond.wait_timeout(pending, Duration::from_millis(200)) else {
                    return;
                };
                pending = guard;
            }
            *pending = false;
        }
        if !RUNNING.load(Ordering::SeqCst) {
            return;
        }
        let current = read();
        if current == previous {
            continue;
        }
        previous = current;
        let Some(status) = current else { continue };
        let sink = {
            let Ok(slot) = watcher_slot().lock() else {
                return;
            };
            match slot.as_ref() {
                Some(watcher) => watcher.sink.clone(),
                None => return,
            }
        };
        sink.on_change(status.percent, status.charging);
    }
}

/// 停止电源状态监听并释放注册句柄；未启动时无副作用。
pub fn stop() {
    if !RUNNING.swap(false, Ordering::SeqCst) {
        return;
    }

    // 唤醒交付线程，使其看到停止标志并退出。
    {
        let (lock, cond) = change_signal();
        if let Ok(mut pending) = lock.lock() {
            *pending = true;
            cond.notify_all();
        }
    }

    #[cfg(target_os = "windows")]
    {
        use windows::Win32::System::Power::PowerSettingUnregisterNotification;

        if let Ok(mut slot) = watcher_slot().lock() {
            if let Some(watcher) = slot.as_mut() {
                for handle in &watcher.handles {
                    // SAFETY: handle 来自本库的成功注册。
                    unsafe {
                        let _ = PowerSettingUnregisterNotification(*handle);
                    }
                }
                watcher.handles.clear();
            }
            // 释放订阅参数：注销完成后回调指针即不再被系统持有。
            *slot = None;
        }
    }
}

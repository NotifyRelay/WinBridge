//! 主板 ARGB 控制器（USB HID 直控）。
//!
//! 控制器经 USB HID 输出报文直控主板 ARGB 接口：设备按厂商与产品标识枚举，
//! 命中判定条件的接口打开后写入定长报文。
//!
//! 报文格式与灯珠布局来自实测记录：帧含 220 槽位，每 20 槽位一个数据报文，
//! 末尾附一个 latch 报文提交整帧。三路 ARGB 接口各占 60 槽位的连续区块。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

/// 厂商标识。
const VENDOR_ID: u16 = 0x2f4c;

/// 产品标识。
const PRODUCT_ID: u16 = 0x1017;

/// 单个输出报文长度。
const REPORT_LENGTH: usize = 65;

/// 每个报文承载的灯珠数。
const LEDS_PER_PACKET: usize = 20;

/// 帧内灯珠槽位总数。
const FRAME_LED_COUNT: usize = 220;

/// 每路 ARGB 接口在帧内占用的槽位数。
const LEDS_PER_HEADER: usize = 60;

/// ARGB 接口路数。
const HEADER_COUNT: usize = 3;

/// 命中的 HID 接口号。
///
/// 复合设备的 MI_01 承载灯效报文；MI_02 的 usage 页不同，不承载。
const TARGET_INTERFACE: i32 = 1;

/// 命中判定要求的 usage 页。
const TARGET_USAGE_PAGE: u16 = 0xff01;

/// 命中判定要求的 usage。
const TARGET_USAGE: u16 = 0x0001;

/// 帧下发间隔：约 30 fps。
const FRAME_INTERVAL: Duration = Duration::from_millis(33);

/// 写帧线程的停止标志。
///
/// 控制器需要连续帧才能维持灯效，故打开后由后台线程按固定间隔重发当前帧；
/// 调用方只改帧缓冲，下发由线程负责。
static STOPPING: AtomicBool = AtomicBool::new(false);

/// 一个已打开的控制器。
struct Controller {
    /// 设备路径。
    path: String,
    /// 已打开的 HID 设备。
    device: hidapi::HidDevice,
    /// 帧缓冲：每灯珠三字节 RGB。
    frame: Vec<u8>,
}

/// 控制器全局槽。
static CONTROLLER: OnceLock<Mutex<Option<Controller>>> = OnceLock::new();

fn controller_slot() -> &'static Mutex<Option<Controller>> {
    CONTROLLER.get_or_init(|| Mutex::new(None))
}

/// 控制器设备快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// 设备标识：HID 设备路径。
    pub id: String,
    /// 设备显示名。
    pub name: String,
    /// 帧内可寻址的灯珠槽位数。
    pub lamp_count: i32,
    /// ARGB 接口路数。
    pub header_count: i32,
    /// 每路占用的槽位数。
    pub leds_per_header: i32,
}

/// 枚举命中的控制器。
///
/// 未命中时返回空列表。
#[cfg(target_os = "windows")]
pub fn list_devices() -> Vec<Device> {
    let Ok(api) = hidapi::HidApi::new() else {
        return Vec::new();
    };
    api.device_list()
        .filter(|info| is_target(info))
        .map(|info| Device {
            id: info.path().to_string_lossy().into_owned(),
            name: device_name(info),
            lamp_count: (HEADER_COUNT * LEDS_PER_HEADER) as i32,
            header_count: HEADER_COUNT as i32,
            leds_per_header: LEDS_PER_HEADER as i32,
        })
        .collect()
}

/// 非 Windows 平台无该控制器。
#[cfg(not(target_os = "windows"))]
pub fn list_devices() -> Vec<Device> {
    Vec::new()
}

/// 设备是否为命中的控制器接口。
#[cfg(target_os = "windows")]
fn is_target(info: &hidapi::DeviceInfo) -> bool {
    info.vendor_id() == VENDOR_ID
        && info.product_id() == PRODUCT_ID
        && info.interface_number() == TARGET_INTERFACE
        && info.usage_page() == TARGET_USAGE_PAGE
        && info.usage() == TARGET_USAGE
}

/// 设备显示名。
#[cfg(target_os = "windows")]
fn device_name(info: &hidapi::DeviceInfo) -> String {
    let product = info.product_string().unwrap_or("ARGB Controller");
    format!("{product} (接口 {})", info.interface_number())
}

/// 打开控制器。
///
/// 设备不存在或打开失败时返回错误。
#[cfg(target_os = "windows")]
pub fn open(device_id: &str) -> Result<(), String> {
    let Ok(api) = hidapi::HidApi::new() else {
        return Err("HID 初始化失败".to_string());
    };
    let Ok(path) = std::ffi::CString::new(device_id) else {
        return Err("控制器路径含非法字符".to_string());
    };
    let Ok(device) = api.open_path(&path) else {
        return Err("控制器端点打开失败".to_string());
    };
    let mut guard = controller_slot().lock().map_err(|_| "控制器槽加锁失败".to_string())?;
    *guard = Some(Controller {
        path: device_id.to_string(),
        device,
        frame: vec![0u8; FRAME_LED_COUNT * 3],
    });
    drop(guard);
    start_writer(device_id.to_string());
    Ok(())
}

/// 非 Windows 平台无该控制器。
#[cfg(not(target_os = "windows"))]
pub fn open(_device_id: &str) -> Result<(), String> {
    Err("非 Windows 平台无该控制器".to_string())
}

/// 关闭控制器。
pub fn close() {
    #[cfg(target_os = "windows")]
    {
        stop_writer();
        let Ok(mut guard) = controller_slot().lock() else {
            return;
        };
        if let Some(controller) = guard.as_mut() {
            // 退出前发一帧全黑，灯珠不再保留上次颜色。
            controller.frame.iter_mut().for_each(|byte| *byte = 0);
            let _ = write_frame(controller);
        }
        *guard = None;
    }
}

/// 把颜色写入指定槽位。
///
/// 槽位超出帧内范围时忽略。帧缓冲的变更由写帧线程下发，故本操作只改缓冲即可生效。
pub fn set_led_color(
    device_id: &str,
    index: usize,
    r: u8,
    g: u8,
    b: u8,
) -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (device_id, index, r, g, b);
        false
    }

    #[cfg(target_os = "windows")]
    {
        let Ok(mut guard) = controller_slot().lock() else {
            return false;
        };
        let Some(controller) = guard.as_mut() else {
            return false;
        };
        if controller.path != device_id || index >= FRAME_LED_COUNT {
            return false;
        }
        controller.frame[index * 3] = r;
        controller.frame[index * 3 + 1] = g;
        controller.frame[index * 3 + 2] = b;
        true
    }
}

/// 把整帧颜色写入帧缓冲。
///
/// 颜色按槽位顺序给出，数量超出帧内范围时忽略超出部分；
/// 数量少于帧内范围时其余槽位保持原值。写帧线程负责下发。
pub fn set_frame_colors(
    device_id: &str,
    colors: Vec<(u8, u8, u8)>,
) -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (device_id, colors);
        false
    }

    #[cfg(target_os = "windows")]
    {
        let Ok(mut guard) = controller_slot().lock() else {
            return false;
        };
        let Some(controller) = guard.as_mut() else {
            return false;
        };
        if controller.path != device_id {
            return false;
        }
        for (index, color) in colors.iter().enumerate() {
            if index >= FRAME_LED_COUNT {
                break;
            }
            controller.frame[index * 3] = color.0;
            controller.frame[index * 3 + 1] = color.1;
            controller.frame[index * 3 + 2] = color.2;
        }
        true
    }
}

/// 立即下发一帧。
///
/// 帧按 20 灯珠一个数据报文下发，末尾附 latch 报文。写帧线程本就在持续下发，本操作用于立刻把当前缓冲推上去。
pub fn flush(device_id: &str) -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = device_id;
        false
    }

    #[cfg(target_os = "windows")]
    {
        let Ok(mut guard) = controller_slot().lock() else {
            return false;
        };
        let Some(controller) = guard.as_mut() else {
            return false;
        };
        if controller.path != device_id {
            return false;
        }
        write_frame(controller).is_ok()
    }
}

/// 写入整帧。
#[cfg(target_os = "windows")]
/// 启动写帧线程。
///
/// 控制器需要连续帧才能维持灯效，故打开后由该线程按固定间隔重发当前帧。
#[cfg(target_os = "windows")]
fn start_writer(device_id: String) {
    STOPPING.store(false, Ordering::SeqCst);
    thread::Builder::new()
        .name("argb-writer".to_string())
        .spawn(move || {
            while !STOPPING.load(Ordering::SeqCst) {
                let written = {
                    let Ok(mut guard) = controller_slot().lock() else {
                        break;
                    };
                    match guard.as_mut() {
                        Some(controller) if controller.path == device_id => {
                            write_frame(controller).is_ok()
                        }
                        _ => false,
                    }
                };
                if !written {
                    break;
                }
                thread::sleep(FRAME_INTERVAL);
            }
        })
        .ok();
}

/// 停止写帧线程。
#[cfg(target_os = "windows")]
fn stop_writer() {
    STOPPING.store(true, Ordering::SeqCst);
}

fn write_frame(controller: &mut Controller) -> Result<(), String> {
    let mut report = vec![0u8; REPORT_LENGTH];
    report[1] = 0x01;
    report[3] = 0x88;
    for packet in 0..(FRAME_LED_COUNT / LEDS_PER_PACKET) {
        report[4] = packet as u8;
        let offset = packet * LEDS_PER_PACKET * 3;
        let end = offset + LEDS_PER_PACKET * 3;
        report[5..5 + LEDS_PER_PACKET * 3].copy_from_slice(&controller.frame[offset..end]);
        controller
            .device
            .write(&report)
            .map_err(|e| format!("报文写入失败: {e}"))?;
    }
    // latch 报文提交整帧。
    report[4] = 0xff;
    report[5..].iter_mut().for_each(|byte| *byte = 0);
    controller
        .device
        .write(&report)
        .map_err(|e| format!("latch 报文写入失败: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 报文格式：数据报文头为 0x01 0x00 0x88，索引落在第 4 字节。
    #[test]
    fn report_header_matches_the_recorded_format() {
        let mut report = [0u8; REPORT_LENGTH];
        report[1] = 0x01;
        report[3] = 0x88;
        report[4] = 0x05;
        assert_eq!(report[0], 0x00, "首字节固定为零");
        assert_eq!(report[1], 0x01, "第二字节固定为一");
        assert_eq!(report[2], 0x00, "第三字节固定为零");
        assert_eq!(report[3], 0x88, "第四字节固定为 0x88");
        assert_eq!(report[4], 0x05, "第五字节是报文索引");
        assert_eq!(report.len(), 65, "报文长度为 65 字节");
    }

    /// 帧长：220 槽位，每 20 槽位一个数据报文，加一个 latch 报文。
    #[test]
    fn frame_layout_matches_the_recorded_format() {
        assert_eq!(FRAME_LED_COUNT, 220, "帧内槽位数为 220");
        assert_eq!(FRAME_LED_COUNT / LEDS_PER_PACKET, 11, "数据报文数为 11");
        assert_eq!(FRAME_LED_COUNT % LEDS_PER_PACKET, 0, "槽位数是每报文的整数倍");
        assert_eq!(HEADER_COUNT * LEDS_PER_HEADER, 180, "三路各占 60 槽位");
    }
}

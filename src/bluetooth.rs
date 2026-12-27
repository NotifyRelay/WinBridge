//! 本机已连接蓝牙设备枚举。

/// 返回当前已连接的蓝牙设备名称。
///
/// 枚举失败或无蓝牙适配器时返回空列表；调用方不得据此认定设备未连接。
#[cfg(target_os = "windows")]
pub fn connected_device_names() -> Vec<String> {
    use std::mem::size_of;
    use windows::Win32::Devices::Bluetooth::{
        BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindFirstRadio,
        BluetoothFindNextDevice, BluetoothFindNextRadio, BluetoothFindRadioClose,
        BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BLUETOOTH_FIND_RADIO_PARAMS,
    };
    use windows::Win32::Foundation::{CloseHandle, HANDLE};

    let radio_params = BLUETOOTH_FIND_RADIO_PARAMS {
        dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
    };
    let mut radio = HANDLE::default();
    // SAFETY: 参数结构与句柄均为栈上有效内存。
    let Ok(find) = (unsafe { BluetoothFindFirstRadio(&radio_params, &mut radio) }) else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    loop {
        let search = BLUETOOTH_DEVICE_SEARCH_PARAMS {
            dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
            fReturnConnected: true.into(),
            hRadio: radio,
            ..Default::default()
        };
        // SAFETY: 结构体已按 API 要求初始化。
        let mut info: BLUETOOTH_DEVICE_INFO = unsafe { std::mem::zeroed() };
        info.dwSize = size_of::<BLUETOOTH_DEVICE_INFO>() as u32;
        // SAFETY: 参数结构体与设备信息缓冲区均有效。
        if let Ok(device_find) = unsafe { BluetoothFindFirstDevice(&search, &mut info) } {
            loop {
                let end = info
                    .szName
                    .iter()
                    .position(|value| *value == 0)
                    .unwrap_or(info.szName.len());
                let name = String::from_utf16_lossy(&info.szName[..end]);
                let name = name.trim().to_string();
                if !name.is_empty() && !names.contains(&name) {
                    names.push(name);
                }
                // SAFETY: device_find 来自本函数的成功查找，info 为有效缓冲区。
                if unsafe { BluetoothFindNextDevice(device_find, &mut info) }.is_err() {
                    break;
                }
            }
            let _ = unsafe { BluetoothFindDeviceClose(device_find) };
        }
        let _ = unsafe { CloseHandle(radio) };
        // SAFETY: find 由 BluetoothFindFirstRadio 返回，radio 为输出缓冲区。
        if unsafe { BluetoothFindNextRadio(find, &mut radio) }.is_err() {
            break;
        }
    }
    let _ = unsafe { BluetoothFindRadioClose(find) };
    names
}

/// 非 Windows 平台不提供蓝牙枚举。
#[cfg(not(target_os = "windows"))]
pub fn connected_device_names() -> Vec<String> {
    Vec::new()
}

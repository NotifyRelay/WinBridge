//! Windows 动态光效（LampArray）桥接。
//!
//! 设备经 `Windows.Devices.Lights.LampArray` 访问：系统枚举支持 RGB 灯效的设备，
//! 本模块按设备标识缓存句柄并对**单个设备**执行操作。
//!
//! 批量语义（对全部设备下发、遍历设备挑选目标）不在本模块：那是调用方的编排，
//! 本模块只提供按设备标识寻址的单设备操作。
//!
//! 设备监视经 `DeviceWatcher`：设备接入与移除由系统事件驱动，不轮询。
//!
//! 效果经 `LampArrayEffectPlaylist`：播放列表与设备一一对应，
//! 停止效果即对该设备的播放列表调用 `Stop`。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

#[cfg(target_os = "windows")]
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationUpdate, DeviceWatcher};
#[cfg(target_os = "windows")]
use windows::Devices::Lights::Effects::{
    LampArrayBlinkEffect, LampArrayColorRampEffect, LampArrayEffectCompletionBehavior,
    LampArrayEffectPlaylist, LampArrayEffectStartMode, LampArrayRepetitionMode,
};
#[cfg(target_os = "windows")]
use windows::Devices::Lights::LampArray;
#[cfg(target_os = "windows")]
use windows::Foundation::{EventRegistrationToken, TimeSpan, TypedEventHandler};
#[cfg(target_os = "windows")]
use windows::UI::Color;

/// 一个灯效设备的快照。
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// 设备标识。
    pub id: String,
    /// 设备显示名。
    pub name: String,
    /// 当前是否可控制。
    pub available: bool,
    /// 灯珠数量。
    pub lamp_count: i32,
    /// 设备形态：`Keyboard`、`Mouse` 等。
    pub kind: String,
    /// 厂商标识。
    pub vendor_id: u16,
    /// 产品标识。
    pub product_id: u16,
    /// 设备整体包围盒尺寸。
    pub bounding_box: [f32; 3],
}

/// 一颗灯珠的布局信息。
#[derive(Clone, Debug, PartialEq)]
pub struct Lamp {
    /// 灯珠序号。
    pub index: i32,
    /// 灯珠在设备平面上的位置坐标。
    pub position: [f32; 3],
    /// 灯珠用途掩码：`1` 为通用，`2` 为定制。
    pub purposes: u32,
    /// 红色通道的级数：大于 1 表示该灯珠为 RGB 三通道。
    pub red_level_count: i32,
    /// 绿色通道的级数。
    pub green_level_count: i32,
    /// 蓝色通道的级数。
    pub blue_level_count: i32,
}

/// 灯效设备的运行时句柄。
#[cfg(target_os = "windows")]
struct DeviceEntry {
    id: String,
    name: String,
    lamp: LampArray,
    /// 设备形态标识。
    kind: String,
}

#[cfg(target_os = "windows")]
impl DeviceEntry {
    /// 灯珠数量；读取失败时为 0。
    fn lamp_count(&self) -> i32 {
        self.lamp.LampCount().unwrap_or(0)
    }

    /// 当前是否可控制。
    fn available(&self) -> bool {
        self.lamp.IsAvailable().unwrap_or(false)
    }
}

/// 设备句柄表的全局槽。
#[cfg(target_os = "windows")]
static DEVICES: OnceLock<Mutex<Vec<DeviceEntry>>> = OnceLock::new();

#[cfg(target_os = "windows")]
fn devices_slot() -> &'static Mutex<Vec<DeviceEntry>> {
    DEVICES.get_or_init(|| Mutex::new(Vec::new()))
}

/// 各设备的播放列表：与设备标识一一对应。
#[cfg(target_os = "windows")]
static PLAYLISTS: OnceLock<Mutex<Vec<(String, LampArrayEffectPlaylist)>>> = OnceLock::new();

#[cfg(target_os = "windows")]
fn playlists_slot() -> &'static Mutex<Vec<(String, LampArrayEffectPlaylist)>> {
    PLAYLISTS.get_or_init(|| Mutex::new(Vec::new()))
}

/// 设备监视是否已启动。
static WATCHING: AtomicBool = AtomicBool::new(false);

/// 灯效设备列表。
///
/// 设备集合由系统事件驱动：接入与移除都会更新本列表。
#[cfg(target_os = "windows")]
pub fn list_devices() -> Vec<Device> {
    let Ok(guard) = devices_slot().lock() else {
        return Vec::new();
    };
    guard
        .iter()
        .map(|entry| Device {
            id: entry.id.clone(),
            name: entry.name.clone(),
            available: entry.available(),
            lamp_count: entry.lamp_count(),
            kind: entry.kind.clone(),
            vendor_id: entry.lamp.HardwareVendorId().unwrap_or(0),
            product_id: entry.lamp.HardwareProductId().unwrap_or(0),
            bounding_box: bounding_box(&entry.lamp),
        })
        .collect()
}

/// 非 Windows 平台无灯效设备。
#[cfg(not(target_os = "windows"))]
pub fn list_devices() -> Vec<Device> {
    Vec::new()
}

/// 设备的灯珠布局。
///
/// 每颗灯珠给出序号、平面坐标、用途掩码与通道级数。
#[cfg(target_os = "windows")]
pub fn lamp_layout(device_id: &str) -> Vec<Lamp> {
    let Ok(guard) = devices_slot().lock() else {
        return Vec::new();
    };
    let Some(entry) = guard.iter().find(|entry| entry.id == device_id) else {
        return Vec::new();
    };
    let count = entry.lamp_count();
    let mut lamps = Vec::with_capacity(count.max(0) as usize);
    for index in 0..count {
        let Ok(info) = entry.lamp.GetLampInfo(index) else {
            continue;
        };
        let position = info
            .Position()
            .map(|v| [v.X, v.Y, v.Z])
            .unwrap_or([0.0, 0.0, 0.0]);
        lamps.push(Lamp {
            index,
            position,
            purposes: info.Purposes().map(|p| p.0).unwrap_or(0),
            red_level_count: info.RedLevelCount().unwrap_or(0),
            green_level_count: info.GreenLevelCount().unwrap_or(0),
            blue_level_count: info.BlueLevelCount().unwrap_or(0),
        });
    }
    lamps
}

/// 非 Windows 平台无灯效设备。
#[cfg(not(target_os = "windows"))]
pub fn lamp_layout(_device_id: &str) -> Vec<Lamp> {
    Vec::new()
}

/// 设备的整体包围盒尺寸。
#[cfg(target_os = "windows")]
fn bounding_box(lamp: &LampArray) -> [f32; 3] {
    lamp.BoundingBox()
        .map(|v| [v.X, v.Y, v.Z])
        .unwrap_or([0.0, 0.0, 0.0])
}

/// 按设备标识取设备句柄并对其执行操作。
///
/// 返回值为 None 表示设备不存在或不可用。
#[cfg(target_os = "windows")]
fn with_device<T, F>(device_id: &str, apply: F) -> Option<T>
where
    F: FnOnce(&DeviceEntry) -> Option<T>,
{
    let guard = devices_slot().lock().ok()?;
    let entry = guard.iter().find(|entry| entry.id == device_id)?;
    apply(entry)
}

/// 非 Windows 平台无灯效设备。
#[cfg(not(target_os = "windows"))]
fn with_device<T, F>(_device_id: &str, _apply: F) -> Option<T>
where
    F: FnOnce(&()) -> Option<T>,
{
    None
}

/// 对指定设备的可用句柄执行操作。
///
/// 设备不存在或不可用时不执行。
#[cfg(target_os = "windows")]
fn apply_to_device<F>(device_id: &str, apply: F) -> bool
where
    F: FnOnce(&DeviceEntry) -> Option<()>,
{
    with_device(device_id, |entry| {
        if !entry.available() {
            return None;
        }
        apply(entry)
    })
    .is_some()
}

/// 把颜色下发到指定设备。
pub fn set_color(
    device_id: &str,
    r: u8,
    g: u8,
    b: u8,
) -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (device_id, r, g, b);
        false
    }

    #[cfg(target_os = "windows")]
    {
        let color = Color {
            A: 255,
            R: r,
            G: g,
            B: b,
        };
        apply_to_device(device_id, |entry| entry.lamp.SetColor(color).ok())
    }
}

/// 按灯珠下标下发逐灯颜色到指定设备。
///
/// 颜色数组与下标数组须等长；长度不符时整批不生效。
pub fn set_colors_for_indices(
    device_id: &str,
    colors: Vec<(u8, u8, u8)>,
    indices: Vec<i32>,
) -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (device_id, colors, indices);
        false
    }

    #[cfg(target_os = "windows")]
    {
        if colors.len() != indices.len() || colors.is_empty() {
            return false;
        }
        let rgba: Vec<Color> = colors
            .iter()
            .map(|(r, g, b)| Color {
                A: 255,
                R: *r,
                G: *g,
                B: *b,
            })
            .collect();
        apply_to_device(device_id, |entry| { entry.lamp.SetColorsForIndices(&rgba, &indices).ok() })
    }
}

/// 设置指定设备的亮度（0.0~1.0）。
pub fn set_brightness(
    device_id: &str,
    level: f64,
) -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (device_id, level);
        false
    }

    #[cfg(target_os = "windows")]
    {
        let level = level.clamp(0.0, 1.0);
        apply_to_device(device_id, |entry| entry.lamp.SetBrightnessLevel(level).ok())
    }
}

/// 关闭指定设备的灯效（置黑）。
pub fn turn_off(device_id: &str) -> bool {
    stop_effects(device_id);
    set_color(device_id, 0, 0, 0)
}

/// 停止指定设备的效果。
pub fn stop_effects(device_id: &str) {
    #[cfg(target_os = "windows")]
    {
        let Ok(mut guard) = playlists_slot().lock() else {
            return;
        };
        guard.retain(|(id, playlist)| {
            if id == device_id {
                let _ = playlist.Stop();
                false
            } else {
                true
            }
        });
    }
}

/// 在指定设备上启动彩虹效果：四色渐变循环。
pub fn start_rainbow(device_id: &str) -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = device_id;
        false
    }

    #[cfg(target_os = "windows")]
    {
        stop_effects(device_id);
        let playlist = with_device(device_id, |entry| {
            let (playlist, indices) = new_playlist(entry)?;
            let _ = playlist.SetEffectStartMode(LampArrayEffectStartMode::Sequential);
            let _ = playlist.SetRepetitionMode(LampArrayRepetitionMode::Forever);
            for (r, g, b) in [(255u8, 0u8, 0u8), (255, 255, 0), (0, 255, 0), (0, 0, 255)] {
                let Ok(effect) = LampArrayColorRampEffect::CreateInstance(&entry.lamp, &indices) else {
                    continue;
                };
                let _ = effect.SetColor(Color {
                    A: 255,
                    R: r,
                    G: g,
                    B: b,
                });
                let _ = effect.SetRampDuration(TimeSpan {
                    Duration: 500_000_000,
                });
                let _ = effect.SetCompletionBehavior(LampArrayEffectCompletionBehavior::KeepState);
                let _ = playlist.Append(&effect);
            }
            Some(playlist)
        });
        start_playlist(device_id, playlist)
    }
}

/// 在指定设备上启动闪烁效果。
pub fn start_blink(
    device_id: &str,
    r: u8,
    g: u8,
    b: u8,
) -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (device_id, r, g, b);
        false
    }

    #[cfg(target_os = "windows")]
    {
        stop_effects(device_id);
        let color = Color {
            A: 255,
            R: r,
            G: g,
            B: b,
        };
        let playlist = with_device(device_id, |entry| {
            let (playlist, indices) = new_playlist(entry)?;
            let Ok(effect) = LampArrayBlinkEffect::CreateInstance(&entry.lamp, &indices) else {
                return None;
            };
            let _ = effect.SetColor(color);
            let _ = effect.SetAttackDuration(TimeSpan {
                Duration: 300_000_000,
            });
            let _ = effect.SetSustainDuration(TimeSpan {
                Duration: 500_000_000,
            });
            let _ = effect.SetDecayDuration(TimeSpan {
                Duration: 800_000_000,
            });
            let _ = effect.SetRepetitionDelay(TimeSpan {
                Duration: 100_000_000,
            });
            let _ = effect.SetRepetitionMode(LampArrayRepetitionMode::Forever);
            let _ = playlist.Append(&effect);
            Some(playlist)
        });
        start_playlist(device_id, playlist)
    }
}

/// 为设备新建播放列表并取其全部灯珠序号。
///
/// 设备不可用、没有灯珠或播放列表建不出时返回 None。
#[cfg(target_os = "windows")]
fn new_playlist(entry: &DeviceEntry) -> Option<(LampArrayEffectPlaylist, Vec<i32>)> {
    if !entry.available() {
        return None;
    }
    let indices: Vec<i32> = (0..entry.lamp_count()).collect();
    if indices.is_empty() {
        return None;
    }
    let playlist = LampArrayEffectPlaylist::new().ok()?;
    Some((playlist, indices))
}

/// 启动播放列表并记入设备槽。
///
/// 播放列表为空表示设备不可用或没有灯珠，此时不启动。
#[cfg(target_os = "windows")]
fn start_playlist(
    device_id: &str,
    playlist: Option<LampArrayEffectPlaylist>,
) -> bool {
    let Some(playlist) = playlist else {
        return false;
    };
    let _ = playlist.Start();
    if let Ok(mut slot) = playlists_slot().lock() {
        slot.retain(|(id, _)| id != device_id);
        slot.push((device_id.to_string(), playlist));
    }
    true
}

/// 设备监视器与其事件注册令牌。
#[cfg(target_os = "windows")]
struct WatcherEntry {
    watcher: DeviceWatcher,
    added: EventRegistrationToken,
    removed: EventRegistrationToken,
}

/// 设备监视器的全局槽。
#[cfg(target_os = "windows")]
static WATCHER: OnceLock<Mutex<Option<WatcherEntry>>> = OnceLock::new();

#[cfg(target_os = "windows")]
fn watcher_slot() -> &'static Mutex<Option<WatcherEntry>> {
    WATCHER.get_or_init(|| Mutex::new(None))
}

/// 启动设备监视：设备接入与移除由系统事件驱动。
///
/// 已在监视时返回成功（幂等）。
#[cfg(target_os = "windows")]
pub fn start_watching() -> Result<(), String> {
    use windows::Devices::Lights::LampArray;

    if WATCHING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }

    let selector =
        LampArray::GetDeviceSelector().map_err(|e| format!("灯效设备选择器取不到: {e}"))?;
    let watcher = DeviceInformation::CreateWatcherAqsFilter(&selector)
        .map_err(|e| format!("设备监视器创建失败: {e}"))?;

    let added = watcher
        .Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
            |_, info| {
                if let Some(info) = info {
                    add_device(info);
                }
                Ok(())
            },
        ))
        .map_err(|e| format!("设备接入事件注册失败: {e}"))?;
    let removed = watcher
        .Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(
            |_, update| {
                if let Some(update) = update {
                    remove_device(update);
                }
                Ok(())
            },
        ))
        .map_err(|e| format!("设备移除事件注册失败: {e}"))?;

    watcher.Start().map_err(|e| {
        WATCHING.store(false, Ordering::SeqCst);
        format!("设备监视启动失败: {e}")
    })?;

    let mut guard = watcher_slot().lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(WatcherEntry {
        watcher,
        added,
        removed,
    });
    Ok(())
}

/// 非 Windows 平台无灯效设备。
#[cfg(not(target_os = "windows"))]
pub fn start_watching() -> Result<(), String> {
    Err("非 Windows 平台无灯效设备".to_string())
}

/// 停止设备监视并释放设备句柄。
pub fn stop_watching() {
    #[cfg(target_os = "windows")]
    {
        if !WATCHING.swap(false, Ordering::SeqCst) {
            return;
        }
        if let Ok(mut slot) = watcher_slot().lock() {
            if let Some(entry) = slot.as_ref() {
                let _ = entry.watcher.RemoveAdded(entry.added);
                let _ = entry.watcher.RemoveRemoved(entry.removed);
                let _ = entry.watcher.Stop();
            }
            *slot = None;
        }
        if let Ok(mut guard) = playlists_slot().lock() {
            for (_, playlist) in guard.iter() {
                let _ = playlist.Stop();
            }
            guard.clear();
        }
        if let Ok(mut guard) = devices_slot().lock() {
            guard.clear();
        }
    }
}

/// 设备接入：取设备句柄并加入句柄表。
#[cfg(target_os = "windows")]
fn add_device(info: &DeviceInformation) {
    use windows::Devices::Lights::LampArray;

    let Ok(id) = info.Id() else {
        return;
    };
    let Ok(operation) = LampArray::FromIdAsync(&id) else {
        return;
    };
    // FromIdAsync 是异步操作：等待其完成。
    let Ok(lamp) = operation.get() else {
        return;
    };
    let name = info.Name().map(|n| n.to_string()).unwrap_or_default();
    let kind = lamp
        .LampArrayKind()
        .map(|k| format!("{:?}", k.0))
        .unwrap_or_default();
    let id_text = id.to_string();

    if let Ok(mut guard) = devices_slot().lock() {
        if guard.iter().any(|entry| entry.id == id_text) {
            return;
        }
        guard.push(DeviceEntry {
            id: id_text,
            name,
            lamp,
            kind,
        });
    }
}

/// 设备移除：从句柄表中删除。
#[cfg(target_os = "windows")]
fn remove_device(update: &DeviceInformationUpdate) {
    let Ok(id) = update.Id() else {
        return;
    };
    let id_text = id.to_string();
    if let Ok(mut guard) = devices_slot().lock() {
        guard.retain(|entry| entry.id != id_text);
    }
}

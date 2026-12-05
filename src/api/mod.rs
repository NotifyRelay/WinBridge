//! UniFFI 导出层。
//!
//! Kotlin 绑定由 gobley-uniffi-bindgen 生成；本层只做类型映射，业务逻辑位于各领域模块
//! （`media` / `notifications` / `audio` / `share`）。

use std::sync::Arc;

/// 平台侧的日志接收者。
///
/// 每条记录可能在采集线程、音频交付线程或调用线程上触发。
#[uniffi::export(callback_interface)]
pub trait LogSink: Send + Sync {
    /// 一条日志；`level` 为 `log::Level` 的数值（1=Error、2=Warn、3=Info、4=Debug、5=Trace）。
    fn on_log(&self, level: i32, message: String);
}

/// 本机通知。
#[derive(uniffi::Record)]
pub struct LocalNotification {
    /// 系统通知 id（u32 的十进制字符串）。
    pub id: String,
    /// 应用显示名。
    pub app_name: String,
    /// 应用标识：优先 AUMID，其次包族名。
    pub app_package: String,
    pub title: String,
    pub text: String,
    /// 应用图标原始字节（PNG/JPEG）；取不到时为空。
    pub icon: Vec<u8>,
}

/// 一次系统媒体会话快照。
#[derive(uniffi::Record)]
pub struct MediaSnapshot {
    pub title: String,
    pub artist: String,
    /// 播放位置（毫秒）。
    pub position_ms: i64,
    /// 总时长（毫秒）。
    pub duration_ms: i64,
    /// 播放状态。
    pub playback_status: crate::media::PlaybackStatus,
    /// 持有会话的应用 User Model ID；取不到时为空串。
    pub source_app_id: String,
    /// 封面原始字节（通常为 JPEG/PNG）；无封面时为空。
    pub cover: Vec<u8>,
}

/// 平台能力读写的失败。
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum WinBridgeError {
    /// 原生层返回的描述
    #[error("{detail}")]
    Native {
        /// 原生错误描述
        detail: String,
    },
}

impl WinBridgeError {
    fn native(detail: impl Into<String>) -> Self {
        Self::Native { detail: detail.into() }
    }
}

/// Windows 原生能力入口。
#[derive(uniffi::Object)]
pub struct WinBridge;

#[uniffi::export]
impl WinBridge {
    /// 创建入口。
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        crate::logging::init();
        Arc::new(Self)
    }

    /// 安装日志接收者。
    ///
    /// 首次安装后不再替换：`log` 的全局 logger 与回调槽位都只生效一次。
    pub fn set_log_sink(&self, sink: Box<dyn LogSink>) {
        crate::logging::init();
        crate::logging::install_sink(sink);
    }

    // ===== 系统媒体会话 =====

    /// 读取当前本机媒体会话；无会话时返回 `None`。
    pub fn media_snapshot(&self) -> Option<MediaSnapshot> {
        crate::media::snapshot().map(|s| MediaSnapshot {
            title: s.title,
            artist: s.artist,
            position_ms: s.position_ms,
            duration_ms: s.duration_ms,
            playback_status: s.playback_status,
            source_app_id: s.source_app_id,
            cover: s.cover,
        })
    }

    // ===== 本机通知 =====

    /// 读取当前全部本机通知。
    ///
    /// 未授权或枚举失败时返回错误，调用方可重试。
    pub fn list_notifications(&self) -> Result<Vec<LocalNotification>, WinBridgeError> {
        let items = crate::notifications::list().map_err(WinBridgeError::native)?;
        Ok(items
            .into_iter()
            .map(|n| LocalNotification {
                id: n.id,
                app_name: n.app_name,
                app_package: n.app_package,
                title: n.title,
                text: n.text,
                icon: n.icon,
            })
            .collect())
    }

    /// 发送一条本机 Toast 提示。
    ///
    /// 返回是否交给系统通知队列；未授权、非 Windows 或系统拒绝时不抛异常，返回 false。
    pub fn show_notification(&self, title: String, text: String) -> bool {
        crate::notifications::show(&title, &text)
    }

    /// 发送或更新一条带进度条的传输通知。
    ///
    /// `tag` 相同的通知覆盖前一条；`progress` 为 null 且 `indeterminate` 为 false 时不显示进度条。
    pub fn show_transfer_notification(
        &self,
        tag: String,
        title: String,
        text: String,
        progress: Option<f64>,
        indeterminate: bool,
        value_string: String,
    ) -> bool {
        crate::notifications::show_transfer(
            &tag,
            &title,
            &text,
            progress,
            indeterminate,
            &value_string,
        )
    }

    // ===== 系统声音采集 =====

    /// 启动系统声音采集。
    ///
    /// `sink` 在独立交付线程被调用，参数为 16 位小端交错 PCM。
    /// 已在运行时返回成功（幂等），打开设备失败时返回错误。
    pub fn start_audio_capture(&self, sink: Box<dyn crate::audio::PcmSink>) -> Result<(), WinBridgeError> {
        if crate::audio::start(sink) != 0 {
            return Err(WinBridgeError::native("打开系统声音采集失败"));
        }
        Ok(())
    }

    /// 停止系统声音采集。
    pub fn stop_audio_capture(&self) {
        crate::audio::stop();
    }

    /// 采集是否运行中。
    pub fn is_audio_capturing(&self) -> bool {
        crate::audio::is_running()
    }

    // ===== 主板 ARGB 控制器 =====

    /// 主板 ARGB 控制器列表。
    pub fn argb_devices(&self) -> Vec<ArgbDevice> {
        crate::argb::list_devices()
            .into_iter()
            .map(|device| ArgbDevice {
                id: device.id,
                name: device.name,
                lamp_count: device.lamp_count,
                header_count: device.header_count,
                leds_per_header: device.leds_per_header,
            })
            .collect()
    }

    /// 打开主板 ARGB 控制器。
    pub fn open_argb_device(&self, device_id: String) -> Result<(), WinBridgeError> {
        crate::argb::open(&device_id).map_err(WinBridgeError::native)
    }

    /// 关闭主板 ARGB 控制器。
    pub fn close_argb_device(&self) {
        crate::argb::close();
    }

    /// 写入指定灯珠槽位的颜色。
    pub fn set_argb_led_color(
        &self,
        device_id: String,
        index: u32,
        r: u8,
        g: u8,
        b: u8,
    ) -> bool {
        crate::argb::set_led_color(&device_id, index as usize, r, g, b)
    }

    /// 把整帧颜色写入帧缓冲。
    ///
    /// 颜色按槽位顺序给出；写帧线程负责下发。
    pub fn set_argb_frame_colors(
        &self,
        device_id: String,
        colors: Vec<LampColor>,
    ) -> bool {
        let rgb = colors
            .into_iter()
            .map(|color| (color.r, color.g, color.b))
            .collect();
        crate::argb::set_frame_colors(&device_id, rgb)
    }

    /// 立即下发一帧。
    pub fn flush_argb_frame(&self, device_id: String) -> bool {
        crate::argb::flush(&device_id)
    }

    // ===== 动态光效 =====

    /// 灯效设备列表。
    pub fn lighting_devices(&self) -> Vec<LampDevice> {
        crate::lighting::list_devices()
            .into_iter()
            .map(|device| LampDevice {
                id: device.id,
                name: device.name,
                available: device.available,
                lamp_count: device.lamp_count,
                kind: device.kind,
                vendor_id: device.vendor_id,
                product_id: device.product_id,
                bounding_box_width: device.bounding_box[0],
                bounding_box_height: device.bounding_box[1],
                bounding_box_depth: device.bounding_box[2],
            })
            .collect()
    }

    /// 指定设备的灯珠布局。
    ///
    /// 每颗灯珠给出序号、平面坐标、用途掩码与各通道级数。
    pub fn lighting_lamp_layout(&self, device_id: String) -> Vec<LampInfo> {
        crate::lighting::lamp_layout(&device_id)
            .into_iter()
            .map(|lamp| LampInfo {
                index: lamp.index,
                x: lamp.position[0],
                y: lamp.position[1],
                z: lamp.position[2],
                purposes: lamp.purposes,
                red_level_count: lamp.red_level_count,
                green_level_count: lamp.green_level_count,
                blue_level_count: lamp.blue_level_count,
            })
            .collect()
    }

    /// 启动灯效设备监视；已在监视时返回成功（幂等）。
    pub fn start_lighting_watch(&self) -> Result<(), WinBridgeError> {
        crate::lighting::start_watching().map_err(WinBridgeError::native)
    }

    /// 停止灯效设备监视并释放设备列表。
    pub fn stop_lighting_watch(&self) {
        crate::lighting::stop_watching();
    }

    /// 把颜色下发到指定设备。
    pub fn set_lighting_color(
        &self,
        device_id: String,
        r: u8,
        g: u8,
        b: u8,
    ) -> bool {
        crate::lighting::set_color(&device_id, r, g, b)
    }

    /// 按灯珠下标下发逐灯颜色到指定设备。
    ///
    /// 颜色与下标须等长；长度不符时整批不生效。
    pub fn set_lighting_colors_for_indices(
        &self,
        device_id: String,
        colors: Vec<LampColor>,
        indices: Vec<i32>,
    ) -> bool {
        let rgb = colors
            .into_iter()
            .map(|color| (color.r, color.g, color.b))
            .collect();
        crate::lighting::set_colors_for_indices(&device_id, rgb, indices)
    }

    /// 设置指定设备的亮度（0.0~1.0）。
    pub fn set_lighting_brightness(
        &self,
        device_id: String,
        level: f64,
    ) -> bool {
        crate::lighting::set_brightness(&device_id, level)
    }

    /// 关闭指定设备的灯效。
    pub fn turn_off_lighting(&self, device_id: String) -> bool {
        crate::lighting::turn_off(&device_id)
    }

    /// 在指定设备上启动彩虹效果。
    pub fn start_lighting_rainbow(&self, device_id: String) -> bool {
        crate::lighting::start_rainbow(&device_id)
    }

    /// 在指定设备上启动闪烁效果。
    pub fn start_lighting_blink(
        &self,
        device_id: String,
        r: u8,
        g: u8,
        b: u8,
    ) -> bool {
        crate::lighting::start_blink(&device_id, r, g, b)
    }

    /// 停止指定设备的灯效。
    pub fn stop_lighting_effects(&self, device_id: String) {
        crate::lighting::stop_effects(&device_id);
    }

    /// 按区域取屏幕平均色。
    ///
    /// 每个区域给出左上角坐标与宽高，坐标与尺寸以抓取分辨率（160×90）计。
    /// 返回值与区域一一对应；抓取失败时返回空列表。
    pub fn sample_screen_colors(&self, regions: Vec<ScreenRegion>) -> Vec<ScreenColor> {
        let Some(frame) = crate::screen::capture_frame() else {
            return Vec::new();
        };
        regions
            .iter()
            .map(|region| {
                let (r, g, b) = frame.average_color(
                    region.x,
                    region.y,
                    region.width,
                    region.height,
                );
                ScreenColor { r, g, b }
            })
            .collect()
    }

    /// 抓取屏幕主色。
    ///
    /// 抓取失败时返回 None。
    pub fn capture_screen_color(&self) -> Option<ScreenColor> {
        crate::screen::capture_color().map(|color| ScreenColor {
            r: color.r,
            g: color.g,
            b: color.b,
        })
    }



    // ===== 电源状态 =====

    /// 读取当前电源状态；读取失败时返回错误。
    pub fn power_status(&self) -> Result<PowerStatus, WinBridgeError> {
        crate::power::read().map(|status| PowerStatus {
            percent: status.percent,
            charging: status.charging,
        }).ok_or_else(|| WinBridgeError::native("读取电源状态失败"))
    }

    /// 启动电源状态监听；已在运行时返回成功（幂等）。
    ///
    /// `sink` 在独立交付线程被调用，参数为新的状态快照。
    pub fn start_power_watch(&self, sink: Box<dyn PowerStatusSink>) -> Result<(), WinBridgeError> {
        crate::power::start(sink).map_err(WinBridgeError::native)
    }

    /// 停止电源状态监听。
    pub fn stop_power_watch(&self) {
        crate::power::stop();
    }

    // ===== 会话锁屏 =====

    /// 会话是否已锁屏。
    ///
    /// 判据：能否打开输入桌面 `Default`；锁屏后输入桌面被系统切换到 `Winlogon`。
    pub fn is_session_locked(&self) -> bool {
        crate::session::is_locked()
    }

    // ===== 媒体控制 =====

    /// 下发一条媒体控制指令。
    ///
    /// 优先对当前会话调用其控制接口，会话不支持时回退为注入系统媒体键。
    pub fn send_media_control(&self, action: MediaKey) -> bool {
        crate::media_control::send(action)
    }

    // ===== 键盘钩子 =====

    /// 启动全局低级键盘钩子；已在运行时返回成功（幂等）。
    ///
    /// `sink` 在独立交付线程被调用。钩子回调只入队，
    /// 系统输入路径上不做任何耗时工作。
    pub fn start_keyboard_hook(&self, sink: Box<dyn KeyEventSink>) -> Result<(), WinBridgeError> {
        crate::keyboard::start(sink).map_err(WinBridgeError::native)
    }

    /// 停止键盘钩子。
    pub fn stop_keyboard_hook(&self) {
        crate::keyboard::stop();
    }

    /// 取按键的当前锁定状态（切换键）。
    pub fn is_key_toggled(&self, key: String) -> bool {
        crate::keyboard::is_toggled(&key)
    }

    /// 取按键的当前物理按下状态（全局异步真值）。
    pub fn is_key_async_down(&self, key: String) -> bool {
        crate::keyboard::is_async_down(&key)
    }

    /// 采集流格式：`(采样率, 声道数)`；未运行时为 `(0, 0)`。
    pub fn audio_capture_format(&self) -> AudioFormat {
        let (sample_rate, channels) = crate::audio::format();
        AudioFormat {
            sample_rate,
            channels,
        }
    }
}

/// 采集流格式。
#[derive(uniffi::Record)]
pub struct AudioFormat {
    /// 采样率（Hz）。
    pub sample_rate: i32,
    /// 声道数。
    pub channels: i32,
}

/// 本机电源状态。
#[derive(uniffi::Record)]
pub struct PowerStatus {
    /// 剩余电量百分比（0-100）。
    pub percent: u8,
    /// 是否处于充电状态。
    pub charging: bool,
}

/// 电源状态变化的接收者。
///
/// `on_change` 在独立交付线程被调用（非系统回调线程），参数为新的状态快照。
#[uniffi::export(callback_interface)]
pub trait PowerStatusSink: Send + Sync {
    /// 电源状态已变化。
    fn on_change(&self, percent: u8, charging: bool);
}

/// 一个按键事件。
#[derive(uniffi::Record)]
pub struct KeyEvent {
    /// 物理键位标识：键名（如 `A`、`Digit1`）或 `unknown:<码>`。
    pub key: String,
    /// 是否为按下（false 为抬起）。
    pub is_down: bool,
}

/// 按键事件的接收者。
///
/// `on_key` 在独立交付线程被调用（非系统输入线程），
/// 因此可以实现耗时逻辑而不影响系统输入响应。
#[uniffi::export(callback_interface)]
pub trait KeyEventSink: Send + Sync {
    /// 一个按键事件。
    fn on_key(&self, key: String, is_down: bool);
}

/// 媒体控制动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum MediaKey {
    /// 播放与暂停切换。
    PlayPause,
    /// 上一首。
    Previous,
    /// 下一首。
    Next,
}

/// 灯效设备的快照。
#[derive(uniffi::Record)]
pub struct LampDevice {
    /// 设备标识。
    pub id: String,
    /// 设备显示名。
    pub name: String,
    /// 当前是否可控制。
    pub available: bool,
    /// 灯珠数量。
    pub lamp_count: i32,
    /// 设备形态。
    pub kind: String,
    /// 厂商标识。
    pub vendor_id: u16,
    /// 产品标识。
    pub product_id: u16,
    /// 设备整体尺寸。
    pub bounding_box_width: f32,
    /// 设备整体尺寸。
    pub bounding_box_height: f32,
    /// 设备整体尺寸。
    pub bounding_box_depth: f32,
}

/// 一颗灯珠的布局信息。
#[derive(uniffi::Record)]
pub struct LampInfo {
    /// 灯珠序号。
    pub index: i32,
    /// 灯珠在设备平面上的横坐标。
    pub x: f32,
    /// 灯珠在设备平面上的纵坐标。
    pub y: f32,
    /// 灯珠高度。
    pub z: f32,
    /// 灯珠用途掩码。
    pub purposes: u32,
    /// 红色通道级数。
    pub red_level_count: i32,
    /// 绿色通道级数。
    pub green_level_count: i32,
    /// 蓝色通道级数。
    pub blue_level_count: i32,
}


/// 屏幕上的一个矩形区域。
#[derive(uniffi::Record)]
pub struct ScreenRegion {
    /// 左上角横坐标。
    pub x: u32,
    /// 左上角纵坐标。
    pub y: u32,
    /// 区域宽。
    pub width: u32,
    /// 区域高。
    pub height: u32,
}

/// 主板 ARGB 控制器的快照。
#[derive(uniffi::Record)]
pub struct ArgbDevice {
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

/// 屏幕主色。
#[derive(uniffi::Record)]
pub struct ScreenColor {
    /// 红。
    pub r: u8,
    /// 绿。
    pub g: u8,
    /// 蓝。
    pub b: u8,
}


/// 灯珠颜色。
#[derive(uniffi::Record)]
pub struct LampColor {
    /// 红。
    pub r: u8,
    /// 绿。
    pub g: u8,
    /// 蓝。
    pub b: u8,
}

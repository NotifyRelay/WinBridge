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
        Self::Native {
            detail: detail.into(),
        }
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
    /// `tag` 相同的通知原地更新（数据绑定 + `ToastNotifier.Update`）；`progress` 为 null 或 `indeterminate` 为 true 时显示不确定进度。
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
    pub fn start_audio_capture(
        &self,
        sink: Box<dyn crate::audio::PcmSink>,
    ) -> Result<(), WinBridgeError> {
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

    // ===== 电源状态 =====

    /// 读取当前电源状态；读取失败时返回错误。
    pub fn power_status(&self) -> Result<PowerStatus, WinBridgeError> {
        crate::power::read()
            .map(|status| PowerStatus {
                percent: status.percent,
                charging: status.charging,
            })
            .ok_or_else(|| WinBridgeError::native("读取电源状态失败"))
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

    /// 当前已连接的蓝牙设备名称列表。
    pub fn connected_bluetooth_device_names(&self) -> Vec<String> {
        crate::bluetooth::connected_device_names()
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

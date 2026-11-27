//! 系统媒体会话（SMTC）读取。
//!
//! 直读 Windows 的 `GlobalSystemMediaTransportControlsSessionManager`，镜像当前持有
//! 媒体会话的应用；本模块只提供读取所需的取值，不暴露会话对象。

#[cfg(target_os = "windows")]
mod windows;

#[cfg(not(target_os = "windows"))]
mod stub;

/// 会话的播放状态，取值与 Windows `MediaPlaybackStatus` 一一对应。
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PlaybackStatus {
    /// 无播放会话。
    Closed,
    /// 会话已打开但尚未开始播放。
    Opened,
    /// 会话正在切换曲目。
    Changing,
    /// 播放已停止。
    Stopped,
    /// 正在播放。
    Playing,
    /// 已暂停。
    Paused,
}

impl PlaybackStatus {
    /// 由 Windows 枚举的原始数值换算；未知值按 [`PlaybackStatus::Closed`] 处理。
    pub fn from_raw(raw: i32) -> Self {
        match raw {
            1 => Self::Opened,
            2 => Self::Changing,
            3 => Self::Stopped,
            4 => Self::Playing,
            5 => Self::Paused,
            _ => Self::Closed,
        }
    }
}

/// 一次会话读取的结果。
pub struct Snapshot {
    pub title: String,
    pub artist: String,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub playback_status: PlaybackStatus,
    pub source_app_id: String,
    pub cover: Vec<u8>,
}

/// 读取当前会话；无会话时返回 `None`。
pub fn snapshot() -> Option<Snapshot> {
    #[cfg(target_os = "windows")]
    {
        windows::snapshot()
    }

    #[cfg(not(target_os = "windows"))]
    {
        stub::snapshot()
    }
}

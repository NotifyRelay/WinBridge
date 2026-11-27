//! Windows 的 SMTC 读取实现。
//!
//! 会话管理器是进程级单例，首次请求后缓存：`RequestAsync` 需要 COM 单元且耗时，
//! 每轮轮询重新请求会让每秒一次的读取付出可观测的开销。

use std::sync::OnceLock;

use windows::{
    Foundation::TimeSpan,
    Media::Control::GlobalSystemMediaTransportControlsSessionManager,
    Storage::Streams::{DataReader, IRandomAccessStreamWithContentType},
};

use super::{PlaybackStatus, Snapshot};

static MANAGER: OnceLock<GlobalSystemMediaTransportControlsSessionManager> = OnceLock::new();

fn manager() -> Option<&'static GlobalSystemMediaTransportControlsSessionManager> {
    if let Some(m) = MANAGER.get() {
        return Some(m);
    }
    let m = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .ok()?
        .get()
        .ok()?;
    Some(MANAGER.get_or_init(|| m))
}

pub fn snapshot() -> Option<Snapshot> {
    let session = manager()?.GetCurrentSession().ok()?;
    let props = session.TryGetMediaPropertiesAsync().ok()?.get().ok()?;

    let title = props
        .Title()
        .map(|h| h.to_string())
        .unwrap_or_else(|_| "Unknown".to_string());
    let artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();

    let (position_ms, duration_ms) = session
        .GetTimelineProperties()
        .map(|tl| {
            (
                tl.Position().map(ts_to_ms).unwrap_or(0),
                tl.EndTime().map(ts_to_ms).unwrap_or(0),
            )
        })
        .unwrap_or((0, 0));

    let playback_status = session
        .GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .map(|status| PlaybackStatus::from_raw(status.0))
        .unwrap_or(PlaybackStatus::Closed);

    let source_app_id = session
        .SourceAppUserModelId()
        .map(|h| h.to_string())
        .unwrap_or_default();

    Some(Snapshot {
        title,
        artist,
        position_ms,
        duration_ms,
        playback_status,
        source_app_id,
        cover: read_thumbnail_bytes(&props).unwrap_or_default(),
    })
}

fn ts_to_ms(ts: TimeSpan) -> i64 {
    ts.Duration / 10_000
}

/// 当前会话封面的原始字节（通常为 JPEG 或 PNG）。
///
/// 直接返回缩略图流的原始字节，不做解码或转码：调用方按图片字节解析，
/// 与 SMTC 侧提供的编码保持一致。
fn read_thumbnail_bytes(
    props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Option<Vec<u8>> {
    let thumbnail = props.Thumbnail().ok()?;
    let stream: IRandomAccessStreamWithContentType = thumbnail.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    reader.LoadAsync(size as u32).ok()?.get().ok()?;
    let mut buffer = vec![0u8; size as usize];
    reader.ReadBytes(&mut buffer).ok()?;
    Some(buffer)
}

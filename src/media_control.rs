//! 本机媒体控制下发。
//!
//! 优先对当前持有的 SMTC 会话调用其控制接口；会话不存在或不支持该动作时，
//! 回退为注入系统媒体键（`keybd_event`），由当前持有媒体会话的应用响应。

/// 下发一条媒体控制指令。
///
/// 返回是否已交给系统：会话控制成功或媒体键注入成功均为 true。
pub fn send(action: crate::api::MediaKey) -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = action;
        false
    }

    #[cfg(target_os = "windows")]
    {
        if send_via_session(action) {
            return true;
        }
        send_via_media_key(action)
    }
}

/// 对当前会话调用控制接口。
#[cfg(target_os = "windows")]
fn send_via_session(action: crate::api::MediaKey) -> bool {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager;

    // 会话管理器是进程级单例：请求一次并缓存，避免每次控制都付出请求代价。
    static MANAGER: std::sync::OnceLock<Option<GlobalSystemMediaTransportControlsSessionManager>> =
        std::sync::OnceLock::new();
    let manager = MANAGER
        .get_or_init(|| {
            GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                .ok()
                .and_then(|op| op.get().ok())
        })
        .as_ref();

    let Some(manager) = manager else {
        return false;
    };
    let Ok(session) = manager.GetCurrentSession() else {
        return false;
    };

    // 会话控制接口为异步操作：等待其完成并取结果。
    let outcome = match action {
        crate::api::MediaKey::PlayPause => {
            // 播放与暂停各试一次：会话不处于播放态时 TryPlayAsync 才有意义。
            let played = session
                .TryPlayAsync()
                .and_then(|op| op.get())
                .unwrap_or(false);
            if played {
                Some(true)
            } else {
                session.TryPauseAsync().and_then(|op| op.get()).ok()
            }
        }
        crate::api::MediaKey::Previous => {
            session.TrySkipPreviousAsync().and_then(|op| op.get()).ok()
        }
        crate::api::MediaKey::Next => session.TrySkipNextAsync().and_then(|op| op.get()).ok(),
    };

    matches!(outcome, Some(true))
}

/// 以系统媒体键注入指令。
#[cfg(target_os = "windows")]
fn send_via_media_key(action: crate::api::MediaKey) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        keybd_event, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    };

    let (key, extended) = match action {
        crate::api::MediaKey::PlayPause => (0xB3u8, false),
        crate::api::MediaKey::Previous => (0xB1u8, true),
        crate::api::MediaKey::Next => (0xB0u8, true),
    };

    // 媒体键是扩展键：扫描码须带 KEYEVENTF_EXTENDEDKEY，否则系统不识别为媒体键。
    let flags = if extended {
        KEYBD_EVENT_FLAGS(KEYEVENTF_EXTENDEDKEY.0)
    } else {
        KEYBD_EVENT_FLAGS(0)
    };

    // SAFETY: keybd_event 不读写外部缓冲区。
    unsafe {
        keybd_event(key, 0, flags, 0);
        keybd_event(key, 0, KEYBD_EVENT_FLAGS(flags.0 | KEYEVENTF_KEYUP.0), 0);
    }
    true
}

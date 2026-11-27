//! 本机通知采集（WinRT `UserNotificationListener`）。
//!
//! 需在应用清单声明 `User Notification Listener` 能力；实测非打包进程下
//! `RequestAccessAsync` 亦可返回 `Allowed`（用户在系统设置中允许后），
//! 故不依赖稀疏 MSIX 即可工作。
//!
//! 采集为轮询式：WinRT 的 `NotificationChanged` 事件在非 UI 线程上不可靠，
//! 轮询 `GetNotificationsAsync` 并按 id 差分更稳定（与 Windows 端做法一致）。

/// 一条本机通知的采集结果。
#[derive(Clone, Debug)]
pub struct Notification {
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

#[cfg(target_os = "windows")]
mod imp {
    use super::Notification;
    use windows::UI::Notifications::Management::{
        UserNotificationListener, UserNotificationListenerAccessStatus,
    };
    use windows::UI::Notifications::NotificationKinds;

    /// 图标请求边长：与 Windows 侧通知图标尺寸一致。
    const ICON_SIZE: f32 = 48.0;

    /// 获取监听器；未授权时返回错误说明。
    fn listener() -> Result<UserNotificationListener, String> {
        let listener =
            UserNotificationListener::Current().map_err(|e| format!("获取监听器失败: {e}"))?;
        let status = listener
            .RequestAccessAsync()
            .map_err(|e| format!("请求访问失败: {e}"))?
            .get()
            .map_err(|e| format!("等待授权失败: {e}"))?;
        if status != UserNotificationListenerAccessStatus::Allowed {
            return Err(format!("未授权: {status:?}"));
        }
        Ok(listener)
    }

    /// 读取随机访问流的全部字节（图标等小体积资源）。
    fn read_stream_bytes(
        reference: windows::Storage::Streams::RandomAccessStreamReference,
    ) -> Option<Vec<u8>> {
        use windows::Storage::Streams::DataReader;
        let stream = reference.OpenReadAsync().ok()?.get().ok()?;
        let size = stream.Size().ok()?;
        if size == 0 {
            return None;
        }
        let reader = DataReader::CreateDataReader(&stream).ok()?;
        reader.LoadAsync(size as u32).ok()?.get().ok()?;
        let len = reader.UnconsumedBufferLength().ok()? as usize;
        if len == 0 {
            return None;
        }
        let mut buffer = vec![0u8; len];
        reader.ReadBytes(&mut buffer).ok()?;
        Some(buffer)
    }

    /// 读取当前全部 Toast 通知。
    pub fn list() -> Result<Vec<Notification>, String> {
        let listener = listener()?;
        let items = listener
            .GetNotificationsAsync(NotificationKinds::Toast)
            .map_err(|e| format!("枚举通知失败: {e}"))?
            .get()
            .map_err(|e| format!("等待通知列表失败: {e}"))?;

        let mut out = Vec::new();
        let size = items.Size().map_err(|e| format!("读取数量失败: {e}"))?;
        for i in 0..size {
            let item = match items.GetAt(i) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let id = item.Id().map(|v| v.to_string()).unwrap_or_default();
            let app_info = match item.AppInfo() {
                Ok(v) => v,
                Err(_) => continue,
            };
            let aumid = app_info.AppUserModelId().map(|s| s.to_string()).unwrap_or_default();
            let pfn = app_info.PackageFamilyName().map(|s| s.to_string()).unwrap_or_default();
            log::debug!("通知 AppInfo: aumid=[{aumid}] pfn=[{pfn}]");
            let app_package = if !aumid.is_empty() {
                aumid
            } else if !pfn.is_empty() {
                pfn
            } else {
                String::new()
            };
            let display_info = app_info.DisplayInfo().ok();
            let app_name = display_info
                .as_ref()
                .and_then(|d| d.DisplayName().ok())
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| app_package.clone());
            // 应用图标：DisplayInfo.GetLogo 返回 IRandomAccessStreamReference，读出原始字节
            let icon = display_info
                .as_ref()
                .and_then(|d| {
                    d.GetLogo(windows::Foundation::Size {
                        Width: ICON_SIZE,
                        Height: ICON_SIZE,
                    })
                    .ok()
                })
                .and_then(read_stream_bytes)
                .unwrap_or_default();

            // 标题取绑定的第一个文本，其余文本按行拼接为内容
            let mut title = String::new();
            let mut text = String::new();
            if let Ok(notification) = item.Notification() {
                if let Ok(visual) = notification.Visual() {
                    if let Ok(bindings) = visual.Bindings() {
                        if let Ok(count) = bindings.Size() {
                            if count > 0 {
                                if let Ok(binding) = bindings.GetAt(0) {
                                    if let Ok(elements) = binding.GetTextElements() {
                                        let n = elements.Size().unwrap_or(0);
                                        for j in 0..n {
                                            let Ok(el) = elements.GetAt(j) else { continue };
                                            let t = el.Text().map(|s| s.to_string()).unwrap_or_default();
                                            if t.trim().is_empty() {
                                                continue;
                                            }
                                            if j == 0 {
                                                title = t;
                                            } else if text.is_empty() {
                                                text = t;
                                            } else {
                                                text.push('\n');
                                                text.push_str(&t);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            out.push(Notification {
                id,
                app_name,
                app_package,
                title,
                text,
                icon,
            });
        }
        Ok(out)
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::Notification;

    pub fn list() -> Result<Vec<Notification>, String> {
        Err("非 Windows 平台不支持本机通知采集".to_string())
    }
}

/// 读取当前全部本机通知。
pub fn list() -> Result<Vec<Notification>, String> {
    imp::list()
}

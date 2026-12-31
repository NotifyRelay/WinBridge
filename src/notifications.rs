//! 本机通知采集（WinRT `UserNotificationListener`）与提示发送（Toast）。
//!
//! 采集需在应用清单声明 `User Notification Listener` 能力；实测非打包进程下
//! `RequestAccessAsync` 亦可返回 `Allowed`（用户在系统设置中允许后），
//! 故不依赖稀疏 MSIX 即可工作。
//!
//! 采集为轮询式：WinRT 的 `NotificationChanged` 事件在非 UI 线程上不可靠，
//! 轮询 `GetNotificationsAsync` 并按 id 差分更稳定（与 Windows 端做法一致）。
//!
//! 发送在调用线程临时进入 COM 单元后投递：普通提示构造 ToastGeneric XML 交给
//! `ToastNotifier.Show`；传输通知带数据绑定，首次 Show 之后用
//! `ToastNotifier.Update` 原地改进度，平台侧只拿布尔结果；系统是否真正弹出不受本库保证。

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
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;

    use super::Notification;
    use windows::core::HSTRING;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
    use windows::UI::Notifications::Management::{
        UserNotificationListener, UserNotificationListenerAccessStatus,
    };
    use windows::UI::Notifications::{
        NotificationData, NotificationKinds, NotificationUpdateResult, ToastNotification,
        ToastNotificationManager, ToastNotifier,
    };

    /// 图标请求边长：与 Windows 侧通知图标尺寸一致。
    const ICON_SIZE: f32 = 48.0;

    /// 传输通知的绑定键：XML 占位符与 `NotificationData` 的键必须同名。
    const KEY_TITLE: &str = "transferTitle";
    const KEY_TEXT: &str = "transferText";
    const KEY_PROGRESS: &str = "transferProgress";
    const KEY_LABEL: &str = "transferLabel";

    /// 带数据绑定的 Toast 内容：首帧与后续更新共用同一份模板。
    const TRANSFER_MARKUP: &str = concat!(
        "<text>{transferTitle}</text><text>{transferText}</text>",
        "<progress value=\"{transferProgress}\" valueStringOverride=\"{transferLabel}\" />"
    );

    /// 串行化 Show/Update：并发的首次事件会各自 Show，留下两条同 tag 通知。
    static SHOW_LOCK: Mutex<()> = Mutex::new(());

    /// `NotificationData` 的序号：系统按序号丢弃乱序送达的更新。
    static SEQUENCE: AtomicU32 = AtomicU32::new(1);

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
            let aumid = app_info
                .AppUserModelId()
                .map(|s| s.to_string())
                .unwrap_or_default();
            let pfn = app_info
                .PackageFamilyName()
                .map(|s| s.to_string())
                .unwrap_or_default();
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
                                            let t = el
                                                .Text()
                                                .map(|s| s.to_string())
                                                .unwrap_or_default();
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

    /// 发送一条 Toast 提示；返回是否交给系统通知队列。
    pub fn show(title: &str, text: &str) -> bool {
        show_plain(title, text)
    }

    /// 发送或更新一条带进度条的传输通知。
    ///
    /// 通知带数据绑定：首次 `Show` 之后只用 `ToastNotifier.Update` 改绑定值。
    /// 同 tag 重新 `Show` 会让旧横幅先收起再弹新横幅，进度更新必须走 `Update`。
    pub fn show_transfer(
        tag: &str,
        title: &str,
        text: &str,
        progress: Option<f64>,
        indeterminate: bool,
        value_string: &str,
    ) -> bool {
        if tag.is_empty() {
            return show_plain(title, text);
        }
        let value = if indeterminate { None } else { progress };
        show_transfer_with(tag, title, text, value, value_string)
    }

    /// 普通提示：无进度条、无更新语义，每次都是新通知。
    fn show_plain(title: &str, text: &str) -> bool {
        init_com();
        // XML 先转义再拼接，标题与正文中的特殊字符不会改变模板结构。
        let xml = format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
            escape_xml(title),
            escape_xml(text),
        );
        let notification = match toast_from_xml(&xml) {
            Ok(notification) => notification,
            Err(e) => {
                log::warn!("构造 Toast 失败: {}", e.message());
                return false;
            }
        };
        let Some(notifier) = notifier() else {
            return false;
        };
        match notifier.Show(&notification) {
            Ok(()) => true,
            Err(e) => {
                log::warn!("发送 Toast 失败: {}", e.message());
                false
            }
        }
    }

    /// 传输通知：Show 一次带数据绑定的通知，之后原地更新绑定值。
    fn show_transfer_with(
        tag: &str,
        title: &str,
        text: &str,
        progress: Option<f64>,
        label: &str,
    ) -> bool {
        let _guard = SHOW_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        init_com();
        let Some(notifier) = notifier() else {
            return false;
        };
        let data = match transfer_data(title, text, progress, label) {
            Ok(data) => data,
            Err(e) => {
                log::warn!("构造通知数据失败: {}", e.message());
                return false;
            }
        };
        let tag = HSTRING::from(tag);

        // 已有同 tag 通知：只改绑定值，系统原地刷新，不重建横幅
        match notifier.UpdateWithTag(&data, &tag) {
            Ok(result) if result == NotificationUpdateResult::Succeeded => return true,
            Ok(result) => log::debug!("传输通知更新未生效: {result:?}，改为重建"),
            Err(e) => log::warn!("更新传输通知失败: {}，改为重建", e.message()),
        }

        // 首次或通知已被系统清除：Show 带绑定占位符的通知，随后补一次 Update 填值
        let xml = format!(
            "<toast><visual><binding template=\"ToastGeneric\">{TRANSFER_MARKUP}</binding></visual></toast>"
        );
        let result = (|| -> windows::core::Result<()> {
            let notification = toast_from_xml(&xml)?;
            notification.SetTag(&tag)?;
            notification.SetData(&data)?;
            notifier.Show(&notification)
        })();
        match result {
            Ok(()) => {
                // 部分系统版本不把 Show 时携带的数据应用到首帧；序号递增，避免这次刷新被判为过期
                if let Ok(refreshed) = transfer_data(title, text, progress, label) {
                    let _ = notifier.UpdateWithTag(&refreshed, &tag);
                }
                true
            }
            Err(e) => {
                log::warn!("发送传输通知失败: {}", e.message());
                false
            }
        }
    }

    /// 进入 COM 多线程单元：通知 API 是 WinRT，已初始化时忽略结果。
    fn init_com() {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
    }

    /// 取 Toast 通知器；未打包运行（无应用标识）时系统拒绝创建。
    fn notifier() -> Option<ToastNotifier> {
        ToastNotificationManager::CreateToastNotifier().ok()
    }

    /// 由 XML 文本构造 Toast 通知对象。
    fn toast_from_xml(xml: &str) -> windows::core::Result<ToastNotification> {
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(xml))?;
        ToastNotification::CreateToastNotification(&document)
    }

    /// 传输通知的数据绑定内容。
    fn transfer_data(
        title: &str,
        text: &str,
        progress: Option<f64>,
        label: &str,
    ) -> windows::core::Result<NotificationData> {
        let data = NotificationData::new()?;
        let values = data.Values()?;
        let progress = match progress {
            Some(value) => format!("{:.4}", value.clamp(0.0, 1.0)),
            None => "indeterminate".to_string(),
        };
        values.Insert(&HSTRING::from(KEY_TITLE), &HSTRING::from(title))?;
        values.Insert(&HSTRING::from(KEY_TEXT), &HSTRING::from(text))?;
        values.Insert(&HSTRING::from(KEY_PROGRESS), &HSTRING::from(progress))?;
        values.Insert(&HSTRING::from(KEY_LABEL), &HSTRING::from(label))?;
        data.SetSequenceNumber(SEQUENCE.fetch_add(1, Ordering::Relaxed))?;
        Ok(data)
    }

    /// 按 XML 文本节点的转义规则替换五个预定义实体。
    fn escape_xml(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        for ch in raw.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '\"' => out.push_str("&quot;"),
                '\'' => out.push_str("&apos;"),
                _ => out.push(ch),
            }
        }
        out
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::Notification;

    pub fn list() -> Result<Vec<Notification>, String> {
        Err("非 Windows 平台不支持本机通知采集".to_string())
    }

    pub fn show(_title: &str, _text: &str) -> bool {
        false
    }

    pub fn show_transfer(
        _tag: &str,
        _title: &str,
        _text: &str,
        _progress: Option<f64>,
        _indeterminate: bool,
        _value_string: &str,
    ) -> bool {
        false
    }
}

/// 读取当前全部本机通知。
pub fn list() -> Result<Vec<Notification>, String> {
    imp::list()
}

/// 发送一条本机 Toast 提示；非 Windows 或未交给系统通知队列时返回 false。
pub fn show(title: &str, text: &str) -> bool {
    imp::show(title, text)
}

/// 发送或更新一条带进度条的传输通知。
pub fn show_transfer(
    tag: &str,
    title: &str,
    text: &str,
    progress: Option<f64>,
    indeterminate: bool,
    value_string: &str,
) -> bool {
    imp::show_transfer(tag, title, text, progress, indeterminate, value_string)
}

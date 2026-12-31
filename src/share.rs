//! 共享目标激活参数读取。
//!
//! 以 `windows.shareTarget` 扩展注册的应用在共享面板被选中时，由系统启动进程并把
//! `ShareTargetActivatedEventArgs` 放进本次进程的激活上下文。该上下文每个进程只能取一次，
//! 读取入口是带包标识应用可用的 `AppInstance.GetActivatedEventArgs`（Windows 10 2004 起）。
//!
//! 取到的内容统一折算成路径：文件用其原始路径，文本、链接与位图写进系统临时目录。

#[cfg(target_os = "windows")]
mod imp {
    use windows::core::{Interface, HSTRING};
    use windows::ApplicationModel::Activation::{ActivationKind, ShareTargetActivatedEventArgs};
    use windows::ApplicationModel::AppInstance;
    use windows::ApplicationModel::DataTransfer::{DataPackageView, StandardDataFormats};
    use windows::Foundation::Collections::IVectorView;
    use windows::Storage::StorageFile;
    use windows::Storage::Streams::DataReader;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    /// 文本与位图的落盘目录名（位于系统临时目录下）。
    const TEMP_DIR: &str = "notifyrelay-share";

    /// 读本次进程的共享内容，多路径以换行分隔；非共享激活时为空串，读取失败时以 `!` 开头。
    pub fn take() -> String {
        // 激活上下文经 WinRT 属性提供，读取线程必须处于 COM 单元中；
        // 线程已初始化或已属于其它单元时忽略结果，继续读取
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let args = match AppInstance::GetActivatedEventArgs() {
            Ok(v) => v,
            Err(e) => return format!("!取激活参数失败: {}", e.message()),
        };
        let kind = match args.Kind() {
            Ok(v) => v,
            Err(e) => return format!("!取激活类型失败: {}", e.message()),
        };
        log::debug!("激活类型: {}", kind.0);
        if kind != ActivationKind::ShareTarget {
            return String::new();
        }
        let data = match args.cast::<ShareTargetActivatedEventArgs>() {
            Ok(v) => v,
            Err(e) => return format!("!转换共享激活参数失败: {}", e.message()),
        };
        let operation = match data.ShareOperation() {
            Ok(v) => v,
            Err(e) => return format!("!取共享操作失败: {}", e.message()),
        };
        let view = match operation.Data() {
            Ok(v) => v,
            Err(e) => return format!("!取共享数据失败: {}", e.message()),
        };

        let mut paths = Vec::new();
        collect_files(&view, &mut paths);
        // 文件优先：其余格式只在没有可发送文件时补位，避免同一批内容重复发送
        if paths.is_empty() {
            write_text(&view, &mut paths);
            write_link(&view, &mut paths);
            write_bitmap(&view, &mut paths);
        }
        log::debug!("共享内容路径数: {}", paths.len());
        if paths.is_empty() {
            let _ = operation.ReportError(&HSTRING::from("没有可发送的内容"));
            return String::new();
        }
        paths.join("\n")
    }

    /// 数据视图是否含指定格式。
    fn has_format(view: &DataPackageView, format: windows::core::Result<HSTRING>) -> bool {
        let Ok(name) = format else { return false };
        view.Contains(&name).unwrap_or(false)
    }

    /// 取 StorageItems 中各项的本地路径。
    fn collect_files(view: &DataPackageView, out: &mut Vec<String>) {
        if !has_format(view, StandardDataFormats::StorageItems()) {
            return;
        }
        let Ok(op) = view.GetStorageItemsAsync() else {
            return;
        };
        let Ok(items) = op.get() else { return };
        push_files(&items, out);
    }

    fn push_files(items: &IVectorView<windows::Storage::IStorageItem>, out: &mut Vec<String>) {
        for item in items {
            let Ok(file) = item.cast::<StorageFile>() else {
                continue;
            };
            let Ok(path) = file.Path() else { continue };
            out.push(path.to_string_lossy());
        }
    }

    /// 把共享文本写成临时 `.txt`。
    fn write_text(view: &DataPackageView, out: &mut Vec<String>) {
        if !has_format(view, StandardDataFormats::Text()) {
            return;
        }
        let Ok(op) = view.GetTextAsync() else { return };
        let Ok(text) = op.get() else { return };
        if let Some(path) = write_bytes(text.to_string_lossy().as_bytes(), "txt", out.len()) {
            out.push(path);
        }
    }

    /// 把共享链接写成临时 `.url`。
    fn write_link(view: &DataPackageView, out: &mut Vec<String>) {
        if !has_format(view, StandardDataFormats::WebLink()) {
            return;
        }
        let Ok(op) = view.GetWebLinkAsync() else {
            return;
        };
        let Ok(uri) = op.get() else { return };
        let Ok(text) = uri.AbsoluteUri() else { return };
        if let Some(path) = write_bytes(text.to_string_lossy().as_bytes(), "url", out.len()) {
            out.push(path);
        }
    }

    /// 把共享位图写成临时 `.png`。
    fn write_bitmap(view: &DataPackageView, out: &mut Vec<String>) {
        if !has_format(view, StandardDataFormats::Bitmap()) {
            return;
        }
        let Ok(op) = view.GetBitmapAsync() else {
            return;
        };
        let Ok(reference) = op.get() else { return };
        let Ok(op) = reference.OpenReadAsync() else {
            return;
        };
        let Ok(stream) = op.get() else { return };
        let Ok(size) = stream.Size() else { return };
        // 位图有大小上限：共享面板可能给出远超通道能力的图像
        if size == 0 || size > 64 * 1024 * 1024 {
            log::warn!("共享位图大小不可用: {}", size);
            return;
        }
        let Ok(reader) = DataReader::CreateDataReader(&stream) else {
            return;
        };
        let Ok(op) = reader.LoadAsync(size as u32) else {
            return;
        };
        if op.get().is_err() {
            return;
        }
        let mut bytes = vec![0u8; size as usize];
        if reader.ReadBytes(&mut bytes).is_err() {
            return;
        }
        if let Some(path) = write_bytes(&bytes, "png", out.len()) {
            out.push(path);
        }
    }

    /// 在临时目录落一个文件；失败时返回 None。
    fn write_bytes(bytes: &[u8], ext: &str, index: usize) -> Option<String> {
        let dir = std::env::temp_dir().join(TEMP_DIR);
        std::fs::create_dir_all(&dir).ok()?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis();
        let path = dir.join(format!("{stamp}-{index}.{ext}"));
        std::fs::write(&path, bytes).ok()?;
        Some(path.to_string_lossy().to_string())
    }
}

/// 取本次进程的共享内容路径，换行分隔。
///
/// 非 Windows 平台无共享面板，恒为空串。
pub fn take_shared_paths() -> String {
    #[cfg(target_os = "windows")]
    {
        imp::take()
    }
    #[cfg(not(target_os = "windows"))]
    {
        String::new()
    }
}

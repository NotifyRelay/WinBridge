//! 共享目标激活参数读取。
//!
//! 打包的 Win32 应用由系统以 `ShareTargetActivatedEventArgs` 交付共享内容。
//! 该类型位于 Windows App SDK 的 `Microsoft.Windows.AppLifecycle` 元数据，
//! 绑定由 `build.rs` 依据 `WINDOWS_APPSDK_METADATA` 指向的 winmd 生成。
//!
//! 读取流程：`AppInstance.GetCurrent().GetActivatedEventArgs()` 取激活类型，
//! 为共享目标时把 `DataPackageView` 的文件、文本、链接与位图落成临时文件，
//! 以换行分隔的路径串返回。

use std::path::PathBuf;

#[cfg(target_os = "windows")]
mod imp {
    use super::PathBuf;
    use windows::ApplicationModel::DataTransfer::{DataPackageView, StandardDataFormats};
    use windows::Foundation::Collections::IVectorView;
    use windows::Storage::StorageFile;
    use windows::Storage::Streams::DataReader;
    use windows::core::{HSTRING, IInspectable, Interface};

    include!(concat!(env!("OUT_DIR"), "/applifecycle.rs"));

    /// Windows App SDK 的共享目标激活参数由元数据给出。
    use Windows::AppLifecycle;

    /// 从当前激活参数取共享内容。
    pub fn take_share() -> Option<String> {
        let args = AppLifecycle::AppInstance::GetCurrent()
            .ok()?
            .GetActivatedEventArgs()
            .ok()?;
        if args.Kind().ok()? != AppLifecycle::ExtendedActivationKind::ShareTarget {
            return None;
        }
        let data = args.Data().ok()?;
        let data = data
            .cast::<windows::ApplicationModel::Activation::ShareTargetActivatedEventArgs>()
            .ok()?;
        let view = data.ShareOperation().ok()?.Data().ok()?;
        let mut paths = Vec::new();
        collect_files(&view, &mut paths);
        if paths.is_empty() {
            write_text(&view, StandardDataFormats::Text, "txt", &mut paths);
            write_text(&view, StandardDataFormats::WebLink, "url", &mut paths);
            write_bitmap(&view, &mut paths);
        }
        if paths.is_empty() {
            return None;
        }
        Some(paths.join("\n"))
    }

    /// 判断数据视图是否含指定格式。
    fn has_format(
        view: &DataPackageView,
        format: fn() -> windows::core::Result<HSTRING>,
    ) -> bool {
        let Ok(name) = format() else { return false };
        let Ok(formats) = view.AvailableFormats() else { return false };
        formats.into_iter().any(|f| f == name)
    }

    /// 取 StorageItems 中的文件路径。
    fn collect_files(
        view: &DataPackageView,
        out: &mut Vec<String>,
    ) {
        if !has_format(view, StandardDataFormats::StorageItems) {
            return;
        }
        let Ok(op) = view.GetStorageItemsAsync() else { return };
        let Ok(items) = op.get() else { return };
        push_files(&items, out);
    }

    fn push_files(
        items: &IVectorView<windows::Storage::IStorageItem>,
        out: &mut Vec<String>,
    ) {
        for item in items {
            let Ok(file) = item.cast::<StorageFile>() else { continue };
            let Ok(path) = file.Path() else { continue };
            out.push(path.to_string_lossy());
        }
    }

    /// 把文本或链接写成临时文件。
    fn write_text(
        view: &DataPackageView,
        format: fn() -> windows::core::Result<HSTRING>,
        ext: &str,
        out: &mut Vec<String>,
    ) {
        if !has_format(view, format) {
            return;
        }
        let Ok(name) = format() else { return };
        let Ok(op) = view.GetDataAsync(&name) else { return };
        let Ok(value): Result<IInspectable, _> = op.get() else { return };
        let Ok(text) = value.cast::<windows::Foundation::IStringable>() else { return };
        let Ok(text) = text.ToString() else { return };
        if let Some(path) = write_bytes(text.to_string_lossy().as_bytes(), ext) {
            out.push(path);
        }
    }

    /// 把位图流写成临时 PNG。
    fn write_bitmap(
        view: &DataPackageView,
        out: &mut Vec<String>,
    ) {
        if !has_format(view, StandardDataFormats::Bitmap) {
            return;
        }
        let Ok(op) = view.GetBitmapAsync() else { return };
        let Ok(reference) = op.get() else { return };
        let Ok(op) = reference.OpenReadAsync() else { return };
        let Ok(stream) = op.get() else { return };
        let Ok(size) = stream.Size() else { return };
        if size == 0 || size > 64 * 1024 * 1024 {
            return;
        }
        let Ok(reader) = DataReader::CreateDataReader(&stream) else { return };
        let Ok(op) = reader.LoadAsync(size as u32) else { return };
        if op.get().is_err() {
            return;
        }
        let mut bytes = vec![0u8; size as usize];
        if reader.ReadBytes(&mut bytes).is_err() {
            return;
        }
        if let Some(path) = write_bytes(&bytes, "png") {
            out.push(path);
        }
    }

    /// 在系统临时目录落一个文件。
    fn write_bytes(
        bytes: &[u8],
        ext: &str,
    ) -> Option<String> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_micros();
        let path: PathBuf = std::env::temp_dir().join(format!("notifyrelay-share-{stamp}.{ext}"));
        std::fs::write(&path, bytes).ok()?;
        Some(path.to_string_lossy().to_string())
    }
}

/// 取共享内容。
#[cfg(target_os = "windows")]
pub fn take_share() -> Option<String> {
    imp::take_share()
}

/// 取共享内容。
#[cfg(not(target_os = "windows"))]
pub fn take_share() -> Option<String> {
    None
}

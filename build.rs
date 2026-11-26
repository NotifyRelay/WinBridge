/// 生成 Windows App SDK 的 AppLifecycle 绑定。
///
/// 元数据取自 NuGet 包 `microsoft.windowsappsdk.foundation` 的 `Microsoft.Windows.AppLifecycle.winmd`。
/// 文件不在仓库内，由环境变量 `WINDOWS_APPSDK_METADATA` 指定元数据目录；缺失时生成空文件。
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=WINDOWS_APPSDK_METADATA");

    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("applifecycle.rs");
    let write_empty = || {
        std::fs::write(&out, "// 未提供 Windows App SDK 元数据\n").expect("写空绑定");
    };

    let Ok(meta) = std::env::var("WINDOWS_APPSDK_METADATA") else {
        write_empty();
        return;
    };
    let winmd = std::path::PathBuf::from(&meta).join("Microsoft.Windows.AppLifecycle.winmd");
    if !winmd.is_file() {
        write_empty();
        return;
    }

    // 生成的代码以内部属性开头，不能直接 include 到模块体内；去掉后由模块级属性替代
    let input = winmd.to_string_lossy().to_string();
    let out_str = out.to_string_lossy().to_string();
    let generated = windows_bindgen::bindgen([
        "--in",
        &input,
        "--out",
        &out_str,
        "--filter",
        "Microsoft.Windows.AppLifecycle",
    ]);
    if let Err(e) = generated {
        println!("cargo:warning=生成失败: {e}");
        write_empty();
        return;
    }
    // 去掉文件级内部属性块，便于 include 到模块体内
    if let Ok(text) = std::fs::read_to_string(&out) {
        let mut out_text = String::with_capacity(text.len());
        let mut skipping = false;
        for line in text.lines() {
            let trimmed = line.trim_start();
            if !skipping && trimmed.starts_with("#![") {
                if !trimmed.ends_with(']') {
                    skipping = true;
                }
                continue;
            }
            if skipping {
                if trimmed.ends_with(")]") || trimmed == ")]" {
                    skipping = false;
                }
                continue;
            }
            out_text.push_str(line);
            out_text.push('\n');
        }
        let _ = std::fs::write(&out, out_text);
    }
}

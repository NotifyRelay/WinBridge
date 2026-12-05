# WinBridge

[English](README.md) · **中文**

> NotifyRelay 的 Windows 原生能力，经 UniFFI 暴露给 Kotlin：系统媒体会话（SMTC）与播放控制、本机通知、系统声音回环采集、电源状态、会话锁屏状态、全局键盘钩子、RGB 灯效设备与共享目标入口程序。

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021-orange.svg)]()
[![Platform](https://img.shields.io/badge/platform-Windows-lightgrey.svg)]()

---

## 概述

`winbridge` 是原生（`cdylib`）Rust 库。Kotlin 侧使用 UniFFI 生成的绑定；导出面为 `src/api/` 中的 `WinBridge` 对象，外加 `LogSink`、`PcmSink`、`PowerStatusSink` 与 `KeyEventSink` 四个回调接口。

## 能力

| 领域 | 导出 | 说明 |
|---|---|---|
| 媒体会话 | `mediaSnapshot(): MediaSnapshot?` | 标题、艺术家、位置、时长、播放状态、来源应用 ID、封面字节 |
| 本机通知 | `listNotifications(): List<LocalNotification>` | WinRT `UserNotificationListener`；需声明 `User Notification Listener` 能力并经用户授权 |
| 通知发送 | `showNotification(title, text)` / `showTransferNotification(tag, title, text, progress, indeterminate, valueString)` | 在调用线程发送 Toast；后者按 tag 覆盖同一条通知并显示进度条；返回是否交给系统通知队列 |
| 系统声音 | `startAudioCapture(sink)` / `stopAudioCapture()` / `isAudioCapturing()` / `audioCaptureFormat()` | 经 cpal 的 WASAPI 回环；PCM 帧在交付线程上回调 |
| 电源状态 | `powerStatus(): PowerStatus` / `startPowerWatch(sink)` / `stopPowerWatch()` | 读数取自 `GetSystemPowerStatus`；变化经 `PowerSettingRegisterNotification` 监听电池余量与交流电来源 |
| 会话锁屏 | `isSessionLocked(): Boolean` | 输入桌面 `Default` 是否仍能打开 |
| 媒体控制 | `sendMediaControl(action: MediaKey)` | 对当前 SMTC 会话下发；会话不支持时回退为注入系统媒体键 |
| 键盘监听 | `startKeyboardHook(sink)` / `stopKeyboardHook()` / `isKeyToggled(key)` / `isKeyAsyncDown(key)` | 经 `keytap` 取全局键盘事件，键为物理键位名（`A`、`Digit1`、`ShiftLeft`），事件在交付线程上送达 |
| 灯效 | `lightingDevices()` / `startLightingWatch()` / `stopLightingWatch()` / `lightingLampLayout(deviceId)` / `setLightingColor(deviceId, r, g, b)` / `setLightingBrightness(deviceId, level)` / `setLightingColorsForIndices(deviceId, colors, indices)` / `turnOffLighting(deviceId)` / `startLightingRainbow(deviceId)` / `startLightingBlink(deviceId, r, g, b)` / `stopLightingEffects(deviceId)` / `applyLightingPattern(deviceId, pattern, phase)` | WinRT `LampArray` 设备，按设备标识逐个寻址；跨设备的批量语义属调用方 |
| 屏幕取色 | `captureScreenColor()` | 经 GDI 抓取屏幕主色，直方图加权口径与归档的 Windows 端一致 |
| 主板 ARGB | `argbDevices()` / `openArgbDevice(deviceId)` / `closeArgbDevice()` / `setArgbFrameColors(deviceId, colors)` / `setArgbLedColor(deviceId, index, r, g, b)` / `flushArgbFrame(deviceId)` | USB HID 控制器；帧含 220 槽位，11 个数据报文加一个 latch 报文下发；控制器需连续帧，写帧线程持续重发当前帧 |
| 日志 | `setLogSink(sink)` | 把 `log` 记录转交平台日志 |

非 Windows 目标同样编译通过：媒体返回 `None`，通知读取返回错误，通知发送返回 false，声音采集打不开设备，电源状态读不到，会话不被判为锁屏，媒体控制与键盘钩子无动作，灯效设备列表为空，屏幕取色返回 `None`，主板 ARGB 控制器不存在。

## 使用

由构建产物生成 Kotlin 绑定：

```bash
gobley-uniffi-bindgen --library --config uniffi.toml --out-dir <out> target/release/winbridge.dll
```

生成的 `notifyrelay.winbridge.ffi.WinBridge` 经 JNA 加载 `winbridge`，故 `winbridge.dll` 须在 `jna.library.path` 上。

```kotlin
val bridge = WinBridge()
val snapshot = bridge.mediaSnapshot()   // 无会话时为 null
val notifications = bridge.listNotifications()
```

## 构建

```bash
cargo build --release
```

产物为 `target/release/winbridge.dll` 与 `target/release/notifyrelay-share-entry.exe`。

### 依赖

| 工具 / Crate | 版本 / 说明 |
|---|---|
| Rust 工具链 | edition 2021 |
| `uniffi` | `=0.29.4`，与 Gobley 0.3.7 内置的 `uniffi_bindgen` 一致 |
| Windows SDK | SMTC、通知与共享目标的 API 所需 |
| `windows` crate | `0.58` |
| `keytap` crate | `0.4`——全局键盘监听 |
| `hidapi` crate | `2.6`——主板 ARGB 控制器的 USB HID 访问 |

## 架构

```
lib.rs            → 模块根与 uniffi::setup_scaffolding!
├── api/mod.rs    → UniFFI 导出面：WinBridge、记录、错误与回调接口
├── media/        → SMTC 会话快照（cfg 守卫，非 Windows 为空桩）
├── media_control.rs → 当前会话的播放控制，媒体键回退
├── notifications.rs → WinRT UserNotificationListener 轮询与 Toast 发送
├── audio.rs      → WASAPI 回环采集与 PCM 交付
├── power.rs      → 电源状态读取与变化通知
├── session.rs    → 会话锁屏状态
├── keyboard.rs   → 全局键盘监听与按键状态
├── lighting.rs   → RGB 灯效设备，按设备标识逐个寻址
├── screen.rs     → 屏幕取色，供自动灯效使用
├── argb.rs      → 主板 ARGB 控制器（USB HID）
├── watch.rs      → 监听类能力的共用骨架
├── logging.rs    → 日志桥，转交平台接收者
├── share.rs      → 共享目标激活上下文读取
└── bin/share-entry.rs → MSIX 的 Executable：读激活内容后拉起主程序
```

## 许可证

基于 [MIT License](LICENSE) 发布。

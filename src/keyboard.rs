//! 全局键盘监听。
//!
//! 监听经 `keytap` 实现：它在专用线程上安装低级键盘钩子，钩子过程在
//! `SetWindowsHookExW` 的模块句柄上取 NULL——全局低级钩子不使用该句柄，
//! 传非空值会让系统去该模块的导出表里找钩子过程，找不到则钩子装上却不触发。
//!
//! **输入路径不阻塞**：钩子回调运行在系统投递输入的线程上，卡顿会连带整个系统
//! 的键盘输入变慢。故回调内只做一件事：把事件写入队列。
//! 任何耗时工作（读配置、判定映射、回调平台侧）都交给独立的交付线程。
//!
//! 交付线程与系统回调之间用队列传递事件：队列满时丢弃最旧的事件，
//! 宁可丢状态也不拖慢输入。
//!
//! **键标识**：事件携带物理键位标识（如 `A`、`Digit1`、`ShiftLeft`），
//! 与键盘布局无关；未识别的键以 `unknown:<码>` 形式给出。

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use crate::watch::{Running, Slot};

/// 事件队列容量：满时丢弃最旧事件，保证输入路径不因交付落后而阻塞。
const QUEUE_CAPACITY: usize = 256;

/// 一个按键事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// 物理键位标识：键名（如 `A`）或 `unknown:<码>`。
    pub key: &'static str,
    /// 是否为按下（false 为抬起）。
    pub is_down: bool,
}

/// 事件队列：钩子回调写入，交付线程读取。
#[derive(Default)]
struct EventQueue {
    inner: Mutex<VecDeque<KeyEvent>>,
    /// 等待方唤醒信号。
    signal: Condvar,
}

impl EventQueue {
    /// 写入一个事件；队列满时丢弃最旧的一个。
    fn push(&self, event: KeyEvent) {
        let mut queue = match self.inner.lock() {
            Ok(queue) => queue,
            // 取锁失败说明交付线程正在退出：丢弃事件，不在输入路径上等待。
            Err(_) => return,
        };
        if queue.len() >= QUEUE_CAPACITY {
            queue.pop_front();
        }
        queue.push_back(event);
        self.signal.notify_all();
    }

    /// 阻塞等待下一个事件；返回 false 表示队列已关闭。
    fn pop(&self) -> Option<KeyEvent> {
        let mut queue = self.inner.lock().ok()?;
        loop {
            if let Some(event) = queue.pop_front() {
                return Some(event);
            }
            let (guard, timeout) = self
                .signal
                .wait_timeout(queue, Duration::from_millis(200))
                .ok()?;
            queue = guard;
            if timeout.timed_out() {
                // 超时只用于检查停止标志。
                if !RUNNING.is_running() {
                    return None;
                }
            }
        }
    }

    /// 关闭队列：唤醒等待方使其退出。
    fn close(&self) {
        if let Ok(mut queue) = self.inner.lock() {
            queue.clear();
        }
        self.signal.notify_all();
    }
}

/// 监听是否运行中。
static RUNNING: Running = Running::new();

/// 当前监听的队列与接收者。
struct Watcher {
    queue: Arc<EventQueue>,
    sink: Arc<dyn crate::api::KeyEventSink>,
}

/// 监听的全局槽。
static WATCHER: Slot<Watcher> = Slot::new();

/// 未识别键的标识前缀：`unknown:<码>`。
const UNKNOWN_PREFIX: &str = "unknown:";

/// 未识别键的标识在进程内唯一：按原始码索引到一张按需扩展的表。
///
/// 未识别键极少发生，表按需增长即可；标识在进程存活期内保持稳定。
fn unknown_name(code: u32) -> &'static str {
    use std::collections::HashMap;
    use std::sync::OnceLock;

    static TABLE: OnceLock<Mutex<HashMap<u32, &'static str>>> = OnceLock::new();
    let table = TABLE.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut guard) = table.lock() else {
        return "unknown";
    };
    if let Some(existing) = guard.get(&code) {
        return existing;
    }
    // 标识的字符串内容在进程存活期内不变：泄漏一次换取稳定的 &'static str。
    let name: &'static str = Box::leak(format!("{UNKNOWN_PREFIX}{code}").into_boxed_str());
    guard.insert(code, name);
    name
}

/// 取键的物理键位标识。
fn key_name(key: keytap::Key) -> &'static str {
    use keytap::Key;
    match key {
        Key::A => "A",
        Key::B => "B",
        Key::C => "C",
        Key::D => "D",
        Key::E => "E",
        Key::F => "F",
        Key::G => "G",
        Key::H => "H",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::M => "M",
        Key::N => "N",
        Key::O => "O",
        Key::P => "P",
        Key::Q => "Q",
        Key::R => "R",
        Key::S => "S",
        Key::T => "T",
        Key::U => "U",
        Key::V => "V",
        Key::W => "W",
        Key::X => "X",
        Key::Y => "Y",
        Key::Z => "Z",
        Key::Digit0 => "Digit0",
        Key::Digit1 => "Digit1",
        Key::Digit2 => "Digit2",
        Key::Digit3 => "Digit3",
        Key::Digit4 => "Digit4",
        Key::Digit5 => "Digit5",
        Key::Digit6 => "Digit6",
        Key::Digit7 => "Digit7",
        Key::Digit8 => "Digit8",
        Key::Digit9 => "Digit9",
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        Key::F13 => "F13",
        Key::F14 => "F14",
        Key::F15 => "F15",
        Key::F16 => "F16",
        Key::F17 => "F17",
        Key::F18 => "F19",
        Key::F20 => "F20",
        Key::F21 => "F21",
        Key::F22 => "F22",
        Key::F23 => "F23",
        Key::F24 => "F24",
        Key::ShiftLeft => "ShiftLeft",
        Key::ShiftRight => "ShiftRight",
        Key::ControlLeft => "ControlLeft",
        Key::ControlRight => "ControlRight",
        Key::AltLeft => "AltLeft",
        Key::AltRight => "AltRight",
        Key::MetaLeft => "MetaLeft",
        Key::MetaRight => "MetaRight",
        Key::ArrowUp => "ArrowUp",
        Key::ArrowDown => "ArrowDown",
        Key::ArrowLeft => "ArrowLeft",
        Key::ArrowRight => "ArrowRight",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::Insert => "Insert",
        Key::Delete => "Delete",
        Key::Escape => "Escape",
        Key::Tab => "Tab",
        Key::CapsLock => "CapsLock",
        Key::Space => "Space",
        Key::Enter => "Enter",
        Key::Backspace => "Backspace",
        Key::Backtick => "Backtick",
        Key::Minus => "Minus",
        Key::Equal => "Equal",
        Key::BracketLeft => "BracketLeft",
        Key::BracketRight => "BracketRight",
        Key::Backslash => "Backslash",
        Key::Semicolon => "Semicolon",
        Key::Quote => "Quote",
        Key::Comma => "Comma",
        Key::Period => "Period",
        Key::Slash => "Slash",
        Key::Numpad0 => "Numpad0",
        Key::Numpad1 => "Numpad1",
        Key::Numpad2 => "Numpad2",
        Key::Numpad3 => "Numpad3",
        Key::Numpad4 => "Numpad4",
        Key::Numpad5 => "Numpad5",
        Key::Numpad6 => "Numpad6",
        Key::Numpad7 => "Numpad7",
        Key::Numpad8 => "Numpad8",
        Key::Numpad9 => "Numpad9",
        Key::NumpadAdd => "NumpadAdd",
        Key::NumpadSubtract => "NumpadSubtract",
        Key::NumpadMultiply => "NumpadMultiply",
        Key::NumpadDivide => "NumpadDivide",
        Key::NumpadEnter => "NumpadEnter",
        Key::NumpadDecimal => "NumpadDecimal",
        Key::NumLock => "NumLock",
        Key::PrintScreen => "PrintScreen",
        Key::ScrollLock => "ScrollLock",
        Key::Pause => "Pause",
        Key::Menu => "Menu",
        Key::IntlBackslash => "IntlBackslash",
        Key::Function => "Function",
        Key::Unknown(code) => unknown_name(code.0),
        // 键枚举标记为 non_exhaustive：将来新增的变体走未知键的标识。
        _ => unknown_name(0),
    }
}

/// 启动键盘监听；已在运行时返回成功（幂等）。
///
/// 平台侧接收者在**独立交付线程**被调用。钩子回调只入队，
/// 系统输入路径上不做任何耗时工作。
pub fn start(sink: Box<dyn crate::api::KeyEventSink>) -> Result<(), String> {
    if let Err(e) = crate::watch::enter_or_reject(&RUNNING, "键盘监听") {
        let _ = sink;
        return Err(e);
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = sink;
        RUNNING.leave();
        return Err(crate::watch::unsupported("键盘监听"));
    }

    #[cfg(target_os = "windows")]
    {
        let queue = Arc::new(EventQueue::default());
        let sink: Arc<dyn crate::api::KeyEventSink> = Arc::from(sink);

        // keytap 的 tap 持钩子与消息循环：装在专用线程上，事件自它的通道送来。
        let tap = keytap::Tap::new().map_err(|e| {
            RUNNING.leave();
            format!("键盘监听启动失败: {e:?}")
        })?;

        // 事件自 keytap 的通道读出：只入队，交付交给独立线程。
        let event_queue = queue.clone();
        thread::Builder::new()
            .name("keyboard-events".to_string())
            .spawn(move || {
                for event in tap.iter() {
                    let (key, is_down) = match event.kind {
                        keytap::EventKind::KeyDown(key) => (key_name(key), true),
                        keytap::EventKind::KeyUp(key) => (key_name(key), false),
                        // 自动重复：按下态不变，不再重复入队。
                        keytap::EventKind::KeyRepeat(_) => continue,
                    };
                    event_queue.push(KeyEvent { key, is_down });
                }
            })
            .map_err(|e| {
                RUNNING.leave();
                format!("键盘事件线程启动失败: {e}")
            })?;

        if !WATCHER.set(Watcher {
            queue: queue.clone(),
            sink: sink.clone(),
        }) {
            RUNNING.leave();
            return Err("键盘监听全局槽加锁失败".to_string());
        }

        // 交付线程：读队列并回调平台侧，与输入路径彻底分离。
        let delivery_queue = queue.clone();
        thread::Builder::new()
            .name("keyboard-delivery".to_string())
            .spawn(move || delivery_loop(delivery_queue))
            .map_err(|e| {
                RUNNING.leave();
                format!("键盘交付线程启动失败: {e}")
            })?;

        Ok(())
    }
}

/// 交付线程：读事件队列并回调平台侧。
fn delivery_loop(queue: Arc<EventQueue>) {
    while RUNNING.is_running() {
        let Some(event) = queue.pop() else {
            return;
        };
        let Some(sink) = current_sink() else {
            return;
        };
        sink.on_key(event.key.to_string(), event.is_down);
    }
}

/// 取出当前监听的平台接收者。
///
/// 锁在取出后即释放：平台回调在锁外执行，不占住全局槽。
fn current_sink() -> Option<Arc<dyn crate::api::KeyEventSink>> {
    let slot = WATCHER.lock()?;
    match slot.as_ref() {
        Some(watcher) => Some(watcher.sink.clone()),
        None => None,
    }
}

/// 取按键的当前锁定状态（切换键）。
///
/// 返回 true 表示该键处于锁定状态。
#[cfg(target_os = "windows")]
pub fn is_toggled(key: &str) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
    let Some(vk) = toggle_vk(key) else {
        return false;
    };
    // SAFETY: GetKeyState 只读键盘状态，不访问外部缓冲区。
    let state = unsafe { GetKeyState(vk as i32) };
    (state & 0x0001) != 0
}

/// 非 Windows 平台无键盘状态，恒为未锁定。
#[cfg(not(target_os = "windows"))]
pub fn is_toggled(_key: &str) -> bool {
    false
}

/// 切换键的虚拟键码。
fn toggle_vk(key: &str) -> Option<u32> {
    match key {
        "CapsLock" => Some(0x14),
        "NumLock" => Some(0x90),
        "ScrollLock" => Some(0x91),
        _ => None,
    }
}

/// 取按键的当前物理按下状态（全局异步真值）。
///
/// 返回 true 表示该键当前被按下。任意线程可读。
#[cfg(target_os = "windows")]
pub fn is_async_down(key: &str) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let Some(vk) = toggle_vk(key) else {
        return false;
    };
    // SAFETY: GetAsyncKeyState 只读键盘状态，不访问外部缓冲区。
    let state = unsafe { GetAsyncKeyState(vk as i32) };
    (state & 0x8000u16.cast_signed()) != 0
}

/// 非 Windows 平台无键盘状态，恒为未按下。
#[cfg(not(target_os = "windows"))]
pub fn is_async_down(_key: &str) -> bool {
    false
}

/// 停止键盘监听；未启动时无副作用。
pub fn stop() {
    if !RUNNING.leave() {
        return;
    }

    // 关闭队列：交付线程随之退出。
    if let Some(mut slot) = WATCHER.lock() {
        if let Some(watcher) = slot.as_ref() {
            watcher.queue.close();
        }
        *slot = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 收集事件的接收者。
    ///
    /// 事件经共享的内部状态收集，测试侧与接收者侧各持一份句柄。
    #[derive(Clone, Default)]
    struct Collector(Arc<Mutex<Vec<KeyEvent>>>);

    impl crate::api::KeyEventSink for Collector {
        fn on_key(&self, key: String, is_down: bool) {
            self.0.lock().unwrap().push(KeyEvent {
                key: Box::leak(key.into_boxed_str()),
                is_down,
            });
        }
    }

    impl Collector {
        fn events(&self) -> Vec<KeyEvent> {
            self.0.lock().unwrap().clone()
        }
    }

    /// 合成一次按键：经 SendInput 注入，监听应收到按下与抬起。
    ///
    /// 这是监听链路的端到端验证：钩子安装、回调投递、队列传递与交付线程回调
    /// 任一环节断开，事件都不会到达接收者。
    #[test]
    #[cfg(target_os = "windows")]
    fn a_synthetic_keypress_reaches_the_sink() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, VIRTUAL_KEY,
        };

        let collector = Collector::default();
        start(Box::new(collector.clone())).expect("监听启动成功");

        // 钩子装在专用线程上：给一点时间让它装好。
        std::thread::sleep(Duration::from_millis(500));

        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0x41),
                        wScan: 0,
                        dwFlags: KEYBD_EVENT_FLAGS(0),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0x41),
                        wScan: 0,
                        dwFlags: KEYBD_EVENT_FLAGS(2),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        // SAFETY: inputs 是同类型结构体的有效数组，长度与 cbsize 相符。
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        assert_eq!(sent, 2, "两次输入事件都应被系统接受");

        // 交付线程有排队延迟，等它把事件送达。
        std::thread::sleep(Duration::from_millis(800));
        stop();

        let events = collector.events();
        assert!(!events.is_empty(), "监听应把事件送达接收者");
        assert!(
            events.iter().any(|e| e.key == "A" && e.is_down),
            "应收到 A 键的按下事件，实际收到：{events:?}"
        );
        assert!(
            events.iter().any(|e| e.key == "A" && !e.is_down),
            "应收到 A 键的抬起事件，实际收到：{events:?}"
        );
    }

    /// 事件入队后按序取出，键位标识与按下态不被改写。
    #[test]
    fn events_keep_their_order_and_payload() {
        let queue = EventQueue::default();
        queue.push(KeyEvent {
            key: "A",
            is_down: true,
        });
        queue.push(KeyEvent {
            key: "A",
            is_down: false,
        });

        let first = queue.pop().expect("第一个事件可取");
        assert_eq!(first.key, "A");
        assert!(first.is_down);
        let second = queue.pop().expect("第二个事件可取");
        assert_eq!(second.key, "A");
        assert!(!second.is_down);
    }

    /// 队列满时丢弃最旧事件，不阻塞写入方。
    #[test]
    fn a_full_queue_drops_the_oldest_event() {
        let queue = EventQueue::default();
        for _ in 0..QUEUE_CAPACITY {
            queue.push(KeyEvent {
                key: "A",
                is_down: true,
            });
        }
        // 再写一个：最旧的应被丢弃
        queue.push(KeyEvent {
            key: "B",
            is_down: true,
        });

        // 队列满时写入触发丢弃：最旧的出队，新写入的留在队尾。
        // 队列内容为 255 个 "A" 加一个 "B"，共 QUEUE_CAPACITY 个。
        let mut last = queue.pop().expect("队列非空");
        for _ in 1..QUEUE_CAPACITY {
            last = queue.pop().expect("队列非空");
        }
        assert_eq!(last.key, "B", "新写入的事件在队尾");
    }
}

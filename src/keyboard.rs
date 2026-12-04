//! 全局低级键盘钩子。
//!
//! 钩子安装在**专用线程**上：`WH_KEYBOARD_LL` 的回调由系统投递到安装线程，
//! 该线程必须持续泵消息才会收到回调。
//!
//! **输入路径不阻塞**：钩子回调运行在系统投递输入的线程上，卡顿会连带整个系统
//! 的键盘输入变慢。故回调内只做一件事：把事件写入队列并置位信号。
//! 任何耗时工作（读配置、判定映射、回调平台侧）都交给独立的交付线程。
//!
//! 交付线程与系统回调之间用队列传递事件：队列满时丢弃最旧的事件，
//! 宁可丢状态也不拖慢输入路径。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

/// 钩子回调的返回约定：交回下一个钩子继续处理。
const CALL_NEXT: isize = 0;

/// 键盘抬起消息。
const WM_KEYUP: u32 = 0x0101;

/// 系统键抬起消息。
const WM_SYSKEYUP: u32 = 0x0105;

/// 线程消息队列退出消息。
const WM_QUIT: u32 = 0x0012;

/// 事件队列容量：满时丢弃最旧事件，保证输入路径不因交付落后而阻塞。
const QUEUE_CAPACITY: usize = 256;

/// 一个按键事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// 虚拟键码。
    pub vk_code: u32,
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
            let (guard, timeout) = self.signal.wait_timeout(queue, Duration::from_millis(200)).ok()?;
            queue = guard;
            if timeout.timed_out() {
                // 超时只用于检查停止标志。
                if !RUNNING.load(Ordering::SeqCst) {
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
static RUNNING: AtomicBool = AtomicBool::new(false);

/// 钩子安装线程 id：停止时向其投递退出消息。
static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);

/// 当前监听的队列与接收者。
struct Watcher {
    queue: Arc<EventQueue>,
    sink: Arc<dyn crate::api::KeyEventSink>,
}

/// 监听的全局槽。
static WATCHER: std::sync::OnceLock<Mutex<Option<Watcher>>> = std::sync::OnceLock::new();

fn watcher_slot() -> &'static Mutex<Option<Watcher>> {
    WATCHER.get_or_init(|| Mutex::new(None))
}

/// 系统钩子回调：只入队，不做任何耗时工作。
#[cfg(target_os = "windows")]
unsafe extern "system" fn on_low_level_keyboard(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    if code >= 0 {
        // 钩子事件以指针形式经 lparam 传入。
        let info = unsafe {
            &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::KBDLLHOOKSTRUCT)
        };
        let message = wparam.0 as u32;
        let is_down = message != WM_KEYUP && message != WM_SYSKEYUP;
        if let Some(queue) = current_queue() {
            queue.push(KeyEvent {
                vk_code: info.vkCode,
                is_down,
            });
        }
    }
    // 交回下一个钩子：本监听只读不拦截。
    windows::Win32::Foundation::LRESULT(CALL_NEXT)
}

/// 当前监听的队列：系统回调线程读取，不持锁等待。
#[cfg(target_os = "windows")]
fn current_queue() -> Option<Arc<EventQueue>> {
    static QUEUE: std::sync::OnceLock<Mutex<Option<Arc<EventQueue>>>> = std::sync::OnceLock::new();
    let slot = QUEUE.get_or_init(|| Mutex::new(None));
    let guard = slot.lock().ok()?;
    guard.clone()
}

/// 安装键盘钩子；已在运行时返回成功（幂等）。
///
/// 平台侧接收者在**独立交付线程**被调用。钩子回调只入队，
/// 系统输入路径上不做任何耗时工作。
pub fn start(sink: Box<dyn crate::api::KeyEventSink>) -> Result<(), String> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = sink;
        RUNNING.store(false, Ordering::SeqCst);
        return Err("非 Windows 平台无键盘钩子".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        let queue = Arc::new(EventQueue::default());
        {
            let slot = watcher_slot();
            let Ok(mut guard) = slot.lock() else {
                RUNNING.store(false, Ordering::SeqCst);
                return Err("键盘钩子全局槽加锁失败".to_string());
            };
            *guard = Some(Watcher {
                queue: queue.clone(),
                sink: Arc::from(sink),
            });
        }

        // 交付线程：读队列并回调平台侧，与输入路径彻底分离。
        let delivery_queue = queue.clone();
        thread::Builder::new()
            .name("keyboard-delivery".to_string())
            .spawn(move || delivery_loop(delivery_queue))
            .map_err(|e| {
                RUNNING.store(false, Ordering::SeqCst);
                format!("键盘交付线程启动失败: {e}")
            })?;

        // 钩子线程：安装钩子并持续泵消息。
        let hook_queue = queue.clone();
        thread::Builder::new()
            .name("keyboard-hook".to_string())
            .spawn(move || hook_thread(hook_queue))
            .map_err(|e| {
                RUNNING.store(false, Ordering::SeqCst);
                format!("键盘钩子线程启动失败: {e}")
            })?;

        Ok(())
    }
}

/// 钩子线程：安装钩子并泵消息循环。
#[cfg(target_os = "windows")]
fn hook_thread(queue: Arc<EventQueue>) {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
        HHOOK, MSG, WH_KEYBOARD_LL,
    };

    // SAFETY: GetCurrentThreadId 无参数无副作用。
    HOOK_THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);

    // 钩子过程在本进程内执行，模块句柄取主模块即可。
    // SAFETY: 传入空名表示取本进程的主模块。
    let module: HMODULE = unsafe { GetModuleHandleW(None) }.unwrap_or_default();

    // SAFETY: on_low_level_keyboard 是 system 调用约定且签名与 HOOKPROC 一致。
    let hook: HHOOK = unsafe {
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(on_low_level_keyboard),
            module,
            0,
        )
    }
    .unwrap_or_default();

    if hook.0.is_null() {
        log::warn!("键盘钩子安装失败");
        RUNNING.store(false, Ordering::SeqCst);
        queue.close();
        return;
    }
    log::info!("键盘钩子已安装");

    // 消息循环：阻塞直到有消息或收到 WM_QUIT。
    let mut msg = MSG::default();
    loop {
        // SAFETY: msg 为同类型结构体的有效存储。
        let result = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if result.0 <= 0 {
            break;
        }
        // SAFETY: msg 由 GetMessageW 填充。
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // SAFETY: hook 为本线程成功安装的句柄。
    unsafe { UnhookWindowsHookEx(hook) }.ok();
    log::info!("键盘钩子已卸载");
}

/// 交付线程：读事件队列并回调平台侧。
fn delivery_loop(queue: Arc<EventQueue>) {
    while RUNNING.load(Ordering::SeqCst) {
        let Some(event) = queue.pop() else {
            return;
        };
        let sink = {
            let Ok(slot) = watcher_slot().lock() else {
                return;
            };
            match slot.as_ref() {
                Some(watcher) => watcher.sink.clone(),
                None => return,
            }
        };
        sink.on_key(event.vk_code, event.is_down);
    }
}

/// 停止键盘钩子；未启动时无副作用。
pub fn stop() {
    if !RUNNING.swap(false, Ordering::SeqCst) {
        return;
    }

    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW;

        // 唤醒阻塞在 GetMessageW 的钩子线程。
        let thread_id = HOOK_THREAD_ID.swap(0, Ordering::SeqCst);
        if thread_id != 0 {
            // SAFETY: 目标线程 id 来自本库安装的钩子线程。
            unsafe {
                let _ = PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }

        // 关闭队列：交付线程随之退出。
        if let Ok(mut slot) = watcher_slot().lock() {
            if let Some(watcher) = slot.as_ref() {
                watcher.queue.close();
            }
            *slot = None;
        }
    }
}

/// 取按键的当前锁定状态（切换键）。
///
/// 返回 true 表示该键处于锁定状态。
#[cfg(target_os = "windows")]
pub fn is_toggled(vk_code: u32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
    // SAFETY: GetKeyState 只读键盘状态，不访问外部缓冲区。
    let state = unsafe { GetKeyState(vk_code as i32) };
    (state & 0x0001) != 0
}

/// 非 Windows 平台无键盘状态，恒为未锁定。
#[cfg(not(target_os = "windows"))]
pub fn is_toggled(_vk_code: u32) -> bool {
    false
}

/// 取按键的当前物理按下状态（全局异步真值）。
///
/// 返回 true 表示该键当前被按下。任意线程可读。
#[cfg(target_os = "windows")]
pub fn is_async_down(vk_code: u32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: GetAsyncKeyState 只读键盘状态，不访问外部缓冲区。
    let state = unsafe { GetAsyncKeyState(vk_code as i32) };
    (state & 0x8000u16.cast_signed()) != 0
}

/// 非 Windows 平台无键盘状态，恒为未按下。
#[cfg(not(target_os = "windows"))]
pub fn is_async_down(_vk_code: u32) -> bool {
    false
}

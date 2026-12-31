//! 系统声音采集（WASAPI 回环）与 PCM 交付。
//!
//! Windows 上对「渲染（输出）」设备打开输入流时，cpal 会置
//! `AUDCLNT_STREAMFLAGS_LOOPBACK`，因此无需手写 COM 即可采集系统正在播放的声音。
//!
//! **实时线程约束**：采集回调运行在系统音频线程上，必须在毫秒级返回。
//! 因此回调内只做「格式转换 + 入环形缓冲」——不分配堆内存、不取阻塞锁、不回调平台；
//! 实际交付（回调 → 宿主 → Opus 编码 → 发包）由独立交付线程完成。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

/// 环形缓冲容量（样本数）：48000Hz 立体声约 2 秒，用于吸收交付线程的调度抖动。
const RING_CAPACITY: usize = 192_000;

/// 单次交付的样本上限，避免一次跨语言调用携带过多数据而拉高延迟。
const DELIVERY_CHUNK: usize = 4_800;

/// 交付线程空转时的休眠间隔。
const DELIVERY_IDLE_MS: u64 = 2;

/// 采集数据的接收者。
///
/// `on_pcm` 在**独立交付线程**被调用（非音频实时线程），参数为 16 位小端交错 PCM，
/// 因此可以实现耗时逻辑。
#[uniffi::export(callback_interface)]
pub trait PcmSink: Send + Sync {
    /// 收到一帧 PCM。
    fn on_pcm(&self, pcm: Vec<u8>);
}

#[cfg(target_os = "windows")]
mod imp {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{SampleFormat, StreamConfig};

    /// 打开的采集流与其配置。
    ///
    /// `stream` 只需被持有：cpal 的 `Stream` 在 Drop 时停止采集并释放设备，
    /// 因此字段本身不读取，但必须随结构体存活。
    pub struct Capture {
        #[allow(dead_code)]
        pub stream: cpal::Stream,
        pub sample_rate: i32,
        pub channels: i32,
    }

    /// 句柄由上层 Mutex 保护，可跨线程持有。
    unsafe impl Send for Capture {}

    /// 在默认输出设备上打开回环采集流。
    ///
    /// `on_data` 在**音频实时线程**被调用，参数为 16 位交错 PCM；
    /// 实现必须快速返回（不得分配、阻塞或做重活）。
    pub fn open<F>(on_data: F) -> Option<Capture>
    where
        F: FnMut(&[i16]) + Send + 'static,
    {
        let host = cpal::default_host();
        // 回环采集的目标是「输出」设备：在渲染设备上开输入流
        let device = host.default_output_device()?;
        let supported = device.default_output_config().ok()?;
        // cpal 0.18 起 SampleRate 为 u32 类型别名（早期版本为 SampleRate 元组结构体）
        let sample_rate = supported.sample_rate() as i32;
        let channels = supported.channels() as i32;
        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();

        let mut callback = on_data;
        let stream = match sample_format {
            SampleFormat::F32 => {
                // 转换缓冲在闭包外预分配并复用，避免每次回调重新分配
                let mut scratch: Vec<i16> = Vec::new();
                device
                    .build_input_stream(
                        config,
                        move |data: &[f32], _| {
                            scratch.clear();
                            if scratch.capacity() < data.len() {
                                scratch.reserve(data.len() - scratch.capacity());
                            }
                            for s in data {
                                scratch.push((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
                            }
                            callback(&scratch);
                        },
                        |err| on_stream_error(&err),
                        None,
                    )
                    .ok()?
            }
            SampleFormat::I16 => device
                .build_input_stream(
                    config,
                    move |data: &[i16], _| callback(data),
                    |err| on_stream_error(&err),
                    None,
                )
                .ok()?,
            SampleFormat::U16 => {
                let mut scratch: Vec<i16> = Vec::new();
                device
                    .build_input_stream(
                        config,
                        move |data: &[u16], _| {
                            scratch.clear();
                            if scratch.capacity() < data.len() {
                                scratch.reserve(data.len() - scratch.capacity());
                            }
                            for s in data {
                                scratch.push((*s as i32 - 32768) as i16);
                            }
                            callback(&scratch);
                        },
                        |err| on_stream_error(&err),
                        None,
                    )
                    .ok()?
            }
            other => {
                log::warn!("不支持的采样格式: {other:?}");
                return None;
            }
        };

        if stream.play().is_err() {
            log::warn!("启动采集流失败");
            return None;
        }
        Some(Capture {
            stream,
            sample_rate,
            channels,
        })
    }

    /// 采集流错误分级：瞬态抖动降级，真实故障才告警。
    ///
    /// `Xrun`（缓冲欠载/过载）在回环采集下常见且不影响音频连续性，
    /// 按 trace 记录以免刷屏；`DeviceChanged` 表示输出设备切换后流已自动改道，仍处活动状态。
    pub fn on_stream_error(err: &cpal::Error) {
        match err.kind() {
            cpal::ErrorKind::Xrun => log::trace!("音频采集缓冲抖动: {err}"),
            cpal::ErrorKind::DeviceChanged => log::info!("音频输出设备已切换，采集流已改道"),
            _ => log::warn!("音频采集流错误: {err}"),
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    /// 非 Windows 平台无回环采集，保持空实现。
    pub struct Capture {
        pub sample_rate: i32,
        pub channels: i32,
    }

    pub fn open<F>(_on_data: F) -> Option<Capture>
    where
        F: FnMut(&[i16]) + Send + 'static,
    {
        None
    }
}

/// 采集会话：流需常驻，句柄由全局槽持有。
static CAPTURE: OnceLock<Mutex<Option<imp::Capture>>> = OnceLock::new();

/// 采集是否运行中。
static RUNNING: AtomicBool = AtomicBool::new(false);

/// 因缓冲写满或取锁失败而丢弃的样本数（供诊断）。
static DROPPED_SAMPLES: AtomicU64 = AtomicU64::new(0);

/// 采集回调累计送入环形缓冲的样本数。
static PRODUCED_SAMPLES: AtomicU64 = AtomicU64::new(0);

fn slot() -> &'static Mutex<Option<imp::Capture>> {
    CAPTURE.get_or_init(|| Mutex::new(None))
}

/// 启动系统声音采集。
///
/// `sink` 在**独立交付线程**被调用，参数为 16 位小端交错 PCM，
/// 因此可以安全地做编码等耗时工作。
/// 返回 0 表示成功，负值表示失败；已在运行时返回 0（幂等）。
pub fn start(sink: Box<dyn PcmSink>) -> i32 {
    if RUNNING.load(Ordering::SeqCst) {
        return 0;
    }

    let ring: Arc<Mutex<VecDeque<i16>>> =
        Arc::new(Mutex::new(VecDeque::with_capacity(RING_CAPACITY)));

    // 实时回调：只做转换与入环，绝不阻塞或分配
    let ring_cb = Arc::clone(&ring);
    let capture = match imp::open(move |pcm: &[i16]| {
        PRODUCED_SAMPLES.fetch_add(pcm.len() as u64, Ordering::Relaxed);
        match ring_cb.try_lock() {
            Ok(mut queue) => {
                if queue.len() + pcm.len() <= RING_CAPACITY {
                    queue.extend(pcm.iter().copied());
                } else {
                    // 交付线程落后：丢弃本块而非扩容阻塞实时线程
                    DROPPED_SAMPLES.fetch_add(pcm.len() as u64, Ordering::Relaxed);
                }
            }
            Err(_) => {
                DROPPED_SAMPLES.fetch_add(pcm.len() as u64, Ordering::Relaxed);
            }
        }
    }) {
        Some(c) => c,
        None => {
            log::warn!("打开系统声音采集失败");
            return -1;
        }
    };

    if let Ok(mut guard) = slot().lock() {
        *guard = Some(capture);
    }
    RUNNING.store(true, Ordering::SeqCst);

    // 交付线程：与实时线程解耦，承担编码等开销
    let ring_dl = Arc::clone(&ring);
    thread::Builder::new()
        .name("audio-delivery".to_string())
        .spawn(move || {
            let mut staging: Vec<i16> = Vec::with_capacity(DELIVERY_CHUNK);
            let mut last_report = std::time::Instant::now();
            let mut delivered_samples: u64 = 0;
            while RUNNING.load(Ordering::SeqCst) {
                staging.clear();
                if let Ok(mut queue) = ring_dl.lock() {
                    let take = queue.len().min(DELIVERY_CHUNK);
                    staging.extend(queue.drain(..take));
                }
                if staging.is_empty() {
                    thread::sleep(Duration::from_millis(DELIVERY_IDLE_MS));
                    continue;
                }
                // 样本按小端 16 位转字节后交给平台：跨语言边界按值传递，无法复用同一缓冲
                let bytes: Vec<u8> = staging.iter().flat_map(|s| s.to_le_bytes()).collect();
                delivered_samples += (bytes.len() / 2) as u64;
                sink.on_pcm(bytes);

                // 周期性上报丢弃量，便于判断缓冲是否长期不足
                let dropped = DROPPED_SAMPLES.swap(0, Ordering::Relaxed);
                if dropped > 0 && last_report.elapsed() >= Duration::from_secs(5) {
                    log::warn!("音频采集丢弃 {dropped} 个样本（交付线程落后）");
                    last_report = std::time::Instant::now();
                }
                if last_report.elapsed() >= Duration::from_secs(2) {
                    let ring_len = ring_dl.lock().map(|queue| queue.len()).unwrap_or(0);
                    log::info!(
                        "音频采集统计: produced={} delivered={} dropped={} ring={}",
                        PRODUCED_SAMPLES.load(Ordering::Relaxed),
                        delivered_samples,
                        DROPPED_SAMPLES.load(Ordering::Relaxed),
                        ring_len
                    );
                    last_report = std::time::Instant::now();
                }
            }
        })
        .ok();

    0
}

/// 停止采集并释放设备。
pub fn stop() {
    if !RUNNING.swap(false, Ordering::SeqCst) {
        return;
    }
    if let Ok(mut guard) = slot().lock() {
        *guard = None;
    }
}

/// 采集是否运行中。
pub fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// 采集流的采样率与声道数；未运行时返回 (0, 0)。
pub fn format() -> (i32, i32) {
    match slot().lock() {
        Ok(guard) => match guard.as_ref() {
            Some(c) => (c.sample_rate, c.channels),
            None => (0, 0),
        },
        Err(_) => (0, 0),
    }
}

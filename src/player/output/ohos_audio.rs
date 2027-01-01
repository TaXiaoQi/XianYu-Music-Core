//! OHAudio 共享模式输出（仅 `target_env = "ohos"`，HarmonyOS HAP；
//! ohos triple 是 `aarch64-unknown-linux-ohos`，其 target_os 为 "linux"）。
//!
//! 对齐 `android_aaudio` 共享路径语义：Symphonia 解码 → DSP 全链
//! （响度归一 / EQ / 音效 / 变速变调 / 用户音量 / 安全限幅）→ PCM 交
//! 系统混音器。输出层用 OHAudio callback 渲染流（`OH_AudioStreamBuilder_*`，
//! 静态链接 `libohaudio.so`）：管线线程产出字节写入环形缓冲，
//! `OnWriteData` 回调在系统线程搬运到设备，欠载时补零维持时间轴。
//!
//! 平台边界：`shared_mode=true` 走 OHAudio 系统混音器（音频焦点由系统对
//! 渲染流自动托管，audio_session 插件无 ohos 实现，Dart 侧直接放行；
//! 强制打断时系统自动暂停渲染流，恢复播放由用户手动触发——diag 可见
//! interrupt 事件）。`shared_mode=false` 为 USB 拉取独占（椒盐式路线）：
//! 管线照常解码 → DSP → 环形缓冲，但不出声（无渲染流），由 ArkTS 侧经
//! usbManager claim UAC 接口后按等时传输拉取 ring 数据直写 DAC——
//! 见 ohos/entry `plugins/UsbExclusivePlayer.ets` 与 Dart 侧
//! `usb_exclusive_service.dart`（FFI 导出见本文件底部）。DSD DoP 直通
//! 不在鸿蒙实现（DSD 容器按 PCM 解码走常规管线）。

use super::ExclusivePlayRequest;
use crate::error::CoreError;
use crate::player::buffered_source::BufferedSource;
use crate::player::equalizer::{
    ClipGuardSource, Equalizer, EqualizerHandle, EqualizerSettings, UserVolumeSource,
};
use crate::player::loudness::VolumeNormalizer;
use crate::player::output::android_aaudio::{
    record_pipeline_diag, reset_pipeline_diag, take_decoder_error, CacheDiag, SymphoniaDecoder,
};
use crate::player::sound_effect::{SoundEffectBlockProcessor, SoundEffectSettings};
use crate::player::types::global_visualizer;
use std::collections::VecDeque;
use std::os::raw::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

// =========================================================================
// OHAudio FFI（静态声明，链接 sysroot 的 libohaudio.so）
// =========================================================================

const AUDIOSTREAM_SUCCESS: c_int = 0;
const AUDIOSTREAM_TYPE_RENDERER: c_int = 1;
const AUDIOSTREAM_SAMPLE_S16LE: c_int = 1;
const AUDIOSTREAM_SAMPLE_F32LE: c_int = 4;
const AUDIOSTREAM_LATENCY_MODE_NORMAL: c_int = 0;
const AUDIOSTREAM_USAGE_MUSIC: c_int = 1;
/// 写回调返回值：缓冲内容有效（欠载部分自行补零，不使用 INVALID 路径）。
const AUDIO_DATA_CALLBACK_RESULT_VALID: c_int = 0;

#[allow(
    non_camel_case_types,
    reason = "OHAudio C FFI 句柄类型名保持与 NDK 头文件一致"
)]
type OH_AudioStreamBuilder = std::os::raw::c_void;
#[allow(
    non_camel_case_types,
    reason = "OHAudio C FFI 句柄类型名保持与 NDK 头文件一致"
)]
type OH_AudioRenderer = std::os::raw::c_void;
type OhosWriteDataCallback = unsafe extern "C" fn(
    renderer: *mut OH_AudioRenderer,
    user_data: *mut c_void,
    audio_data: *mut c_void,
    audio_data_size: c_int,
) -> c_int;

#[link(name = "ohaudio")]
extern "C" {
    fn OH_AudioStreamBuilder_Create(
        builder: *mut *mut OH_AudioStreamBuilder,
        stream_type: c_int,
    ) -> c_int;
    fn OH_AudioStreamBuilder_Destroy(builder: *mut OH_AudioStreamBuilder) -> c_int;
    fn OH_AudioStreamBuilder_SetSamplingRate(
        builder: *mut OH_AudioStreamBuilder,
        rate: c_int,
    ) -> c_int;
    fn OH_AudioStreamBuilder_SetChannelCount(
        builder: *mut OH_AudioStreamBuilder,
        channel_count: c_int,
    ) -> c_int;
    fn OH_AudioStreamBuilder_SetSampleFormat(
        builder: *mut OH_AudioStreamBuilder,
        format: c_int,
    ) -> c_int;
    fn OH_AudioStreamBuilder_SetLatencyMode(
        builder: *mut OH_AudioStreamBuilder,
        latency_mode: c_int,
    ) -> c_int;
    fn OH_AudioStreamBuilder_SetRendererInfo(
        builder: *mut OH_AudioStreamBuilder,
        usage: c_int,
    ) -> c_int;
    fn OH_AudioStreamBuilder_SetRendererWriteDataCallback(
        builder: *mut OH_AudioStreamBuilder,
        callback: Option<OhosWriteDataCallback>,
        user_data: *mut c_void,
    ) -> c_int;
    fn OH_AudioStreamBuilder_GenerateRenderer(
        builder: *mut OH_AudioStreamBuilder,
        renderer: *mut *mut OH_AudioRenderer,
    ) -> c_int;
    fn OH_AudioRenderer_Start(renderer: *mut OH_AudioRenderer) -> c_int;
    fn OH_AudioRenderer_Pause(renderer: *mut OH_AudioRenderer) -> c_int;
    fn OH_AudioRenderer_Stop(renderer: *mut OH_AudioRenderer) -> c_int;
    fn OH_AudioRenderer_Release(renderer: *mut OH_AudioRenderer) -> c_int;
    fn OH_AudioRenderer_GetSamplingRate(renderer: *mut OH_AudioRenderer, rate: *mut c_int)
        -> c_int;
    fn OH_AudioRenderer_GetChannelCount(
        renderer: *mut OH_AudioRenderer,
        channel_count: *mut c_int,
    ) -> c_int;
    fn OH_AudioRenderer_GetSampleFormat(
        renderer: *mut OH_AudioRenderer,
        sample_format: *mut c_int,
    ) -> c_int;
}

// =========================================================================
// 输出格式
// =========================================================================

/// 共享混音器输出格式：F32（API 17+，本工程 compatibleSdkVersion 18）优先，
/// 协商失败回退 S16（全版本支持）。系统可能改写请求格式，创建后按实际回读。
#[derive(Clone, Copy, PartialEq)]
enum OutFormat {
    F32,
    S16,
}

impl OutFormat {
    fn ohos_format(self) -> c_int {
        match self {
            Self::F32 => AUDIOSTREAM_SAMPLE_F32LE,
            Self::S16 => AUDIOSTREAM_SAMPLE_S16LE,
        }
    }

    fn bytes_per_sample(self) -> usize {
        match self {
            Self::F32 => 4,
            Self::S16 => 2,
        }
    }

    fn of_ohos(fmt: c_int) -> Option<Self> {
        match fmt {
            AUDIOSTREAM_SAMPLE_F32LE => Some(Self::F32),
            AUDIOSTREAM_SAMPLE_S16LE => Some(Self::S16),
            _ => None,
        }
    }
}

/// f32 → 设备格式字节（小端 LE），带限幅。
fn push_sample_bytes(buf: &mut Vec<u8>, sample: f32, fmt: OutFormat) {
    let clamped = sample.clamp(-1.0, 1.0);
    match fmt {
        OutFormat::F32 => buf.extend_from_slice(&clamped.to_le_bytes()),
        OutFormat::S16 => {
            let val = (clamped * 32767.0) as i16;
            buf.extend_from_slice(&val.to_le_bytes());
        }
    }
}

// =========================================================================
// 进度与管线共享态
// =========================================================================

struct OhosProgress {
    /// 已被写回调消费的交错样本数（对齐 android 在写入点计数）。
    samples_played: AtomicU64,
    sample_rate: AtomicU32,
    channels: AtomicU32,
    /// 源总时长（毫秒），供 Flutter 侧在 DSP 管线播放时更新进度条。
    duration_ms: AtomicU64,
    /// 跳过静音累计丢弃的交错样本数（与 SilenceSkipProducer 共享同一计数器）。
    /// 位置上报要把它加回去，UI 才停留在原曲时间轴上。
    skipped_samples: Arc<AtomicU64>,
    /// 无缝拼接次数：Dart 轮询到变化即知「已经切到下一首了」。
    transition_seq: AtomicU64,
}

impl OhosProgress {
    fn new() -> Self {
        Self {
            samples_played: AtomicU64::new(0),
            sample_rate: AtomicU32::new(0),
            channels: AtomicU32::new(0),
            duration_ms: AtomicU64::new(0),
            skipped_samples: Arc::new(AtomicU64::new(0)),
            transition_seq: AtomicU64::new(0),
        }
    }
}

/// 管线线程 → 写回调的共享态：环形字节缓冲 + 进度 + 每样本字节数。
/// 回调以裸指针访问（userData），生命周期由管线线程与控制器各持一份
/// Arc 保证：renderer Release 之后不再有回调，随后 Arc 才释放。
struct PipeShared {
    ring: Mutex<RingInner>,
    progress: Arc<OhosProgress>,
    bytes_per_sample: AtomicU32,
}

struct RingInner {
    buf: VecDeque<u8>,
}

// SAFETY: PipeShared 仅含 Mutex<VecDeque<u8>>、Arc<原子计数> 与 AtomicU32，全部为
// Send + Sync；回调以裸指针访问的独占期由 Arc 生命周期与 renderer 释放顺序保证。
unsafe impl Send for PipeShared {}
// SAFETY: 同上，跨线程共享访问均通过 Mutex/原子类型同步。
unsafe impl Sync for PipeShared {}

// =========================================================================
// 运行时命令（对齐 android ExclusiveCommand 的共享子集）
// =========================================================================

#[allow(
    clippy::large_enum_variant,
    reason = "命令队列低频创建，单次 move 成本低于热路径额外 Box 解引用"
)]
enum OhosCommand {
    Seek {
        time_secs: f64,
        is_playing: bool,
    },
    Stop,
    Pause,
    Resume,
    SetVolume(f32),
    SetVolumeBalanceGain(f32),
    SetEqualizer(EqualizerSettings),
    SetSoundEffect(SoundEffectSettings),
    /// 直出切换在共享模式下仅作 DSP 旁路开关（对齐 android 共享路径行为）。
    SetBitPerfect(bool),
    SetSkipSilence {
        enabled: bool,
        threshold_db: f32,
        keep_ms: u32,
    },
    SetNext {
        path: String,
        stream_cache_url: Option<String>,
        /// 头部参数保留以对齐 android 管线签名；ohos 侧在线源不走无缝
        /// 拼接（prepare_next_source 直接拒绝），消费侧不解包。
        #[allow(dead_code, reason = "跨端兼容/保留接口：供宿主薄壳或后续功能使用")]
        stream_cache_headers_json: Option<String>,
    },
    CancelNext,
    SetCrossfade(u32),
}

fn set_exit_reason(last_error: &Mutex<Option<String>>, msg: String) {
    if let Ok(mut slot) = last_error.lock() {
        *slot = Some(msg);
    }
}

// =========================================================================
// 播放控制器
// =========================================================================

struct OhosPlayback {
    tx: Sender<OhosCommand>,
    join_handle: Option<thread::JoinHandle<()>>,
    progress: Arc<OhosProgress>,
    device_name: String,
    /// DSP 旁路当前状态（供外部查询，工作线程持有同一 Arc）。
    bit_perfect: Arc<AtomicBool>,
    /// 工作线程是否仍在运行（false=播放结束/异常退出，供 Flutter 检测回退）。
    running: Arc<AtomicBool>,
    /// 工作线程退出原因（空=正常 Stop）。
    last_error: Arc<Mutex<Option<String>>>,
    /// USB 拉取模式：管线环形缓冲句柄，供 FFI（xianyu_ohos_usb_*）拉取；
    /// None = OHAudio 共享模式（ring 只在写回调内消费）。
    /// 生命周期：随 OhosPlayback 存续，Stop 先 join 管线线程再 drop，
    /// FFI 侧不会读到悬空指针。
    usb_ring: Option<Arc<PipeShared>>,
    /// 会话取消标志：停止/替换/Drop 时置位，工作线程在阻塞读与轮询里快速退出。
    abort: Arc<AtomicBool>,
}

impl Drop for OhosPlayback {
    fn drop(&mut self) {
        self.abort.store(true, Ordering::SeqCst);
        self.running.store(false, Ordering::Relaxed);
        let _ = self.tx.send(OhosCommand::Stop);
        if let Some(handle) = self.join_handle.take() {
            let _ = crate::player::control_util::join_handle_bounded(
                handle,
                Duration::from_millis(200),
            );
        }
    }
}

static INSTANCE: OnceLock<Mutex<Option<OhosPlayback>>> = OnceLock::new();

fn instance() -> &'static Mutex<Option<OhosPlayback>> {
    INSTANCE.get_or_init(|| Mutex::new(None))
}

/// start/stop 串行控制闸：覆盖「停旧 → 起新 → 安装」，锁内不做阻塞 join。
static CONTROL: OnceLock<Mutex<()>> = OnceLock::new();

fn control() -> &'static Mutex<()> {
    CONTROL.get_or_init(|| Mutex::new(()))
}

/// 取走当前实例并尽力停止（调用方必须已持有 CONTROL 锁）。
fn stop_current_locked() {
    let taken = {
        let mut guard = crate::player::control_util::lock_unpoison(instance());
        guard.take()
    };
    let Some(mut playback) = taken else {
        return;
    };
    playback.abort.store(true, Ordering::SeqCst);
    playback.running.store(false, Ordering::Relaxed);
    let _ = playback.tx.send(OhosCommand::Stop);
    if let Some(handle) = playback.join_handle.take() {
        let _ =
            crate::player::control_util::join_handle_bounded(handle, Duration::from_millis(500));
    }
}

// =========================================================================
// 公共 API（由 output/mod.rs 按 cfg 路由）
// =========================================================================

pub fn start_exclusive_playback(mut request: ExclusivePlayRequest) -> Result<String, CoreError> {
    // shared = OHAudio 系统混音器；非 shared = USB 拉取独占（ArkTS claim UAC）。
    // USB 模式允许 bit-perfect（DSP 旁路），共享模式维持强制关闭。
    let usb_mode = !request.shared_mode;
    if !usb_mode {
        request.bit_perfect = false;
    }
    // SSRF 纵深：HTTP 直链为 IP 字面量且命中禁区时拒绝（对齐 android 路径）。
    // 放行本机回环——在线播放的 DSP 管线输入是 Dart 本地回环代理 URL。
    if request.path.starts_with("http://") || request.path.starts_with("https://") {
        crate::security::ssrf::validate_url_ip_literal_allow_loopback(&request.path)
            .map_err(|e| format!("播放链接校验失败: {e}"))?;
    }
    // 全程持控制闸：并发 start 串行化（避免双流齐开/旧线程晚写覆盖新实例）。
    let _control = crate::player::control_util::lock_unpoison(control());
    stop_current_locked();
    take_decoder_error();
    // 同 android_aaudio：清空跨曲目残留的流缓存 EOF 诊断，避免本地曲目
    // 死亡消息混入上一首在线曲目的下载诊断。
    let _ = crate::player::stream_cache::take_eof_diag();

    let progress = Arc::new(OhosProgress::new());
    let (tx, rx) = mpsc::channel::<OhosCommand>();
    let (init_tx, init_rx) =
        mpsc::sync_channel::<Result<(String, u32, u16, Option<Arc<PipeShared>>), CoreError>>(1);
    let progress_clone = progress.clone();
    let bit_perfect = Arc::new(AtomicBool::new(request.bit_perfect));
    let bit_perfect_clone = bit_perfect.clone();
    let running = Arc::new(AtomicBool::new(true));
    let running_clone = running.clone();
    let last_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let last_error_clone = last_error.clone();
    let abort = Arc::new(AtomicBool::new(false));
    let abort_clone = abort.clone();

    let stream_cache = request.stream_cache_url.is_some();

    let handle = thread::Builder::new()
        .name("xy-ohos-audio".to_string())
        .spawn(move || {
            run_ohos_playback(
                request,
                rx,
                init_tx,
                progress_clone,
                bit_perfect_clone,
                running_clone,
                last_error_clone,
                abort_clone,
            );
        })
        .map_err(|e| e.to_string())?;

    // 初始化等待窗口：流缓存直读含最小缓冲等待，最宽；其余模式一致。
    let init_wait = if stream_cache {
        Duration::from_secs(15)
    } else {
        Duration::from_secs(6)
    };
    let (device_name, usb_ring) = match init_rx.recv_timeout(init_wait) {
        Ok(Ok((name, sr, ch, ring))) => {
            progress.sample_rate.store(sr, Ordering::Relaxed);
            progress.channels.store(ch as u32, Ordering::Relaxed);
            (name, ring)
        }
        Ok(Err(e)) => {
            abort.store(true, Ordering::SeqCst);
            running.store(false, Ordering::Relaxed);
            let _ = tx.send(OhosCommand::Stop);
            drop(tx);
            let _ = crate::player::control_util::join_handle_bounded(
                handle,
                Duration::from_millis(500),
            );
            return Err(e);
        }
        Err(_) => {
            abort.store(true, Ordering::SeqCst);
            running.store(false, Ordering::Relaxed);
            let _ = tx.send(OhosCommand::Stop);
            drop(tx);
            let _ = crate::player::control_util::join_handle_bounded(
                handle,
                Duration::from_millis(500),
            );
            return Err(CoreError::from("音频管线初始化超时".to_string()));
        }
    };

    let playback = OhosPlayback {
        tx,
        join_handle: Some(handle),
        progress,
        device_name: device_name.clone(),
        bit_perfect,
        running,
        last_error,
        usb_ring,
        abort,
    };

    let mut guard = crate::player::control_util::lock_unpoison(instance());
    *guard = Some(playback);

    Ok(device_name)
}

pub fn stop_exclusive_playback() {
    // 持控制闸与进行中的 start 串行；实例从全局槽位取走后立即释放 instance
    // 全局锁，再在锁外发 Stop 并做有界等待（超时 detach），绝不阻塞所有查询/控制 API。
    let _control = crate::player::control_util::lock_unpoison(control());
    stop_current_locked();
}

pub fn seek_exclusive(time_secs: f64, is_playing: bool) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::Seek {
                time_secs,
                is_playing,
            });
        }
    }
}

pub fn set_exclusive_volume(volume: f32) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::SetVolume(volume));
        }
    }
}

pub fn set_exclusive_volume_balance_gain(gain: f32) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::SetVolumeBalanceGain(gain));
        }
    }
}

pub fn set_exclusive_equalizer(settings_json: &str) -> Result<(), CoreError> {
    let settings: EqualizerSettings = if settings_json.is_empty() {
        EqualizerSettings::default()
    } else {
        serde_json::from_str(settings_json).map_err(|e| e.to_string())?
    };
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::SetEqualizer(settings));
        }
    }
    Ok(())
}

pub fn set_exclusive_sound_effect(settings_json: &str) -> Result<(), CoreError> {
    let settings: SoundEffectSettings = if settings_json.is_empty() {
        SoundEffectSettings::default()
    } else {
        serde_json::from_str(settings_json).map_err(|e| e.to_string())?
    };
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::SetSoundEffect(settings));
        }
    }
    Ok(())
}

pub fn pause_exclusive() {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::Pause);
        }
    }
}

pub fn resume_exclusive() {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::Resume);
        }
    }
}

pub fn set_exclusive_bit_perfect(enabled: bool) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::SetBitPerfect(enabled));
        }
    }
}

pub fn is_exclusive_bit_perfect() -> bool {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            return playback.bit_perfect.load(Ordering::Relaxed);
        }
    }
    false
}

pub fn set_exclusive_skip_silence(enabled: bool, threshold_db: f32, keep_ms: u32) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::SetSkipSilence {
                enabled,
                threshold_db,
                keep_ms,
            });
        }
    }
}

pub fn set_exclusive_next(
    path: String,
    stream_cache_url: Option<String>,
    stream_cache_headers_json: Option<String>,
) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::SetNext {
                path,
                stream_cache_url,
                stream_cache_headers_json,
            });
        }
    }
}

pub fn cancel_exclusive_next() {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::CancelNext);
        }
    }
}

pub fn set_exclusive_crossfade(ms: u32) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(OhosCommand::SetCrossfade(ms));
        }
    }
}

pub fn is_exclusive_active() -> bool {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            return playback.running.load(Ordering::Relaxed);
        }
    }
    false
}

pub fn get_exclusive_position_secs() -> f64 {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let samples = playback.progress.samples_played.load(Ordering::Relaxed);
            let skipped = playback.progress.skipped_samples.load(Ordering::Relaxed);
            let rate = playback.progress.sample_rate.load(Ordering::Relaxed);
            let channels = playback.progress.channels.load(Ordering::Relaxed).max(1);
            if rate > 0 {
                // 位置 = (已消费 + 被跳过的静音) / 帧率：跳过静音后仍是原曲时间轴
                return (samples + skipped) as f64 / (rate as f64 * channels as f64);
            }
        }
    }
    0.0
}

pub fn get_exclusive_sample_rate() -> u32 {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            return playback.progress.sample_rate.load(Ordering::Relaxed);
        }
    }
    0
}

pub fn get_exclusive_channels() -> u16 {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            return playback.progress.channels.load(Ordering::Relaxed) as u16;
        }
    }
    0
}

pub fn get_exclusive_device_info() -> String {
    let (
        active,
        device_name,
        sample_rate,
        channels,
        bit_perfect,
        duration_ms,
        last_error,
        transition_seq,
    ) = if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            (
                playback.running.load(Ordering::Relaxed),
                playback.device_name.clone(),
                playback.progress.sample_rate.load(Ordering::Relaxed),
                playback.progress.channels.load(Ordering::Relaxed) as u16,
                playback.bit_perfect.load(Ordering::Relaxed),
                playback.progress.duration_ms.load(Ordering::Relaxed),
                playback
                    .last_error
                    .lock()
                    .ok()
                    .and_then(|e| e.clone())
                    .unwrap_or_default(),
                playback.progress.transition_seq.load(Ordering::Relaxed),
            )
        } else {
            (false, String::new(), 0, 0, false, 0, String::new(), 0)
        }
    } else {
        (false, String::new(), 0, 0, false, 0, String::new(), 0)
    };
    serde_json::json!({
        "active": active,
        "deviceName": device_name,
        "sampleRate": sample_rate,
        "channels": channels,
        "bitPerfect": bit_perfect,
        "durationSecs": duration_ms as f64 / 1000.0,
        "lastError": last_error,
        "transitionSeq": transition_seq,
    })
    .to_string()
}

// =========================================================================
// 工作线程
// =========================================================================

#[path = "ohos_audio_pipeline.rs"]
mod pipeline;
use pipeline::*;
pub use pipeline::*;

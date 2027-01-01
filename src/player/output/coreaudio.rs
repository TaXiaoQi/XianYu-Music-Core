//! iOS CoreAudio 共享模式输出（仅 `target_os = "ios"`）。
//!
//! 对齐 `android_aaudio` / `ohos_audio` 共享路径语义：Symphonia 解码 →
//! DSP 全链（响度归一 / EQ / 音效 / 变速变调 / 用户音量 / 安全限幅）→
//! PCM 交系统音频硬件。输出层用 cpal（CoreAudio host，AURemoteIO）：
//! 管线线程产出交错 f32 写入环形缓冲，cpal 渲染回调在系统音频线程搬运
//! 到设备，欠载补零维持时间轴。
//!
//! 平台边界：
//! - iOS 无 USB 独占途径（第三方 App 不能 claim UAC），`shared_mode=false`
//!   直接报错，Dart 侧 `_tryStartExclusive` 失败自然回落 DSP 管线；
//! - AVAudioSession（category/激活/中断/路由）Rust 侧做不了，由 Swift 侧
//!   `IosAudioSessionPlugin` 配合：Dart 起播前 `configurePipeline` 激活
//!   `.playback` 会话，中断/路由变化经 MethodChannel 回传 Dart 处理
//!   （audio_session 插件的 interruption 流在 iOS 同样生效，双路信号幂等）；
//! - 采样率：cpal 流按设备默认输出格式（硬件当前 rate）创建，管线输出与
//!   设备 rate 不一致时用 rubato FftFixedIn 流式重采样（起播前 Dart 已把
//!   源采样率作为 AVAudioSession 偏好提交，一致时零重采样直通）；
//! - 后台播放：`UIBackgroundModes=audio` 已配置 + `.playback` 会话激活
//!   即可后台续播，无需额外保活；
//! - 静音键：`.playback` category 本身不受静音键影响。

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
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

// rubato Resampler trait 提供 input_frames_next / process_into_buffer 等方法
use rubato::Resampler;

// cpal Device/Host/Stream 能力方法分属三个 trait（0.15 起收拢在 cpal::traits）
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

// =========================================================================
// 进度与管线共享态
// =========================================================================

/// 进度共享态。双时间轴记账：
/// - 设备域：cpal 回调消费的交错样本数（dev_rate/dev_channels）；
/// - 源域：跳过静音丢弃的交错样本数（src_rate/playback_channels，由
///   SilenceSkipProducer 累加）。
/// 位置 = 设备域真实时间 × (源率/有效率) + 跳过静音补偿 − 重采样群延迟。
/// 有效率（eff_rate）是变速变调后的 DSP 输出率，除回源率即得原曲时间轴
/// （对齐 ohos_audio 的 eff_rate 语义）。
struct IosProgress {
    samples_dev: AtomicU64,
    dev_rate: AtomicU32,
    dev_channels: AtomicU32,
    eff_rate: AtomicU32,
    playback_channels: AtomicU32,
    src_rate: AtomicU32,
    /// 流式重采样器群延迟（设备域帧数），0 = 无重采样直通。
    resample_delay_frames: AtomicU32,
    /// 源总时长（毫秒），供 Flutter 在 DSP 管线播放时更新进度条。
    duration_ms: AtomicU64,
    /// 跳过静音累计丢弃的源域交错样本数（与 SilenceSkipProducer 共享）。
    skipped_samples: Arc<AtomicU64>,
    /// 无缝拼接次数：Dart 轮询到变化即知「已经切到下一首了」。
    transition_seq: AtomicU64,
}

impl IosProgress {
    fn new() -> Self {
        Self {
            samples_dev: AtomicU64::new(0),
            dev_rate: AtomicU32::new(0),
            dev_channels: AtomicU32::new(0),
            eff_rate: AtomicU32::new(0),
            playback_channels: AtomicU32::new(0),
            src_rate: AtomicU32::new(0),
            resample_delay_frames: AtomicU32::new(0),
            duration_ms: AtomicU64::new(0),
            skipped_samples: Arc::new(AtomicU64::new(0)),
            transition_seq: AtomicU64::new(0),
        }
    }
}

/// 管线线程 → cpal 渲染回调的共享态：环形样本缓冲。
/// Mutex<VecDeque<f32>> 本身 Send+Sync，无需 unsafe 实现。
struct PipeShared {
    ring: Mutex<RingInner>,
    progress: Arc<IosProgress>,
}

struct RingInner {
    buf: VecDeque<f32>,
}

// =========================================================================
// 运行时命令（对齐 ohos OhosCommand 共享子集）
// =========================================================================

enum CoreAudioCommand {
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
    /// 直出切换在共享模式下仅作 DSP 旁路开关（对齐 android/ohos 共享路径）。
    SetBitPerfect(bool),
    SetSkipSilence {
        enabled: bool,
        threshold_db: f32,
        keep_ms: u32,
    },
    SetNext {
        path: String,
        stream_cache_url: Option<String>,
        /// 头部参数保留以对齐管线签名；iOS 侧在线源不走无缝拼接。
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

struct CoreAudioPlayback {
    tx: Sender<CoreAudioCommand>,
    join_handle: Option<thread::JoinHandle<()>>,
    progress: Arc<IosProgress>,
    device_name: String,
    /// DSP 旁路当前状态（供外部查询，工作线程持有同一 Arc）。
    bit_perfect: Arc<AtomicBool>,
    /// 工作线程是否仍在运行（false=播放结束/异常退出，供 Flutter 检测回退）。
    running: Arc<AtomicBool>,
    /// 工作线程退出原因（空=正常 Stop）。
    last_error: Arc<Mutex<Option<String>>>,
    /// 会话取消标志：停止/替换/Drop 时置位，工作线程在阻塞读与轮询里快速退出。
    abort: Arc<AtomicBool>,
}

impl Drop for CoreAudioPlayback {
    fn drop(&mut self) {
        self.abort.store(true, Ordering::SeqCst);
        self.running.store(false, Ordering::Relaxed);
        let _ = self.tx.send(CoreAudioCommand::Stop);
        if let Some(handle) = self.join_handle.take() {
            let _ = crate::player::control_util::join_handle_bounded(
                handle,
                Duration::from_millis(200),
            );
        }
    }
}

static INSTANCE: OnceLock<Mutex<Option<CoreAudioPlayback>>> = OnceLock::new();

fn instance() -> &'static Mutex<Option<CoreAudioPlayback>> {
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
    let _ = playback.tx.send(CoreAudioCommand::Stop);
    if let Some(handle) = playback.join_handle.take() {
        let _ =
            crate::player::control_util::join_handle_bounded(handle, Duration::from_millis(500));
    }
}

// =========================================================================
// 公共 API（由 output/mod.rs 按 cfg 路由）
// =========================================================================

pub fn start_exclusive_playback(request: ExclusivePlayRequest) -> Result<String, CoreError> {
    // iOS 仅共享模式（系统混音器）：USB 独占在 iOS 上没有合法途径。
    if !request.shared_mode {
        return Err(CoreError::from("USB 独占模式在 iOS 不可用".to_string()));
    }
    // 共享混音器不走 bit-perfect（无整数直出语义），对齐 android/ohos 共享路径。
    let mut request = request;
    request.bit_perfect = false;
    // SSRF 纵深：HTTP 直链为 IP 字面量且命中禁区时拒绝（对齐 android/ohos 路径）。
    // 放行本机回环——在线播放的 DSP 管线输入是 Dart 本地回环代理 URL。
    if request.path.starts_with("http://") || request.path.starts_with("https://") {
        crate::security::ssrf::validate_url_ip_literal_allow_loopback(&request.path)
            .map_err(|e| format!("播放链接校验失败: {e}"))?;
    }
    // 全程持控制闸：并发 start 串行化（避免双流齐开/旧线程晚写覆盖新实例）。
    let _control = crate::player::control_util::lock_unpoison(control());
    stop_current_locked();
    take_decoder_error();

    let progress = Arc::new(IosProgress::new());
    let (tx, rx) = mpsc::channel::<CoreAudioCommand>();
    let (init_tx, init_rx) = mpsc::sync_channel::<Result<(String, u32, u16), CoreError>>(1);
    let progress_clone = progress.clone();
    let bit_perfect = Arc::new(AtomicBool::new(false));
    let bit_perfect_clone = bit_perfect.clone();
    let running = Arc::new(AtomicBool::new(true));
    let running_clone = running.clone();
    let last_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let last_error_clone = last_error.clone();
    let abort = Arc::new(AtomicBool::new(false));
    let abort_clone = abort.clone();

    let stream_cache = request.stream_cache_url.is_some();

    let handle = thread::Builder::new()
        .name("xy-ios-audio".to_string())
        .spawn(move || {
            run_coreaudio_playback(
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
    let device_name = match init_rx.recv_timeout(init_wait) {
        Ok(Ok((name, dev_rate, dev_ch))) => {
            progress.dev_rate.store(dev_rate, Ordering::Relaxed);
            progress
                .dev_channels
                .store(dev_ch as u32, Ordering::Relaxed);
            name
        }
        Ok(Err(e)) => {
            abort.store(true, Ordering::SeqCst);
            running.store(false, Ordering::Relaxed);
            let _ = tx.send(CoreAudioCommand::Stop);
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
            let _ = tx.send(CoreAudioCommand::Stop);
            drop(tx);
            let _ = crate::player::control_util::join_handle_bounded(
                handle,
                Duration::from_millis(500),
            );
            return Err(CoreError::from("音频管线初始化超时".to_string()));
        }
    };

    let playback = CoreAudioPlayback {
        tx,
        join_handle: Some(handle),
        progress,
        device_name: device_name.clone(),
        bit_perfect,
        running,
        last_error,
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
            let _ = playback.tx.send(CoreAudioCommand::Seek {
                time_secs,
                is_playing,
            });
        }
    }
}

pub fn set_exclusive_volume(volume: f32) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(CoreAudioCommand::SetVolume(volume));
        }
    }
}

pub fn set_exclusive_volume_balance_gain(gain: f32) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback
                .tx
                .send(CoreAudioCommand::SetVolumeBalanceGain(gain));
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
            let _ = playback.tx.send(CoreAudioCommand::SetEqualizer(settings));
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
            let _ = playback.tx.send(CoreAudioCommand::SetSoundEffect(settings));
        }
    }
    Ok(())
}

pub fn pause_exclusive() {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(CoreAudioCommand::Pause);
        }
    }
}

pub fn resume_exclusive() {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(CoreAudioCommand::Resume);
        }
    }
}

pub fn set_exclusive_bit_perfect(enabled: bool) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(CoreAudioCommand::SetBitPerfect(enabled));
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
            let _ = playback.tx.send(CoreAudioCommand::SetSkipSilence {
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
            let _ = playback.tx.send(CoreAudioCommand::SetNext {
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
            let _ = playback.tx.send(CoreAudioCommand::CancelNext);
        }
    }
}

pub fn set_exclusive_crossfade(ms: u32) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(CoreAudioCommand::SetCrossfade(ms));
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
            let p = &playback.progress;
            let played = p.samples_dev.load(Ordering::Relaxed);
            let dev_rate = p.dev_rate.load(Ordering::Relaxed).max(1) as f64;
            let dev_ch = p.dev_channels.load(Ordering::Relaxed).max(1) as f64;
            let eff_rate = p.eff_rate.load(Ordering::Relaxed).max(1) as f64;
            let src_rate = p.src_rate.load(Ordering::Relaxed).max(1) as f64;
            let play_ch = p.playback_channels.load(Ordering::Relaxed).max(1) as f64;
            let delay_frames = p.resample_delay_frames.load(Ordering::Relaxed) as f64;
            let skipped = p.skipped_samples.load(Ordering::Relaxed) as f64;
            if p.dev_rate.load(Ordering::Relaxed) == 0 {
                return 0.0;
            }
            // 设备域真实时间 − 重采样群延迟，再映射回原曲时间轴
            let real_secs = (played as f64 / (dev_rate * dev_ch)) - delay_frames / dev_rate;
            let src_secs = real_secs * (src_rate / eff_rate);
            let skipped_secs = skipped / (src_rate * play_ch);
            return (src_secs + skipped_secs).max(0.0);
        }
    }
    0.0
}

pub fn get_exclusive_sample_rate() -> u32 {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            return playback.progress.dev_rate.load(Ordering::Relaxed);
        }
    }
    0
}

pub fn get_exclusive_channels() -> u16 {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            return playback.progress.dev_channels.load(Ordering::Relaxed) as u16;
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
                playback.progress.dev_rate.load(Ordering::Relaxed),
                playback.progress.dev_channels.load(Ordering::Relaxed) as u16,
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
// 流式重采样（rubato FftFixedIn；设备率 ≠ 管线率时启用）
// =========================================================================

#[path = "coreaudio_pipeline.rs"]
mod pipeline;
use pipeline::*;

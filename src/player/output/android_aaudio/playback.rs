//! 独占播放状态机：进度/命令通道、控制面 API 与后台播放循环。

use super::*;
use crate::error::CoreError;

pub struct ExclusiveProgress {
    pub samples_played: AtomicU64,
    pub sample_rate: AtomicU32,
    pub channels: AtomicU32,
    /// 源文件声道数（下混前），供 Flutter 侧显示 5.1/7.1 徽标。
    pub source_channels: AtomicU32,
    /// 源总时长（毫秒），供 Flutter 侧在 DSP 管线播放时更新进度条。
    duration_ms: AtomicU64,
    /// 跳过静音累计丢弃的交错样本数（与 SilenceSkipProducer 共享同一计数器）。
    /// 位置上报要把它加回去，UI 才停留在原曲时间轴上。
    skipped_samples: Arc<AtomicU64>,
    /// 无缝拼接次数：Dart 轮询到变化即知「已经切到下一首了」。
    transition_seq: AtomicU64,
}

impl ExclusiveProgress {
    fn new() -> Self {
        Self {
            samples_played: AtomicU64::new(0),
            sample_rate: AtomicU32::new(0),
            channels: AtomicU32::new(0),
            source_channels: AtomicU32::new(0),
            duration_ms: AtomicU64::new(0),
            skipped_samples: Arc::new(AtomicU64::new(0)),
            transition_seq: AtomicU64::new(0),
        }
    }

    /// 设置源总时长（毫秒）。DSD 直通路径解析容器头后补齐，供 Dart 进度条使用。
    pub(super) fn set_duration_ms(&self, ms: u64) {
        self.duration_ms.store(ms, Ordering::Relaxed);
    }
}

// =========================================================================
// 运行时命令
// =========================================================================

#[allow(
    clippy::large_enum_variant,
    reason = "命令队列低频创建，单次 move 成本低于热路径额外 Box 解引用"
)]
pub enum ExclusiveCommand {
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
    /// Bit-perfect 直出运行时切换：开启即绕过响度/EQ/音效/音量。
    SetBitPerfect(bool),
    /// 跳过静音运行时切换（开关 + 阈值 + 保留时长），无需重启管线。
    SetSkipSilence {
        enabled: bool,
        threshold_db: f32,
        keep_ms: u32,
    },
    /// 预排下一首：格式与当前流一致时，当前曲 EOF 处直接接上（无缝）。
    SetNext {
        path: String,
        stream_cache_url: Option<String>,
        stream_cache_headers_json: Option<String>,
    },
    /// 取消预排（手动切歌/插队/seek 越界时用）。
    CancelNext,
    /// 设置曲间交叉淡入淡出时长（毫秒，0 = 关闭），运行期可改。
    SetCrossfade(u32),
}

// =========================================================================
// 独占播放控制器
// =========================================================================

pub struct AndroidExclusivePlayback {
    tx: Sender<ExclusiveCommand>,
    join_handle: Option<thread::JoinHandle<()>>,
    progress: Arc<ExclusiveProgress>,
    device_name: String,
    /// Bit-perfect 直出当前状态（供外部查询，工作线程持有同一 Arc）。
    bit_perfect: Arc<AtomicBool>,
    /// 工作线程是否仍在运行（true=设备连接中且在播放循环内；
    /// false=USB DAC 断开或播放结束已退出，供 Flutter 侧检测热插拔并自动回退）。
    running: Arc<AtomicBool>,
    /// 工作线程退出原因（供 Flutter 侧日志诊断；空=正常 Stop）。
    last_error: Arc<Mutex<Option<String>>>,
    /// 会话取消标志：停止/替换/Drop 时置位，工作线程在阻塞读与轮询里快速退出。
    abort: Arc<AtomicBool>,
}

impl Drop for AndroidExclusivePlayback {
    fn drop(&mut self) {
        self.abort.store(true, Ordering::SeqCst);
        self.running.store(false, Ordering::Relaxed);
        let _ = self.tx.send(ExclusiveCommand::Stop);
        if let Some(handle) = self.join_handle.take() {
            let _ = crate::player::control_util::join_handle_bounded(
                handle,
                Duration::from_millis(200),
            );
        }
    }
}

// =========================================================================
// 全局实例
// =========================================================================

pub static INSTANCE: OnceLock<Mutex<Option<AndroidExclusivePlayback>>> = OnceLock::new();

pub fn instance() -> &'static Mutex<Option<AndroidExclusivePlayback>> {
    INSTANCE.get_or_init(|| Mutex::new(None))
}

/// start/stop 串行控制闸：覆盖「停旧 → 起新 → 安装」，但锁内不做阻塞 join。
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
    let _ = playback.tx.send(ExclusiveCommand::Stop);
    if let Some(handle) = playback.join_handle.take() {
        let _ =
            crate::player::control_util::join_handle_bounded(handle, Duration::from_millis(500));
    }
}

// =========================================================================
// 公共 API
// =========================================================================

pub fn start_exclusive_playback(mut request: ExclusivePlayRequest) -> Result<String, CoreError> {
    // 共享模式（日常 DSP 管线）不涉及 Bit-perfect 直出。
    if request.shared_mode {
        request.bit_perfect = false;
    }
    // SSRF 纵深：HTTP 直链为 IP 字面量且命中禁区时拒绝（对齐桌面端 play_audio
    // 入口校验）。放行本机回环——在线播放的 DSP 管线输入是 Dart 本地回环代理
    // URL（插件头注入/缓存伺服），属进程内合法链路；云元数据/私网等仍拒绝。
    if request.path.starts_with("http://") || request.path.starts_with("https://") {
        crate::security::ssrf::validate_url_ip_literal_allow_loopback(&request.path)
            .map_err(|e| format!("播放链接校验失败: {e}"))?;
    }
    // 全程持控制闸：并发 start 串行化，避免双流齐开/后完成者覆盖前者。
    let _control = crate::player::control_util::lock_unpoison(control());
    // 先停止已有实例
    stop_current_locked();
    // 清空上一会话的解码线程错误记录
    take_decoder_error();
    // 流缓存 EOF 诊断是全局槽位，本地曲目死亡消息会拼上上一首在线曲目
    // 的残留下载诊断（真机实测 SD 卡本地歌死亡消息混入 download_failed，
    // 误导定位），启动时一并清空。
    let _ = crate::player::stream_cache::take_eof_diag();

    let progress = Arc::new(ExclusiveProgress::new());
    let (tx, rx) = mpsc::channel::<ExclusiveCommand>();
    let (init_tx, init_rx) = mpsc::sync_channel::<Result<(String, u32, u16), CoreError>>(1);
    let progress_clone = progress.clone();
    let bit_perfect = Arc::new(AtomicBool::new(request.bit_perfect));
    let bit_perfect_clone = bit_perfect.clone();
    let running = Arc::new(AtomicBool::new(true));
    let running_clone = running.clone();
    let last_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let last_error_clone = last_error.clone();
    let abort = Arc::new(AtomicBool::new(false));
    let abort_clone = abort.clone();

    // 共享模式标记先取出：request 即将整体 move 进播放线程。
    let shared_mode = request.shared_mode;
    // 流缓存直读路径：播放线程需等最小缓冲（≤8s）+ 探测 + 初始 seek 追下载进度，
    // 放宽初始化等待窗口；超时仍由调用方回退 ExoPlayer。
    let stream_cache = request.stream_cache_url.is_some();

    let handle = thread::Builder::new()
        .name("xy-aaudio-exclusive".to_string())
        .spawn(move || {
            run_exclusive_playback(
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

    // 等待初始化结果。共享模式（在线流）需经代理向上游 CDN 拉取探测头，
    // 网络耗时高于本地文件，放宽到 6s；流缓存直读路径（在线直读）含最小
    // 缓冲等待与初始 seek 追下载，放宽到 15s；超时由调用方回退 ExoPlayer。
    let init_wait = if stream_cache {
        Duration::from_secs(15)
    } else if shared_mode {
        Duration::from_secs(6)
    } else {
        Duration::from_secs(3)
    };
    let device_name = match init_rx.recv_timeout(init_wait) {
        Ok(Ok((name, sr, ch))) => {
            progress.sample_rate.store(sr, Ordering::Relaxed);
            progress.channels.store(ch as u32, Ordering::Relaxed);
            name
        }
        Ok(Err(e)) => {
            abort.store(true, Ordering::SeqCst);
            running.store(false, Ordering::Relaxed);
            let _ = tx.send(ExclusiveCommand::Stop);
            drop(tx);
            let _ = crate::player::control_util::join_handle_bounded(
                handle,
                Duration::from_millis(500),
            );
            return Err(e);
        }
        Err(_) => {
            // 初始化超时：只通知工作线程退出，绝不无界 join。线程可能卡在
            // AAudio 开流/解码 I/O 上，调用方（FRB 工作线程）一旦跟着 join
            // 就会永久挂起，表现为点播放/切歌毫无反应。detach 后线程收到
            // 排队的 Stop 会在自己收尾时退出。
            abort.store(true, Ordering::SeqCst);
            running.store(false, Ordering::Relaxed);
            let _ = tx.send(ExclusiveCommand::Stop);
            drop(tx);
            let _ = crate::player::control_util::join_handle_bounded(
                handle,
                Duration::from_millis(500),
            );
            return Err(CoreError::from("AAudio 管线初始化超时".to_string()));
        }
    };

    let playback = AndroidExclusivePlayback {
        tx,
        join_handle: Some(handle),
        progress,
        device_name: device_name.clone(),
        bit_perfect,
        running,
        last_error,
        abort,
    };

    let previous = {
        let mut guard = crate::player::control_util::lock_unpoison(instance());
        guard.replace(playback)
    };
    // 正常路径下前面的 stop 已清空槽位；防御性兜底：旧实例在全局锁外停止。
    if let Some(old) = previous {
        drop(old);
    }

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
            let _ = playback.tx.send(ExclusiveCommand::Seek {
                time_secs,
                is_playing,
            });
        }
    }
}

pub fn set_exclusive_volume(volume: f32) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(ExclusiveCommand::SetVolume(volume));
        }
    }
}

/// 运行时更新独占管线的音量平衡（ReplayGain）目标增益，平滑渐变不中断播放。
pub fn set_exclusive_volume_balance_gain(gain: f32) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback
                .tx
                .send(ExclusiveCommand::SetVolumeBalanceGain(gain));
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
            let _ = playback.tx.send(ExclusiveCommand::SetEqualizer(settings));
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
            let _ = playback.tx.send(ExclusiveCommand::SetSoundEffect(settings));
        }
    }
    Ok(())
}

/// 暂停独占播放（保持进度，等待 resume 恢复）。
pub fn pause_exclusive() {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(ExclusiveCommand::Pause);
        }
    }
}

/// 从暂停恢复独占播放。
pub fn resume_exclusive() {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(ExclusiveCommand::Resume);
        }
    }
}

/// 运行时切换 Bit-perfect 直出。开启时 DSP 全部旁通、音量置 1.0；
/// 关闭时恢复当前响度/EQ/音效/音量。
pub fn set_exclusive_bit_perfect(enabled: bool) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(ExclusiveCommand::SetBitPerfect(enabled));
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

/// 运行时切换跳过静音（开关 + 阈值 + 保留时长），不需要重启管线。
pub fn set_exclusive_skip_silence(enabled: bool, threshold_db: f32, keep_ms: u32) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(ExclusiveCommand::SetSkipSilence {
                enabled,
                threshold_db,
                keep_ms,
            });
        }
    }
}

/// 预排下一首用于无缝拼接；格式不一致或准备失败时自动退回普通切歌。
pub fn set_exclusive_next(
    path: String,
    stream_cache_url: Option<String>,
    stream_cache_headers_json: Option<String>,
) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(ExclusiveCommand::SetNext {
                path,
                stream_cache_url,
                stream_cache_headers_json,
            });
        }
    }
}

/// 取消预排（手动切歌 / 插队 / seek 越界时调用）。
pub fn cancel_exclusive_next() {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(ExclusiveCommand::CancelNext);
        }
    }
}

/// 设置曲间交叉淡入淡出时长（毫秒，0 = 关闭）。运行期可改，不用重启管线。
pub fn set_exclusive_crossfade(ms: u32) {
    if let Ok(guard) = instance().lock() {
        if let Some(playback) = guard.as_ref() {
            let _ = playback.tx.send(ExclusiveCommand::SetCrossfade(ms));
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
                // 位置 = (已输出 + 被跳过的静音) / 帧率：跳过静音后仍是原曲时间轴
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

/// 查询当前独占播放输出设备/格式信息（用于前端展示已选输出）。
/// `active` 反映工作线程真实运行态：USB DAC 拔出或播放结束后为 false，
/// 供前端检测热插拔断开并自动回退到普通播放。
/// 返回 `{"active":bool,"deviceName":String,"sampleRate":u32,"channels":u16,"sourceChannels":u32,"bitPerfect":bool}` JSON。
pub fn get_exclusive_device_info() -> String {
    let (
        active,
        device_name,
        sample_rate,
        channels,
        source_channels,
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
                playback.progress.source_channels.load(Ordering::Relaxed),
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
            (false, String::new(), 0, 0, 0, false, 0, String::new(), 0)
        }
    } else {
        (false, String::new(), 0, 0, 0, false, 0, String::new(), 0)
    };
    serde_json::json!({
        "active": active,
        "deviceName": device_name,
        "sampleRate": sample_rate,
        "channels": channels,
        "sourceChannels": source_channels,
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

#[path = "playback_runtime.rs"]
mod runtime;
use runtime::*;
pub use runtime::*;

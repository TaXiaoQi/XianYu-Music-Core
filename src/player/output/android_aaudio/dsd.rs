//! DSD（dsf/dff）DoP 直通输出路径。

use super::*;
use crate::error::CoreError;

/// 是否为 DSD 容器文件（dsf/dff）。
pub fn is_dsd_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".dsf") || lower.ends_with(".dff") || lower.ends_with(".dsd")
}

/// DSD 原生 DoP 直出：读 1-bit DSD 流按 DoP 1.0 打包成 24-bit 帧，
/// 直接写入支持 DoP 的 DSD-DAC（AAudio 独占 I24），绕过音量/EQ/音效 DSP。
pub fn run_dsd_passthrough(
    request: ExclusivePlayRequest,
    lib: AAudioLib,
    cmd_rx: Receiver<ExclusiveCommand>,
    init_tx: SyncSender<Result<(String, u32, u16), CoreError>>,
    progress: Arc<ExclusiveProgress>,
    bit_perfect: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    abort: Arc<AtomicBool>,
) {
    let dsd = match parse_dsd_info(&request.path) {
        Ok(info) => info,
        Err(e) => {
            let _ = init_tx.send(Err(CoreError::from(format!("DSD 头解析失败: {e}"))));
            return;
        }
    };
    if dsd.is_dst {
        let _ = init_tx.send(Err(CoreError::from(
            "DST 压缩 DSD 暂不支持直出，请转未压缩 DSD 后再试".to_string(),
        )));
        return;
    }
    let dop_rate = match crate::player::dsd_dop::dop_pcm_rate(dsd.dsd_rate) {
        Some(r) => r,
        None => {
            let _ = init_tx.send(Err(CoreError::from(format!(
                "DSD 采样率 {} 不适用于 DoP 打包",
                dsd.dsd_rate
            ))));
            return;
        }
    };
    let channels = dsd.channels.max(1);

    // 打开 DoP DAC：仅尝试 24-bit packed 独占流。
    // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
    let (stream, stream_rate, stream_channels) = match unsafe {
        try_open_stream(
            &lib,
            request.device_id,
            dop_rate,
            channels,
            DeviceFormat::I24Packed,
            false,
        )
    } {
        Ok(s) => {
            // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
            let actual_rate = unsafe { (lib.stream_get_sample_rate)(s) } as u32;
            // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
            let actual_channels = unsafe { (lib.stream_get_channel_count)(s) } as u16;
            (s, actual_rate, actual_channels)
        }
        Err(e) => {
            let _ = init_tx.send(Err(CoreError::from(format!(
                "无法打开 DoP 音频流（{dop_rate}Hz/24bit 独占）: {e}"
            ))));
            return;
        }
    };

    let mut dop = match DopStreamSource::open(&request.path, &dsd) {
        Ok(d) => d,
        Err(e) => {
            let _ = init_tx.send(Err(CoreError::from(format!("打开 DSD 数据区失败: {e}"))));
            // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
            unsafe { (lib.stream_close)(stream) };
            return;
        }
    };

    progress.sample_rate.store(dop_rate, Ordering::Relaxed);
    progress.set_duration_ms(dsd.duration_seconds() as u64 * 1000);
    progress
        .channels
        .store(stream_channels as u32, Ordering::Relaxed);
    progress.samples_played.store(
        (request.start_time_secs * dop_rate as f64 * stream_channels as f64) as u64,
        Ordering::Relaxed,
    );

    if request.start_time_secs > 0.0 {
        let target = (request.start_time_secs * dop_rate as f64) as u64;
        let _ = dop.seek_to_frame(target);
    }

    // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
    let start_result = unsafe { (lib.stream_request_start)(stream) };
    if start_result != AAUDIO_OK {
        // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
        let msg = unsafe { lib.result_text(start_result) };
        let _ = init_tx.send(Err(CoreError::from(format!("AAudio 启动失败: {msg}"))));
        // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
        unsafe { (lib.stream_close)(stream) };
        return;
    }

    let device_name = format!(
        "DSD {}/DoP ({}Hz, {}ch, 24bit)",
        dsd.dsd_rate, stream_rate, stream_channels
    );
    if init_tx
        .send(Ok((device_name, stream_rate, stream_channels)))
        .is_err()
    {
        // 调用方已放弃等待（初始化超时/被替换）：不再进入播放循环
        running.store(false, Ordering::Relaxed);
        // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口。
        unsafe {
            (lib.stream_request_stop)(stream);
            (lib.stream_close)(stream);
        }
        return;
    }

    let timeout_ns: i64 = 20_000_000; // 20ms
    let mut is_paused = !request.is_playing;

    loop {
        if abort.load(Ordering::SeqCst) {
            break;
        }
        match cmd_rx.try_recv() {
            Ok(ExclusiveCommand::Stop) => break,
            Ok(ExclusiveCommand::Seek {
                time_secs,
                is_playing: play,
            }) => {
                // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
                let _ = unsafe { (lib.stream_request_pause)(stream) };
                let target = (time_secs * dop_rate as f64) as u64;
                let _ = dop.seek_to_frame(target);
                is_paused = !play;
                progress.samples_played.store(
                    (time_secs * dop_rate as f64 * stream_channels as f64) as u64,
                    Ordering::Relaxed,
                );
                let _ = if play {
                    // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
                    unsafe { (lib.stream_request_start)(stream) }
                } else {
                    AAUDIO_OK
                };
            }
            Ok(ExclusiveCommand::Pause) => {
                // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
                let _ = unsafe { (lib.stream_request_pause)(stream) };
                is_paused = true;
            }
            Ok(ExclusiveCommand::Resume) => {
                is_paused = false;
                // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
                let _ = unsafe { (lib.stream_request_start)(stream) };
            }
            Ok(ExclusiveCommand::SetBitPerfect(_)) => {
                // DSD 原生直出天然 bit-perfect，保持状态开启。
                bit_perfect.store(true, Ordering::Relaxed);
            }
            // DSD 直出下音量、增益、EQ、音效、跳过静音与无缝预排均被绕过，
            // 命令直接忽略（DoP 直通要求样本逐帧对齐，剪静音/拼接都会破坏）。
            Ok(ExclusiveCommand::SetVolume(_))
            | Ok(ExclusiveCommand::SetVolumeBalanceGain(_))
            | Ok(ExclusiveCommand::SetEqualizer(_))
            | Ok(ExclusiveCommand::SetSoundEffect(_))
            | Ok(ExclusiveCommand::SetSkipSilence { .. })
            | Ok(ExclusiveCommand::SetNext { .. })
            | Ok(ExclusiveCommand::CancelNext)
            | Ok(ExclusiveCommand::SetCrossfade(_)) => {}
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => break,
        }

        if is_paused {
            thread::sleep(Duration::from_millis(10));
            continue;
        }

        // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
        let available = unsafe { lib.available_frames(stream) };
        if available <= 0 {
            thread::sleep(Duration::from_millis(5));
            continue;
        }

        let max_frames = (available as usize).min(4096);
        let mut dop_buf: Vec<u8> = Vec::with_capacity(max_frames * stream_channels as usize * 3);
        let produced = match dop.next_frames(&mut dop_buf, max_frames) {
            Ok(n) => n,
            Err(e) => {
                set_exit_reason!(last_error, format!("DoP生成错误({e})"));
                break;
            }
        };
        if produced == 0 {
            // EOF
            set_exit_reason!(
                last_error,
                format!(
                    "DoP EOF(已播{}样本)",
                    progress.samples_played.load(Ordering::Relaxed)
                )
            );
            break;
        }
        // 循环写完 produced 帧：部分写入不丢尾段，进度按实际写出的帧数累计。
        let mut written_total: usize = 0;
        let mut write_failed = false;
        while written_total < produced {
            if abort.load(Ordering::SeqCst) {
                break;
            }
            // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口；
            // 指针偏移不超过 dop_buf 长度，剩余帧数 <= produced。
            let written = unsafe {
                (lib.stream_write)(
                    stream,
                    dop_buf
                        .as_ptr()
                        .add(written_total * stream_channels as usize * 3)
                        as *const std::os::raw::c_void,
                    (produced - written_total) as i32,
                    timeout_ns,
                )
            };
            if written < 0 {
                set_exit_reason!(
                    last_error,
                    format!(
                        "DoP stream_write错误({} 已播{}样本)",
                        // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
                        unsafe { lib.result_text(written as i32) },
                        progress.samples_played.load(Ordering::Relaxed)
                    )
                );
                write_failed = true;
                break;
            }
            if written == 0 {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            written_total += written as usize;
        }
        if written_total > 0 {
            progress.samples_played.fetch_add(
                written_total as u64 * stream_channels as u64,
                Ordering::Relaxed,
            );
        }
        if write_failed {
            break;
        }
    }

    running.store(false, Ordering::Relaxed);
    // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
    unsafe {
        (lib.stream_request_stop)(stream);
        (lib.stream_close)(stream);
    }
}

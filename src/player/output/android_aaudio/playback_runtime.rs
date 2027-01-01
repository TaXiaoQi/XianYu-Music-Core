use super::*;

/// 准备「下一首」的采样来源（无缝拼接用）。
///
/// 目前只处理本地文件与直链：在线源需要 Dart 侧先解析直链并预热流缓存，
/// 未预热时这里不阻塞等待（等不到反而拖慢切歌），直接退回普通切歌。
pub fn prepare_next_source(
    path: &str,
    stream_cache_url: Option<&str>,
    _stream_cache_headers: Option<&std::collections::HashMap<String, String>>,
    skip_state: &Arc<crate::player::silence_skip::SkipSilenceState>,
) -> Result<crate::player::queue_producer::PreparedSource, CoreError> {
    if stream_cache_url.is_some() {
        return Err(CoreError::from(
            "在线源暂不走无缝拼接（需先预热流缓存）".to_string(),
        ));
    }
    let decoder = SymphoniaDecoder::open(path, None, None)?;
    let rate = decoder.sample_rate;
    let channels = decoder.channels;
    let duration = decoder.total_duration;
    Ok(crate::player::queue_producer::PreparedSource {
        producer: Box::new(crate::player::silence_skip::SilenceSkipProducer::new(
            decoder,
            channels,
            rate,
            skip_state.clone(),
        )),
        sample_rate: rate,
        channels,
        duration,
    })
}

pub fn run_exclusive_playback(
    request: ExclusivePlayRequest,
    cmd_rx: Receiver<ExclusiveCommand>,
    init_tx: SyncSender<Result<(String, u32, u16), CoreError>>,
    progress: Arc<ExclusiveProgress>,
    bit_perfect: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    abort: Arc<AtomicBool>,
) {
    crate::player::stream_cache::set_thread_reader_abort(abort.clone());
    // 诊断残留清零：上一会话的死因注解不得泄入本会话
    reset_pipeline_diag();

    // 1. 加载 AAudio 库
    let lib = match AAudioLib::load() {
        Ok(l) => l,
        Err(e) => {
            let _ = init_tx.send(Err(CoreError::from(format!(
                "无法加载 libaaudio.so（需要 Android API 26+）: {e}"
            ))));
            return;
        }
    };

    // 1.5 DSD（dsf/dff）原生 DoP 直出：仅当打开「DSD 原生直通」且当前处于
    // Bit-perfect 直出状态才走 DoP 打包（绕过解码器与 DSP，逐帧打包 24-bit）。
    // 关闭直通时 DSD 容器降级为 PCM 解码，走常规 DSP 管线。
    // 共享模式不走 DoP（系统混音器无法透传 DSD）；流缓存直读（在线）同理。
    if request.dsd_native_passthrough
        && !request.shared_mode
        && request.stream_cache_url.is_none()
        && is_dsd_path(&request.path)
    {
        run_dsd_passthrough(
            request,
            lib,
            cmd_rx,
            init_tx,
            progress,
            bit_perfect,
            running,
            last_error,
            abort,
        );
        return;
    }

    // 1.6 预构建流缓存直读 Reader（在线歌曲对齐桌面端 StreamingTempFile 模型）：
    // 复用/启动 start_streaming_download 下载线程（与 Dart 侧预热按 URL 命中
    // 同一条目，维持单上游连接），等最小缓冲（256KB）就绪后交解码器探测。
    let mut cache_state: Option<crate::player::stream_cache::StreamingTempFileState> = None;
    let mut cache_diag: Option<CacheDiag> = None;
    // 流缓存路径记录缓存文件位置：解码探测失败时清除坏缓存（见 decoder open Err 分支）
    let mut poisoned_cache_path: Option<String> = None;
    let stream_reader: Option<Box<dyn crate::player::stream_cache::ReadSeek + Send + Sync>> =
        match request.stream_cache_url.as_deref() {
            None => None,
            Some(url) => {
                let state = match crate::player::stream_cache::start_streaming_download(
                    url,
                    request.stream_cache_headers.as_ref(),
                    None,
                    None,
                    None,
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = init_tx.send(Err(CoreError::from(format!("流缓存启动失败: {e}"))));
                        return;
                    }
                };
                // 下载态留档：Seek 诊断与死亡消息可引用，定位断流类死因。
                cache_diag = Some(CacheDiag {
                    downloaded_bytes: state.downloaded_bytes.clone(),
                    download_complete: state.download_complete.clone(),
                    download_failed: state.download_failed.clone(),
                    download_error: state.download_error.clone(),
                });
                cache_state = Some(state.clone());
                poisoned_cache_path = Some(state.path.clone());
                // 自适应等待最小缓冲：停滞/超时交上层回退 ExoPlayer（代理路径）。
                // 预热命中时这里近乎立即通过。
                if let Err(e) = crate::player::stream_cache::wait_buffer_ready(&state, &running) {
                    let _ = init_tx.send(Err(e));
                    return;
                }
                match state.new_reader_with_decryption() {
                    Ok(r) => Some(r),
                    Err(e) => {
                        let _ = init_tx.send(Err(CoreError::from(format!("流缓存读取失败: {e}"))));
                        return;
                    }
                }
            }
        };

    // 2. 打开 symphonia 解码器（流缓存 Reader / 代理 URL / 本地文件）
    let decoder = match SymphoniaDecoder::open(
        request.stream_cache_url.as_deref().unwrap_or(&request.path),
        stream_reader,
        cache_state,
    ) {
        Ok(d) => d,
        Err(e) => {
            // 流缓存内容解码必败（错误页/非音频负载）→ 清坏缓存防跨重启中毒，
            // 头部摘要随错误上报定位毒源
            let note = poisoned_cache_path
                .as_deref()
                .map(crate::player::stream_cache::invalidate_poisoned_cache)
                .map(|head| {
                    if head.is_empty() {
                        "（已清除坏缓存）".to_string()
                    } else {
                        format!("（已清除坏缓存，内容头: {head}）")
                    }
                })
                .unwrap_or_default();
            let _ = init_tx.send(Err(CoreError::from(format!("打开音频文件失败: {e}{note}"))));
            return;
        }
    };

    let source_sample_rate = decoder.sample_rate;
    let source_channels = decoder.channels;
    let total_duration = decoder.total_duration;

    // 声道策略：共享模式走系统混音器，>2 声道流（伪 6ch 全景声等）混音器
    // 不做声道映射会直接破音，样本层下混为立体声（ITU BS.775）；独占模式
    // 优先按源声道直出（USB DAC 多声道能力协商），开流失败回退立体声下混
    // （见下方流创建的重试分支）。
    let mut playback_channels: u16 = if request.shared_mode && source_channels > 2 {
        2
    } else {
        source_channels
    };
    let mut downmix_active = playback_channels != source_channels;

    // 3. 创建 AAudio 流（先于 DSP 链装配：声道协商结果决定链的声道数）。
    // 共享模式：SHARED 共享流走系统混音器（全效果链生效），输出到所选设备
    //（-1 = 系统默认设备，对齐桌面端共享模式可选输出设备）。
    // 独占 Bit-perfect 时优先按源位深协商整数格式（≤16bit→Int16，>16bit→Int24，
    // 深层浮点回退），实现「按源位深整数直出」；常规独占仍 Float32→Int16。
    let initial_bit_perfect = request.bit_perfect;
    let (stream, device_format, stream_sample_rate, stream_channels) = if request.shared_mode {
        match create_aaudio_stream(
            &lib,
            request.device_id,
            source_sample_rate,
            playback_channels,
            true,
        ) {
            Ok(result) => result,
            Err(e) => {
                let _ = init_tx.send(Err(e));
                return;
            }
        }
    } else if initial_bit_perfect {
        let depth = probe_source_bit_depth(&request.path);
        match create_aaudio_stream_bitperfect(
            &lib,
            request.device_id,
            source_sample_rate,
            source_channels,
            depth,
        ) {
            Ok(result) => result,
            // 设备/独占引擎不支持多声道直出：回退立体声下混重试，
            // 避免多声道源在非多声道 DAC 上整体失败坠落 ExoPlayer。
            Err(_) if source_channels > 2 => {
                playback_channels = 2;
                downmix_active = true;
                match create_aaudio_stream_bitperfect(
                    &lib,
                    request.device_id,
                    source_sample_rate,
                    2,
                    depth,
                ) {
                    Ok(result) => result,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                }
            }
            Err(e) => {
                let _ = init_tx.send(Err(e));
                return;
            }
        }
    } else {
        match create_aaudio_stream(
            &lib,
            request.device_id,
            source_sample_rate,
            source_channels,
            false,
        ) {
            Ok(result) => result,
            // 同上：多声道直出被 DAC 拒绝时下混立体声重试
            Err(_) if source_channels > 2 => {
                playback_channels = 2;
                downmix_active = true;
                match create_aaudio_stream(&lib, request.device_id, source_sample_rate, 2, false) {
                    Ok(result) => result,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                }
            }
            Err(e) => {
                let _ = init_tx.send(Err(e));
                return;
            }
        }
    };

    // 跳过静音：状态与进度共享同一个「已跳过样本数」计数器。
    let skip_state = Arc::new(crate::player::silence_skip::SkipSilenceState::new(
        request.skip_silence_enabled,
        request.skip_silence_threshold_db,
        request.skip_silence_keep_ms,
        progress.skipped_samples.clone(),
    ));

    // 4. 创建 BufferedSource（后台预读取）
    // 解码器外面套两层：
    //  - SilenceSkipProducer：静音段压到保留时长，位置按「已输出+已跳过」折算；
    //  - QueueProducer：当前曲 EOF 时把预排好的下一首直接接上（无缝拼接）。
    let skip_producer = crate::player::silence_skip::SilenceSkipProducer::new(
        decoder,
        source_channels,
        source_sample_rate,
        skip_state.clone(),
    );
    let next_slot = crate::player::queue_producer::new_next_slot();
    let transition = Arc::new(crate::player::queue_producer::TransitionState::new());
    let producer = crate::player::queue_producer::QueueProducer::new(
        Box::new(skip_producer),
        source_sample_rate,
        source_channels,
        total_duration,
        next_slot.clone(),
        transition.clone(),
    );
    // 交叉淡入淡出的共享句柄：时长由 Dart 经运行期命令下发（默认 0 = 只做无缝）
    let crossfade_ms = producer.crossfade_handle();
    let mut buffered = BufferedSource::new_tracked_with_abort(
        producer,
        source_sample_rate,
        source_channels,
        total_duration,
        None,
        abort.clone(),
    );

    // 5. 跳到起始位置
    if request.start_time_secs > 0.0 {
        if let Err(e) = buffered.try_seek(Duration::from_secs_f64(request.start_time_secs)) {
            let _ = init_tx.send(Err(CoreError::from(format!("跳转失败: {e}"))));
            return;
        }
    }

    // 6. 装配 DSP 链。
    // Bit-perfect 直出：绕过响度归一化/EQ/音效，音量恒为 1.0，仅保留安全限幅；
    // 仍构造链对象以便运行时关闭直出后无缝恢复。
    let (mut normalizer, normalizer_handle) = VolumeNormalizer::new(
        if initial_bit_perfect {
            1.0
        } else {
            request.volume_balance_gain
        },
        source_sample_rate,
        playback_channels,
        100,
    );

    let eq_settings: EqualizerSettings = if initial_bit_perfect {
        EqualizerSettings::default()
    } else if request.equalizer_settings_json.is_empty() {
        EqualizerSettings::default()
    } else {
        serde_json::from_str(&request.equalizer_settings_json).unwrap_or_default()
    };
    let eq_handle = Arc::new(EqualizerHandle::new(eq_settings));
    let mut equalizer = Equalizer::new(source_sample_rate, playback_channels, eq_handle.clone());

    let mut sound_effect = SoundEffectBlockProcessor::new(source_sample_rate, playback_channels);
    if !initial_bit_perfect && !request.sound_effect_settings_json.is_empty() {
        if let Ok(se_settings) =
            serde_json::from_str::<SoundEffectSettings>(&request.sound_effect_settings_json)
        {
            sound_effect.set_settings(se_settings);
        }
    }

    // 用户主音量（50ms 渐变消除 zipper noise）+ 最终安全限幅（对齐桌面端链路）。
    let mut user_volume_source = UserVolumeSource::new(request.volume, source_sample_rate);
    let mut clip_guard = ClipGuardSource::new();

    let user_volume = Arc::new(AtomicU32::new(request.volume.to_bits()));
    let is_paused = Arc::new(AtomicBool::new(!request.is_playing));

    // 7. 上报输出参数（流已在第 3 步创建）
    let effective_rate = sound_effect.effective_sample_rate();
    progress
        .sample_rate
        .store(effective_rate, Ordering::Relaxed);
    progress
        .channels
        .store(stream_channels as u32, Ordering::Relaxed);
    progress
        .source_channels
        .store(source_channels as u32, Ordering::Relaxed);
    progress.duration_ms.store(
        total_duration.map(|d| d.as_millis() as u64).unwrap_or(0),
        Ordering::Relaxed,
    );
    progress.samples_played.store(
        (request.start_time_secs * source_sample_rate as f64 * playback_channels as f64) as u64,
        Ordering::Relaxed,
    );

    let visualizer = global_visualizer();
    visualizer.reset();

    // 8. 启动流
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

    // 8. 通知初始化成功
    let device_name = if request.shared_mode {
        format!(
            "系统混音器 ({}Hz, {}ch shared){}",
            stream_sample_rate,
            stream_channels,
            if downmix_active {
                format!(" {}ch→2ch 下混", source_channels)
            } else {
                String::new()
            }
        )
    } else {
        format!(
            "USB DAC ({}Hz, {}ch, {}bit exclusive){}",
            stream_sample_rate,
            stream_channels,
            match device_format {
                DeviceFormat::Float32 => 32,
                DeviceFormat::Int16 => 16,
                DeviceFormat::I24Packed => 24,
            },
            if downmix_active {
                format!(" {}ch→2ch 下混", source_channels)
            } else {
                String::new()
            }
        )
    };
    if init_tx
        .send(Ok((device_name, stream_sample_rate, stream_channels)))
        .is_err()
    {
        // 调用方已放弃等待（初始化超时/被替换）：不再进入播放循环，直接收尾释放流
        running.store(false, Ordering::Relaxed);
        // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口。
        unsafe {
            (lib.stream_request_stop)(stream);
            (lib.stream_close)(stream);
        }
        return;
    }

    // 9. 轮询循环
    let timeout_ns: i64 = 20_000_000; // 20ms
    let bytes_per_sample = device_format.bytes_per_sample();
    // 无缝拼接次数（本地镜像），用于把「已切到下一首」通报给 Dart
    let mut last_transition: u64 = 0;
    // 预排代次：取消/新的 SetNext/会话结束都会递增，旧准备线程晚到不得覆盖槽位
    let next_gen = Arc::new(AtomicU64::new(0));

    'play_loop: loop {
        if abort.load(Ordering::SeqCst) {
            break;
        }
        // 批量非阻塞取命令：Stop 优先；多条 Seek 合并只保留最新（防连续拖进度饿死 Stop）
        match crate::player::control_util::drain_command_batch(
            &cmd_rx,
            64,
            |c| matches!(c, ExclusiveCommand::Stop),
            |c| matches!(c, ExclusiveCommand::Seek { .. }),
        ) {
            crate::player::control_util::CommandBatch::Stop => break,
            crate::player::control_util::CommandBatch::Commands(cmds) => {
                for cmd in cmds {
                    match cmd {
                        ExclusiveCommand::Stop => break 'play_loop,
                        ExclusiveCommand::Seek {
                            time_secs,
                            is_playing,
                        } => {
                            // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
                            let _ = unsafe { (lib.stream_request_pause)(stream) };
                            let seek_res = buffered.try_seek(Duration::from_secs_f64(time_secs));
                            match &seek_res {
                                Ok(()) => {
                                    record_pipeline_diag(&format!("seek t={time_secs:.3}s ok=true"))
                                }
                                Err(e) => {
                                    // 超时/失败也排空陈旧块：生产者（含重建路径）稍后补新
                                    // 位置的块，不排空会先回放 seek 前位置的样本。
                                    buffered.drain_stale();
                                    record_pipeline_diag(&format!(
                                        "seek t={time_secs:.3}s ok=false err={e}{}",
                                        cache_diag
                                            .as_ref()
                                            .map(|c| format!(" {}", c.snapshot()))
                                            .unwrap_or_default()
                                    ));
                                }
                            }
                            if seek_res.is_ok() {
                                normalizer.reset();
                                equalizer.reset();
                                sound_effect.reset();
                                progress.samples_played.store(
                                    (time_secs
                                        * source_sample_rate as f64
                                        * playback_channels as f64)
                                        as u64,
                                    Ordering::Relaxed,
                                );
                                // 位置已改写到新点，跳过的静音计数要一起清零，
                                // 否则位置会被上一段的跳过量抬高。
                                progress.skipped_samples.store(0, Ordering::Relaxed);
                                visualizer.reset();
                            }
                            is_paused.store(!is_playing, Ordering::Relaxed);
                            if is_playing {
                                // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
                                let _ = unsafe { (lib.stream_request_start)(stream) };
                            }
                        }
                        ExclusiveCommand::Pause => {
                            // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
                            let _ = unsafe { (lib.stream_request_pause)(stream) };
                            is_paused.store(true, Ordering::Relaxed);
                        }
                        ExclusiveCommand::Resume => {
                            is_paused.store(false, Ordering::Relaxed);
                            // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
                            let _ = unsafe { (lib.stream_request_start)(stream) };
                        }
                        ExclusiveCommand::SetVolume(vol) => {
                            // Bit-perfect 直出时音量被旁通，仅记录供关闭直出后恢复。
                            user_volume.store(vol.to_bits(), Ordering::Relaxed);
                        }
                        ExclusiveCommand::SetVolumeBalanceGain(gain) => {
                            // ReplayGain 目标增益：Normalizer 内部 100ms 渐变防爆音。
                            normalizer_handle.set_target_gain(gain);
                        }
                        ExclusiveCommand::SetEqualizer(settings) => {
                            eq_handle.set_settings(settings);
                        }
                        ExclusiveCommand::SetSoundEffect(settings) => {
                            sound_effect.set_settings(settings);
                        }
                        ExclusiveCommand::SetBitPerfect(enabled) => {
                            bit_perfect.store(enabled, Ordering::Relaxed);
                            if enabled {
                                // 进入直出：清空 DSP 内部状态，避免关闭直出时的历史中间值。
                                normalizer.reset();
                                equalizer.reset();
                                sound_effect.reset();
                            }
                            // 直通只改旁路状态：绝不触碰 is_paused / 启动输出（暂停中改开关不得自动出声）。
                        }
                        ExclusiveCommand::SetSkipSilence {
                            enabled,
                            threshold_db,
                            keep_ms,
                        } => {
                            skip_state.apply(enabled, threshold_db, keep_ms);
                            record_pipeline_diag(&format!(
                    "skip_silence enabled={enabled} thr={threshold_db:.1}dB keep={keep_ms}ms"
                ));
                        }
                        ExclusiveCommand::SetNext {
                            path,
                            stream_cache_url,
                            stream_cache_headers_json,
                        } => {
                            // 开解码器是 I/O（本地文件也要读头部），不能在音频线程做：
                            // 丢到后台线程准备，就绪后写进交接槽，预读线程到 EOF 时取用。
                            let slot = next_slot.clone();
                            let skip_state = skip_state.clone();
                            let expect_rate = source_sample_rate;
                            let expect_channels = source_channels;
                            let gen = next_gen.fetch_add(1, Ordering::SeqCst) + 1;
                            let gen_slot = next_gen.clone();
                            let abort_next = abort.clone();
                            std::thread::spawn(move || {
                                let headers: Option<std::collections::HashMap<String, String>> =
                                    stream_cache_headers_json
                                        .as_deref()
                                        .and_then(|s| serde_json::from_str(s).ok());
                                match prepare_next_source(
                                    &path,
                                    stream_cache_url.as_deref(),
                                    headers.as_ref(),
                                    &skip_state,
                                ) {
                                    Ok(prepared) => {
                                        if crate::player::queue_producer::can_splice(
                                            expect_rate,
                                            expect_channels,
                                            &prepared,
                                        ) {
                                            if gen_slot.load(Ordering::SeqCst) != gen
                                                || abort_next.load(Ordering::Relaxed)
                                            {
                                                record_pipeline_diag(&format!(
                                                    "next stale drop (superseded): {path}"
                                                ));
                                                return;
                                            }
                                            if let Ok(mut g) = slot.lock() {
                                                if gen_slot.load(Ordering::SeqCst) == gen
                                                    && !abort_next.load(Ordering::Relaxed)
                                                {
                                                    *g = Some(prepared);
                                                    record_pipeline_diag(&format!(
                                                        "next ready: {path}"
                                                    ));
                                                } else {
                                                    record_pipeline_diag(&format!(
                                                        "next stale drop (superseded): {path}"
                                                    ));
                                                }
                                            }
                                        } else {
                                            // 格式不一致只能普通切歌：不放槽，Dart 走曲终流程
                                            record_pipeline_diag(&format!(
                                    "next declined (format mismatch {}/{} vs {}/{}): {path}",
                                    prepared.sample_rate,
                                    prepared.channels,
                                    expect_rate,
                                    expect_channels
                                ));
                                        }
                                    }
                                    Err(e) => {
                                        record_pipeline_diag(&format!("next prepare failed: {e}"))
                                    }
                                }
                            });
                        }
                        ExclusiveCommand::CancelNext => {
                            next_gen.fetch_add(1, Ordering::SeqCst);
                            if let Ok(mut g) = next_slot.lock() {
                                *g = None;
                            }
                        }
                        ExclusiveCommand::SetCrossfade(ms) => {
                            crossfade_ms.store(ms as u64, Ordering::Relaxed);
                            record_pipeline_diag(&format!("crossfade {ms}ms"));
                        }
                    }
                }
            }
        }

        // 无缝拼接已发生：进度重定位到新曲起点，并把次数通报给 Dart
        let tseq = transition.seq.load(Ordering::Relaxed);
        if tseq != last_transition {
            last_transition = tseq;
            progress.samples_played.store(0, Ordering::Relaxed);
            progress.skipped_samples.store(0, Ordering::Relaxed);
            let d = transition.duration_ms.load(Ordering::Relaxed);
            if d > 0 {
                progress.duration_ms.store(d, Ordering::Relaxed);
            }
            progress.transition_seq.store(tseq, Ordering::Relaxed);
            record_pipeline_diag(&format!("gapless splice #{tseq}"));
        }

        if is_paused.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(10));
            continue;
        }

        // 检查可写空间
        // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
        let available = unsafe { lib.available_frames(stream) };
        if available <= 0 {
            thread::sleep(Duration::from_millis(5));
            continue;
        }

        // 读取一块样本；共享模式多声道先在样本层下混为立体声（对齐桌面端）
        let block = match buffered.next_block() {
            Some(block) => block,
            None => {
                // EOF：区分「播完自然结束」与「解码/拉流从未产出数据」
                let played = progress.samples_played.load(Ordering::Relaxed);
                let dec_err = take_decoder_error()
                    .map(|e| format!(" ← 解码线程死因: {e}"))
                    .unwrap_or_default();
                let diag = {
                    let d = take_pipeline_diag();
                    if d.is_empty() {
                        String::new()
                    } else {
                        format!(" ← 管线事件: {d}")
                    }
                };
                let panic_note = if crate::player::buffered_source::take_producer_panicked() {
                    " ← 生产者线程panic"
                } else {
                    ""
                };
                let cache_note = cache_diag
                    .as_ref()
                    .map(|c| format!(" ← {}", c.snapshot()))
                    .unwrap_or_default();
                set_exit_reason!(last_error, format!(
                    "解码缓冲EOF(已播{played}样本, rate={source_sample_rate}){dec_err}{diag}{panic_note}{cache_note}{}",
                    if played == 0 { " ← 从未产出数据，拉流/解码失败" } else { "" }
                ));
                break;
            }
        };
        let block = if downmix_active {
            crate::player::channel_downmix::downmix_block(&block, source_channels)
        } else {
            block
        };

        // DSP 链处理。Bit-perfect 直出：绕过响度/EQ/音效/主音量，仅保留安全限幅（对齐桌面端）。
        // 非 bit-perfect 但响度归一/EQ/音效全关时同样旁路 DSP 链（音量保留）：
        // 软解是固定开销，无效果时逐样本 DSP 是纯浪费。
        let bit_perfect = bit_perfect.load(Ordering::Relaxed);
        let dsp_idle = !bit_perfect
            && normalizer.is_idle()
            && equalizer.is_hard_bypassed()
            && sound_effect.is_hard_bypassed();
        let mut effected = if bit_perfect || dsp_idle {
            block
        } else {
            let normalized = normalizer.process_block(&block);
            let eq_applied = equalizer.process_block(&normalized);
            sound_effect.process_block(eq_applied)
        };

        // 用户音量渐变（直出时旁通，对齐桌面端 bit-perfect 分支）+ 最终安全限幅。
        if !bit_perfect {
            user_volume_source.process_block(&mut effected, playback_channels, &user_volume);
        }
        clip_guard.process_block(&mut effected);

        // 格式转换（音量/限幅已在缓冲级应用）
        let mut byte_buf: Vec<u8> = Vec::with_capacity(effected.len() * bytes_per_sample);

        let mut chan_sum = 0.0f32;
        let mut chan_count = 0u32;

        for &sample in &effected {
            push_sample_bytes(&mut byte_buf, sample, device_format);

            chan_sum += sample;
            chan_count += 1;
            if chan_count >= stream_channels as u32 {
                visualizer.push_sample(chan_sum / chan_count as f32);
                chan_sum = 0.0;
                chan_count = 0;
            }
        }

        // 循环写入 AAudio：部分写入不丢尾段；进度只按实际写出的帧数累计（写失败/超时不计）。
        let want_frames = effected.len() / stream_channels as usize;
        let mut written_frames: usize = 0;
        let mut write_failed = false;
        while written_frames < want_frames {
            if abort.load(Ordering::SeqCst) {
                break;
            }
            // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口；
            // 指针偏移不超过 byte_buf 长度，剩余帧数 <= want_frames。
            let n = unsafe {
                (lib.stream_write)(
                    stream,
                    byte_buf
                        .as_ptr()
                        .add(written_frames * stream_channels as usize * bytes_per_sample)
                        as *const std::os::raw::c_void,
                    (want_frames - written_frames) as i32,
                    timeout_ns,
                )
            };
            if n < 0 {
                set_exit_reason!(
                    last_error,
                    format!(
                        "stream_write错误({} 已播{}样本)",
                        // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口。
                        unsafe { lib.result_text(n as i32) },
                        progress.samples_played.load(Ordering::Relaxed)
                    )
                );
                write_failed = true;
                break;
            }
            if n == 0 {
                // AAudio 写超时（20ms），稍等后重试剩余帧；abort 已在循环头检查
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            written_frames += n as usize;
        }
        if written_frames > 0 {
            progress.samples_played.fetch_add(
                (written_frames * stream_channels as usize) as u64,
                Ordering::Relaxed,
            );
        }
        if write_failed {
            break;
        }
    }

    // 10. 清理。设置 running=false 供 Flutter 检测设备断开/自然结束，
    // 仅在工作线程真正退出时置位（Stop 命令 / USB DAC 拔出 / EOF）。
    next_gen.fetch_add(1, Ordering::SeqCst);
    running.store(false, Ordering::Relaxed);
    // SAFETY: lib 为 dlopen 校验过的 AAudio 函数表；stream 指针来自 AAudio 创建接口且生命周期由调用方管理。
    unsafe {
        (lib.stream_request_stop)(stream);
        (lib.stream_close)(stream);
    }
}

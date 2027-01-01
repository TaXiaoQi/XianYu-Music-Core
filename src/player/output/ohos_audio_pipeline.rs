use super::*;

/// 预排「下一首」采样来源（无缝拼接用），对齐 android 语义：仅本地文件与
/// 直链；在线源需 Dart 先预热流缓存，未预热时退回普通切歌。
pub(super) fn prepare_next_source(
    path: &str,
    stream_cache_url: Option<&str>,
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

/// 创建 OHAudio 渲染流（callback 模式）。F32 优先、S16 兜底，
/// 创建后按实际格式回读（系统可能改写请求格式）。
pub(super) fn create_renderer(
    shared: &Arc<PipeShared>,
    sample_rate: u32,
    channels: u16,
) -> Result<(*mut OH_AudioRenderer, OutFormat, u32, u16), CoreError> {
    // 裸指针随 builder 交给系统：renderer 存续期由管线线程与控制器的
    // Arc 克隆共同保证，Release 之后不再有回调。
    let user_data = Arc::as_ptr(shared) as *mut c_void;
    for &fmt in &[OutFormat::F32, OutFormat::S16] {
        // SAFETY: renderer/缓冲区句柄来自 OHAudio 创建接口且生命周期由本模块持有，调用遵循 OHAudio C API 约定。
        unsafe {
            let mut builder: *mut OH_AudioStreamBuilder = std::ptr::null_mut();
            if OH_AudioStreamBuilder_Create(&mut builder, AUDIOSTREAM_TYPE_RENDERER)
                != AUDIOSTREAM_SUCCESS
                || builder.is_null()
            {
                continue;
            }
            OH_AudioStreamBuilder_SetSamplingRate(builder, sample_rate as c_int);
            OH_AudioStreamBuilder_SetChannelCount(builder, channels as c_int);
            OH_AudioStreamBuilder_SetSampleFormat(builder, fmt.ohos_format());
            // 音乐场景：常规延迟档（省电、走系统混音器完整通路）。
            OH_AudioStreamBuilder_SetLatencyMode(builder, AUDIOSTREAM_LATENCY_MODE_NORMAL);
            OH_AudioStreamBuilder_SetRendererInfo(builder, AUDIOSTREAM_USAGE_MUSIC);
            OH_AudioStreamBuilder_SetRendererWriteDataCallback(
                builder,
                Some(on_write_data),
                user_data,
            );
            let mut renderer: *mut OH_AudioRenderer = std::ptr::null_mut();
            let ret = OH_AudioStreamBuilder_GenerateRenderer(builder, &mut renderer);
            OH_AudioStreamBuilder_Destroy(builder);
            if ret != AUDIOSTREAM_SUCCESS || renderer.is_null() {
                continue;
            }
            let mut actual_fmt: c_int = 0;
            if OH_AudioRenderer_GetSampleFormat(renderer, &mut actual_fmt) == AUDIOSTREAM_SUCCESS {
                match OutFormat::of_ohos(actual_fmt) {
                    Some(f) => {
                        return Ok((
                            renderer,
                            f,
                            read_back_rate(renderer, sample_rate),
                            read_back_channels(renderer, channels),
                        ))
                    }
                    None => {
                        // 未知格式（S24/S32 等暂不做字节转换）：释放后试下一档
                        OH_AudioRenderer_Release(renderer);
                        continue;
                    }
                }
            }
            return Ok((
                renderer,
                fmt,
                read_back_rate(renderer, sample_rate),
                read_back_channels(renderer, channels),
            ));
        }
    }
    Err(CoreError::from(
        "无法创建 OHAudio 渲染流（系统混音器拒绝 F32/S16 格式）".to_string(),
    ))
}

/// 读回渲染器实际采样率；`renderer` 必须是有效的 OH_AudioRenderer 指针。
// SAFETY: 调用方传入的 renderer 来自 OH_AudioRenderer_Create 且未释放，rate 为有效栈上指针。
unsafe fn read_back_rate(renderer: *mut OH_AudioRenderer, fallback: u32) -> u32 {
    let mut rate: c_int = 0;
    if OH_AudioRenderer_GetSamplingRate(renderer, &mut rate) == AUDIOSTREAM_SUCCESS && rate > 0 {
        rate as u32
    } else {
        fallback
    }
}

/// 读回渲染器实际声道数；`renderer` 必须是有效的 OH_AudioRenderer 指针。
// SAFETY: 调用方传入的 renderer 来自 OH_AudioRenderer_Create 且未释放，channels 为有效栈上指针。
unsafe fn read_back_channels(renderer: *mut OH_AudioRenderer, fallback: u16) -> u16 {
    let mut ch: c_int = 0;
    if OH_AudioRenderer_GetChannelCount(renderer, &mut ch) == AUDIOSTREAM_SUCCESS && ch > 0 {
        ch as u16
    } else {
        fallback
    }
}

/// OHAudio 写回调（系统音频线程）：从环形缓冲搬运到设备缓冲，
/// 不足部分补零（欠载表现为瞬时静音，不撕裂时间轴）。
// SAFETY: 回调由 OHAudio 在 renderer 生命周期内调用；user_data 是 Arc<PipeShared> 裸指针，
// renderer 释放前 Arc 保持存活；audio_data 由系统提供且长度由 audio_data_size 给出。
unsafe extern "C" fn on_write_data(
    _renderer: *mut OH_AudioRenderer,
    user_data: *mut c_void,
    audio_data: *mut c_void,
    audio_data_size: c_int,
) -> c_int {
    if user_data.is_null() || audio_data.is_null() || audio_data_size <= 0 {
        return AUDIO_DATA_CALLBACK_RESULT_VALID;
    }
    // SAFETY: user_data 为管线线程投递的 Arc<PipeShared> 裸指针，在 renderer 释放前
    // 保持有效；audio_data 由系统提供且长度 audio_data_size 已经 >0 校验。
    let shared = &*(user_data as *const PipeShared);
    // SAFETY: dst/dst.add(..) 均落在长度 audio_data_size 的音频缓冲内，复制量已按 want 截断。
    let dst = audio_data as *mut u8;
    let want = audio_data_size as usize;
    let mut copied = 0usize;
    // 实时音频回调里绝不阻塞等锁：拿不到锁当帧补零（欠载），避免优先级反转与爆音。
    if let Ok(mut ring) = shared.ring.try_lock() {
        let take = want.min(ring.buf.len());
        if take > 0 {
            let (a, b) = ring.buf.as_slices();
            let n_a = take.min(a.len());
            std::ptr::copy_nonoverlapping(a.as_ptr(), dst, n_a);
            let n_b = (take - n_a).min(b.len());
            if n_b > 0 {
                std::ptr::copy_nonoverlapping(b.as_ptr(), dst.add(n_a), n_b);
            }
            ring.buf.drain(..take);
        }
        copied = take;
    }
    if copied < want {
        std::ptr::write_bytes(dst.add(copied), 0, want - copied);
    }
    if copied > 0 {
        let bps = shared.bytes_per_sample.load(Ordering::Relaxed).max(1) as usize;
        shared
            .progress
            .samples_played
            .fetch_add((copied / bps) as u64, Ordering::Relaxed);
    }
    AUDIO_DATA_CALLBACK_RESULT_VALID
}

pub(super) fn run_ohos_playback(
    request: ExclusivePlayRequest,
    cmd_rx: Receiver<OhosCommand>,
    init_tx: SyncSender<Result<(String, u32, u16, Option<Arc<PipeShared>>), CoreError>>,
    progress: Arc<OhosProgress>,
    bit_perfect: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    abort: Arc<AtomicBool>,
) {
    crate::player::stream_cache::set_thread_reader_abort(abort.clone());
    // 诊断残留清零：上一会话的死因注解不得泄入本会话
    reset_pipeline_diag();

    // USB 拉取模式：不建渲染流，ring 由外部（ArkTS）消费。
    let usb_mode = !request.shared_mode;

    // 1. 预构建流缓存直读 Reader（在线歌曲，对齐 android 共享路径）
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
                cache_diag = Some(CacheDiag {
                    downloaded_bytes: state.downloaded_bytes.clone(),
                    download_complete: state.download_complete.clone(),
                    download_failed: state.download_failed.clone(),
                    download_error: state.download_error.clone(),
                });
                cache_state = Some(state.clone());
                poisoned_cache_path = Some(state.path.clone());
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

    // 2. 打开 symphonia 解码器
    let decoder = match SymphoniaDecoder::open(
        request.stream_cache_url.as_deref().unwrap_or(&request.path),
        stream_reader,
        cache_state,
    ) {
        Ok(d) => d,
        Err(e) => {
            // 流缓存内容解码必败（错误页/非音频负载）→ 清坏缓存防跨重启中毒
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

    // 共享混音器不做声道映射：>2 声道流样本层下混为立体声（ITU BS.775）
    let playback_channels: u16 = if source_channels > 2 {
        2
    } else {
        source_channels
    };
    let downmix_active = playback_channels != source_channels;

    // 跳过静音：状态与进度共享同一个「已跳过样本数」计数器。
    let skip_state = Arc::new(crate::player::silence_skip::SkipSilenceState::new(
        request.skip_silence_enabled,
        request.skip_silence_threshold_db,
        request.skip_silence_keep_ms,
        progress.skipped_samples.clone(),
    ));

    // 3. BufferedSource + 无缝拼接/交叉淡入淡出生产者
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
    let crossfade_ms = producer.crossfade_handle();
    let mut buffered = BufferedSource::new_tracked_with_abort(
        producer,
        source_sample_rate,
        source_channels,
        total_duration,
        None,
        abort.clone(),
    );

    // 4. 跳到起始位置
    if request.start_time_secs > 0.0 {
        if let Err(e) = buffered.try_seek(Duration::from_secs_f64(request.start_time_secs)) {
            let _ = init_tx.send(Err(CoreError::from(format!("跳转失败: {e}"))));
            return;
        }
    }

    // 5. DSP 链（共享模式恒不走 bit-perfect 直出）
    let (mut normalizer, normalizer_handle) = VolumeNormalizer::new(
        request.volume_balance_gain,
        source_sample_rate,
        playback_channels,
        100,
    );
    let eq_settings: EqualizerSettings = if request.equalizer_settings_json.is_empty() {
        EqualizerSettings::default()
    } else {
        serde_json::from_str(&request.equalizer_settings_json).unwrap_or_default()
    };
    let eq_handle = Arc::new(EqualizerHandle::new(eq_settings));
    let mut equalizer = Equalizer::new(source_sample_rate, playback_channels, eq_handle.clone());
    let mut sound_effect = SoundEffectBlockProcessor::new(source_sample_rate, playback_channels);
    if !request.sound_effect_settings_json.is_empty() {
        if let Ok(se_settings) =
            serde_json::from_str::<SoundEffectSettings>(&request.sound_effect_settings_json)
        {
            sound_effect.set_settings(se_settings);
        }
    }
    let mut user_volume_source = UserVolumeSource::new(request.volume, source_sample_rate);
    let mut clip_guard = ClipGuardSource::new();

    let user_volume = Arc::new(AtomicU32::new(request.volume.to_bits()));
    let is_paused = Arc::new(AtomicBool::new(!request.is_playing));

    // 6. 输出通道：共享模式创建 OHAudio 渲染流并启动；USB 拉取模式只备好
    //    环形缓冲（固定 S16LE 交错 PCM，ArkTS 侧按 DAC alt setting 拉取）。
    let shared = Arc::new(PipeShared {
        ring: Mutex::new(RingInner {
            buf: VecDeque::new(),
        }),
        progress: progress.clone(),
        bytes_per_sample: AtomicU32::new(4),
    });
    let (renderer, device_format, stream_sample_rate, stream_channels);
    let mut renderer_started = false;
    if usb_mode {
        renderer = std::ptr::null_mut();
        device_format = OutFormat::S16;
        stream_sample_rate = source_sample_rate;
        stream_channels = playback_channels;
        shared.bytes_per_sample.store(2, Ordering::Relaxed);
    } else {
        let (r, fmt, sr, ch) = match create_renderer(&shared, source_sample_rate, playback_channels)
        {
            Ok(r) => r,
            Err(e) => {
                let _ = init_tx.send(Err(e));
                return;
            }
        };
        renderer = r;
        device_format = fmt;
        stream_sample_rate = sr;
        stream_channels = ch;
        shared
            .bytes_per_sample
            .store(fmt.bytes_per_sample() as u32, Ordering::Relaxed);
        // 启动渲染流（回调开始取数）
        // SAFETY: renderer/缓冲区句柄来自 OHAudio 创建接口且生命周期由本模块持有，调用遵循 OHAudio C API 约定。
        let start_result = unsafe { OH_AudioRenderer_Start(renderer) };
        if start_result != AUDIOSTREAM_SUCCESS {
            let _ = init_tx.send(Err(CoreError::from(format!(
                "OHAudio 启动失败: code={start_result}"
            ))));
            // SAFETY: renderer/缓冲区句柄来自 OHAudio 创建接口且生命周期由本模块持有，调用遵循 OHAudio C API 约定。
            unsafe {
                OH_AudioRenderer_Release(renderer);
            }
            return;
        }
        renderer_started = true;
    }
    let bytes_per_sample = device_format.bytes_per_sample();

    let effective_rate = sound_effect.effective_sample_rate();
    progress
        .sample_rate
        .store(effective_rate, Ordering::Relaxed);
    progress
        .channels
        .store(stream_channels as u32, Ordering::Relaxed);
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

    let device_name = format!(
        "{} ({}Hz, {}ch){}",
        if usb_mode {
            "USB 独占"
        } else {
            "系统混音器 shared"
        },
        stream_sample_rate,
        stream_channels,
        if downmix_active {
            format!(" {}ch→2ch 下混", source_channels)
        } else {
            String::new()
        }
    );
    if init_tx
        .send(Ok((
            device_name,
            stream_sample_rate,
            stream_channels,
            if usb_mode { Some(shared.clone()) } else { None },
        )))
        .is_err()
    {
        // 调用方已放弃等待（初始化超时/被替换）：不进入播放循环，直接释放渲染流
        running.store(false, Ordering::Relaxed);
        if !usb_mode {
            // SAFETY: renderer 来自 OH_AudioStreamBuilder_GenerateRenderer 且尚未释放。
            unsafe {
                if renderer_started {
                    OH_AudioRenderer_Stop(renderer);
                }
                OH_AudioRenderer_Release(renderer);
            }
        }
        return;
    }

    // 8. 产出循环：解码 → DSP → 字节 → 环形缓冲（回调侧消费）。
    // 环形缓冲上限 ~300ms，防管线跑太远拉高内存与 seek 延迟。
    let cap_bytes =
        (stream_sample_rate as usize * stream_channels as usize * bytes_per_sample * 3 / 10).max(1);
    let mut last_transition: u64 = 0;

    let next_gen = Arc::new(AtomicU64::new(0));

    'play_loop: loop {
        if abort.load(Ordering::SeqCst) {
            break;
        }
        // 批量非阻塞取命令：Stop 优先；多条 Seek 合并只保留最新（防连续拖进度饿死 Stop）
        match crate::player::control_util::drain_command_batch(
            &cmd_rx,
            64,
            |c| matches!(c, OhosCommand::Stop),
            |c| matches!(c, OhosCommand::Seek { .. }),
        ) {
            crate::player::control_util::CommandBatch::Stop => break,
            crate::player::control_util::CommandBatch::Commands(cmds) => {
                for cmd in cmds {
                    match cmd {
                        OhosCommand::Stop => break 'play_loop,
                        OhosCommand::Seek {
                            time_secs,
                            is_playing,
                        } => {
                            let seek_res = buffered.try_seek(Duration::from_secs_f64(time_secs));
                            match &seek_res {
                                Ok(()) => {
                                    record_pipeline_diag(&format!(
                                        "seek t={time_secs:.3}s ok=true"
                                    ));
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
                                    progress.skipped_samples.store(0, Ordering::Relaxed);
                                    visualizer.reset();
                                }
                                Err(e) => {
                                    buffered.drain_stale();
                                    record_pipeline_diag(&format!(
                                        "seek t={time_secs:.3}s ok=false err={e}"
                                    ));
                                }
                            }
                            // 丢弃陈旧字节：不清会先回放 seek 前位置的样本
                            if let Ok(mut ring) = shared.ring.lock() {
                                ring.buf.clear();
                            }
                            is_paused.store(!is_playing, Ordering::Relaxed);
                            if !usb_mode && is_playing && !renderer_started {
                                // SAFETY: renderer/缓冲区句柄来自 OHAudio 创建接口且生命周期由本模块持有，调用遵循 OHAudio C API 约定。
                                let r = unsafe { OH_AudioRenderer_Start(renderer) };
                                renderer_started = r == AUDIOSTREAM_SUCCESS;
                            } else if !usb_mode && !is_playing && renderer_started {
                                // SAFETY: renderer/缓冲区句柄来自 OHAudio 创建接口且生命周期由本模块持有，调用遵循 OHAudio C API 约定。
                                unsafe {
                                    OH_AudioRenderer_Pause(renderer);
                                }
                                renderer_started = false;
                            }
                        }
                        OhosCommand::Pause => {
                            if !usb_mode && renderer_started {
                                // SAFETY: renderer/缓冲区句柄来自 OHAudio 创建接口且生命周期由本模块持有，调用遵循 OHAudio C API 约定。
                                unsafe {
                                    OH_AudioRenderer_Pause(renderer);
                                }
                                renderer_started = false;
                            }
                            is_paused.store(true, Ordering::Relaxed);
                        }
                        OhosCommand::Resume => {
                            is_paused.store(false, Ordering::Relaxed);
                            if !usb_mode && !renderer_started {
                                // SAFETY: renderer/缓冲区句柄来自 OHAudio 创建接口且生命周期由本模块持有，调用遵循 OHAudio C API 约定。
                                let r = unsafe { OH_AudioRenderer_Start(renderer) };
                                renderer_started = r == AUDIOSTREAM_SUCCESS;
                            }
                        }
                        OhosCommand::SetVolume(vol) => {
                            user_volume.store(vol.to_bits(), Ordering::Relaxed);
                        }
                        OhosCommand::SetVolumeBalanceGain(gain) => {
                            normalizer_handle.set_target_gain(gain);
                        }
                        OhosCommand::SetEqualizer(settings) => {
                            eq_handle.set_settings(settings);
                        }
                        OhosCommand::SetSoundEffect(settings) => {
                            sound_effect.set_settings(settings);
                        }
                        OhosCommand::SetBitPerfect(enabled) => {
                            bit_perfect.store(enabled, Ordering::Relaxed);
                            if enabled {
                                normalizer.reset();
                                equalizer.reset();
                                sound_effect.reset();
                            }
                            // 只改 DSP 旁路状态：绝不解除暂停或启动渲染流。
                        }
                        OhosCommand::SetSkipSilence {
                            enabled,
                            threshold_db,
                            keep_ms,
                        } => {
                            skip_state.apply(enabled, threshold_db, keep_ms);
                            record_pipeline_diag(&format!(
                    "skip_silence enabled={enabled} thr={threshold_db:.1}dB keep={keep_ms}ms"
                ));
                        }
                        OhosCommand::SetNext {
                            path,
                            stream_cache_url,
                            // 头部参数保留以对齐 android 管线签名；ohos 侧在线源不走无缝拼接
                            stream_cache_headers_json: _,
                        } => {
                            let slot = next_slot.clone();
                            let skip_state = skip_state.clone();
                            let expect_rate = source_sample_rate;
                            let expect_channels = source_channels;
                            let gen = next_gen.fetch_add(1, Ordering::SeqCst) + 1;
                            let gen_slot = next_gen.clone();
                            let abort_next = abort.clone();
                            std::thread::spawn(move || {
                                match prepare_next_source(
                                    &path,
                                    stream_cache_url.as_deref(),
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
                        OhosCommand::CancelNext => {
                            next_gen.fetch_add(1, Ordering::SeqCst);
                            if let Ok(mut g) = next_slot.lock() {
                                *g = None;
                            }
                        }
                        OhosCommand::SetCrossfade(ms) => {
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

        // 背压：环形缓冲满则等待回调消费
        let pending = shared.ring.lock().map(|r| r.buf.len()).unwrap_or(0);
        if pending >= cap_bytes {
            thread::sleep(Duration::from_millis(5));
            continue;
        }

        // 读取一块样本；>2 声道先样本层下混为立体声（对齐桌面端共享模式）
        let block = match buffered.next_block() {
            Some(block) => block,
            None => {
                let played = progress.samples_played.load(Ordering::Relaxed);
                let dec_err = take_decoder_error()
                    .map(|e| format!(" ← 解码线程死因: {e}"))
                    .unwrap_or_default();
                let diag = {
                    let d = crate::player::output::android_aaudio::take_pipeline_diag();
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
                set_exit_reason(
                    &last_error,
                    format!(
                        "解码缓冲EOF(已播{played}样本, rate={source_sample_rate}){dec_err}{diag}{panic_note}{cache_note}{}",
                        if played == 0 {
                            " ← 从未产出数据，拉流/解码失败"
                        } else {
                            ""
                        }
                    ),
                );
                break;
            }
        };
        let block = if downmix_active {
            crate::player::channel_downmix::downmix_block(&block, source_channels)
        } else {
            block
        };

        // DSP 链处理：bit-perfect 直出全旁路仅保留限幅；EQ/音效/响度归一
        // 全关时同样旁路（软解是固定开销，无效果时逐样本 DSP 是纯浪费，
        // 低端机开无损可感知）。音量与限幅始终保留，对齐 android 共享路径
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
        if !bit_perfect {
            user_volume_source.process_block(&mut effected, playback_channels, &user_volume);
        }
        clip_guard.process_block(&mut effected);

        // 格式转换（进度计数在回调侧按消费量累加）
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

        if let Ok(mut ring) = shared.ring.lock() {
            ring.buf.extend(byte_buf);
        }
    }

    // 9. 清理。running=false 供 Flutter 检测自然结束/异常退出。
    // USB 拉取模式无渲染流：ring 停止产出后外部拉取自然归零。
    next_gen.fetch_add(1, Ordering::SeqCst);
    running.store(false, Ordering::Relaxed);
    if !usb_mode {
        // SAFETY: renderer/缓冲区句柄来自 OHAudio 创建接口且生命周期由本模块持有，调用遵循 OHAudio C API 约定。
        unsafe {
            if renderer_started {
                OH_AudioRenderer_Stop(renderer);
            }
            OH_AudioRenderer_Release(renderer);
        }
    }
}

// =========================================================================
// USB 拉取模式 FFI（仅 ohos；Dart 侧经 DynamicLibrary 直查符号调用，
// 不走 frb codegen——见 lib/src/player/usb_exclusive_service.dart）
// =========================================================================

#[path = "ohos_audio_pipeline_usb.rs"]
mod usb;
use usb::*;
pub use usb::*;

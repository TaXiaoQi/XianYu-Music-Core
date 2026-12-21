use super::*;

/// 当前 USB 拉取会话的环形缓冲句柄（None = 无会话或 OHAudio 共享模式）。
pub(super) fn usb_shared() -> Option<Arc<PipeShared>> {
    let guard = instance().lock().ok()?;
    guard.as_ref()?.usb_ring.clone()
}

/// 拉取环形缓冲中最多 `cap` 字节（不足不补零），返回实际读取字节数。
/// 读取量即视为已播放量（消费点计数，对齐 OHAudio 写回调语义）；
/// 欠载由调用方补零发送，位置不会虚走。
///
/// # Safety
/// `dst` 须指向调用方分配的 ≥`cap` 字节可写内存；仅在 USB 拉取会话
/// 存续期（startUsbExclusivePlayback 成功后、stop 前）调用。
// SAFETY: 调用方（ArkTS 侧）保证 dst 指向至少 cap 字节的可写缓冲；函数只在该会话存续期调用。
#[cfg(target_env = "ohos")]
#[no_mangle]
pub unsafe extern "C" fn xianyu_ohos_usb_ring_read(dst: *mut u8, cap: usize) -> usize {
    if dst.is_null() || cap == 0 {
        return 0;
    }
    let Some(shared) = usb_shared() else {
        return 0;
    };
    let mut copied = 0usize;
    if let Ok(mut ring) = shared.ring.lock() {
        let take = cap.min(ring.buf.len());
        if take > 0 {
            let (a, b) = ring.buf.as_slices();
            let n_a = take.min(a.len());
            // SAFETY: 调用方保证 dst 至少有 cap 字节可写；take <= cap 且
            // n_a/n_b 均不超过对应切片长度，因此复制不越界。
            unsafe {
                std::ptr::copy_nonoverlapping(a.as_ptr(), dst, n_a);
                let n_b = (take - n_a).min(b.len());
                if n_b > 0 {
                    std::ptr::copy_nonoverlapping(b.as_ptr(), dst.add(n_a), n_b);
                }
            }
            ring.buf.drain(..take);
        }
        copied = take;
    }
    if copied > 0 {
        let bps = shared.bytes_per_sample.load(Ordering::Relaxed).max(1) as usize;
        shared
            .progress
            .samples_played
            .fetch_add((copied / bps) as u64, Ordering::Relaxed);
    }
    copied
}

/// 环形缓冲当前字节数（0 = 无会话或已耗尽，调用方补零维持时间轴）。
#[cfg(target_env = "ohos")]
#[no_mangle]
pub extern "C" fn xianyu_ohos_usb_ring_level() -> usize {
    usb_shared()
        .and_then(|s| s.ring.lock().ok().map(|r| r.buf.len()))
        .unwrap_or(0)
}

/// 输出格式 JSON（`{"sampleRate":..,"channels":..,"bytesPerSample":..}`），
/// 管线起播后可用。写入调用方缓冲并追加 '\0'，返回写入长度（0 = 未就绪）。
///
/// # Safety
/// `buf` 须指向调用方分配的 ≥`cap` 字节可写内存。
// SAFETY: 调用方保证 buf 指向至少 cap 字节可写缓冲；函数写入 n <= cap-1 字节及结尾 NUL。
#[cfg(target_env = "ohos")]
#[no_mangle]
pub unsafe extern "C" fn xianyu_ohos_usb_format_json(buf: *mut u8, cap: usize) -> usize {
    if buf.is_null() || cap == 0 {
        return 0;
    }
    let Some(shared) = usb_shared() else {
        return 0;
    };
    let rate = shared.progress.sample_rate.load(Ordering::Relaxed);
    let ch = shared.progress.channels.load(Ordering::Relaxed);
    if rate == 0 || ch == 0 {
        return 0;
    }
    let json = serde_json::json!({
        "sampleRate": rate,
        "channels": ch,
        "bytesPerSample": shared.bytes_per_sample.load(Ordering::Relaxed),
    })
    .to_string();
    let bytes = json.as_bytes();
    let n = bytes.len().min(cap - 1);
    // SAFETY: 调用方保证 buf 至少有 cap 字节可写；cap > 0 已校验，
    // n <= cap - 1，复制 JSON 后写入的 NUL 位于缓冲区内。
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, n);
        *buf.add(n) = 0;
    }
    n
}

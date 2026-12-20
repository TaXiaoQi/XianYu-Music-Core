use super::*;

#[test]
fn clip_guard_limits_out_of_range_samples() {
    let mut samples = vec![2.5, -3.0, 1.2, -0.99, 0.98, 0.0, 0.5, 1.0, -1.0];
    let mut clip_guard = ClipGuardSource::new();
    clip_guard.process_block(&mut samples);

    // ±1.0 以内完全透传，超出时 clamp 到 ±1.0（对齐桌面端 test_clip_guard_limit）
    assert_eq!(samples[0], 1.0); // 2.5 → clamp 到 1.0
    assert_eq!(samples[1], -1.0); // -3.0 → clamp 到 -1.0
    assert_eq!(samples[2], 1.0); // 1.2 → clamp 到 1.0
    assert_eq!(samples[3], -0.99); // -0.99 透传
    assert_eq!(samples[4], 0.98); // 0.98 透传
    assert_eq!(samples[5], 0.0); // 0.0 透传
    assert_eq!(samples[6], 0.5); // 0.5 透传
    assert_eq!(samples[7], 1.0); // 1.0 透传（边界值）
    assert_eq!(samples[8], -1.0); // -1.0 透传（边界值）
    assert_eq!(clip_guard.clip_count(), 3);
    assert_eq!(clip_guard.total_count(), 9);
}

#[test]
fn user_volume_ramps_to_target_without_jump() {
    let volume = Arc::new(AtomicU32::new(1.0f32.to_bits()));
    let mut src = UserVolumeSource::new(1.0, 44100);
    let mut samples = vec![1.0; 4410]; // 100ms @ 44.1kHz，单声道
    src.process_block(&mut samples, 1, &volume);

    // 音量未变化 → 全程原样透传
    assert!(samples.iter().all(|&s| (s - 1.0).abs() < 1e-6));

    // 目标音量降到 0.5 → 50ms 内渐变收敛，无瞬时跳变
    volume.store(0.5f32.to_bits(), Ordering::Relaxed);
    let mut first = f32::MAX;
    let mut converged = 0usize;
    for chunk in samples.chunks_mut(441) {
        src.process_block(chunk, 1, &volume);
        let last = *chunk.last().unwrap();
        if first == f32::MAX {
            // 渐变的第一帧不应直接跳到目标值（对齐桌面端无 zipper noise 语义）
            assert!(last > 0.5 + 0.01, "首帧即跳变到目标音量: {last}");
            first = last;
        }
        if (last - 0.5).abs() < 0.001 {
            converged += 1;
        }
    }
    assert!(converged >= 1, "音量渐变未收敛到目标值");
    // 收敛后所有样本应精确等于目标音量
    assert!((samples[samples.len() - 1] - 0.5).abs() < 0.001);
}

#[test]
fn user_volume_change_does_not_distort_first_frame_audibly() {
    // 音量从 1.0 → 0.0 的静音渐变应平滑（逐帧递减，不突变）
    let volume = Arc::new(AtomicU32::new(1.0f32.to_bits()));
    let mut src = UserVolumeSource::new(1.0, 44100);
    let mut samples = vec![1.0; 4410];
    volume.store(0.0f32.to_bits(), Ordering::Relaxed);
    src.process_block(&mut samples, 1, &volume);
    // 单调不增（渐变下行），且最终收敛到 0
    for w in samples.windows(2) {
        assert!(w[1] <= w[0] + 1e-6, "音量渐变出现上行跳变");
    }
    assert_eq!(*samples.last().unwrap(), 0.0);
}

use super::*;

#[test]
fn trust_boundary() {
    assert!(is_trustworthy(3.2, 0.5));
    assert!(!is_trustworthy(3.2, 0.1));
    assert!(!is_trustworthy(14.9, 0.5));
    assert!(!is_trustworthy(f64::NAN, 0.5));
}

#[test]
fn envelope_length() {
    let samples = vec![0.5_f32; 8000 * 5];
    let env = compute_envelope(&samples);
    // (40000 - 1024) / 512 + 1
    assert_eq!(env.len(), 77);
    assert!((env[0] - 0.5).abs() < 1e-6);
}

#[test]
fn lag_recovers_shift() {
    // 构造 song 包络，mv 包络是 song 右移 20 帧（mv[t+20] = song[t]）。
    let song: Vec<f32> = (0..800)
        .map(|i| ((i as f32) * 0.1).sin().abs() + 0.1)
        .collect();
    let lag_frames = 20_usize;
    let mut mv = vec![0.05_f32; 800 + lag_frames];
    for i in 0..song.len() {
        mv[i + lag_frames] = song[i];
    }
    let (offset, conf) = estimate_envelope_lag(&mv, &song).unwrap();
    let hop_sec = ENVELOPE_HOP as f64 / ANALYSIS_SAMPLE_RATE as f64;
    assert!(
        (offset - lag_frames as f64 * hop_sec).abs() < hop_sec,
        "offset={offset}"
    );
    assert!(conf > 0.9, "conf={conf}");
}

#[test]
fn local_align_recovers_shift_with_pad() {
    // 模拟「MV 加了片头」：mv 包络前面垫一大段不相关内容，再出现整段歌。
    // 歌曲窗取自歌中间；滑窗匹配应把窗对准到 mv 里歌的对应位置。
    let w = 140_usize; // 歌曲窗长度（帧）
    let song_base: Vec<f32> = (0..400)
        .map(|i| ((i as f32) * 0.17).sin().abs() + 0.08)
        .collect();
    let pad = 60_usize; // 片头帧数
    let head_offset = 25_usize; // 歌窗原点到歌曲起点的帧偏移（模拟不在 0 秒开播）
    let song_win: Vec<f32> = song_base[head_offset..head_offset + w].to_vec();
    let mut mv: Vec<f32> = vec![0.03_f32; pad];
    mv.extend_from_slice(&song_base[..song_base.len()]);
    mv.extend_from_slice(&vec![0.04_f32; 60]);

    let mv_start = sliding_window_align(&mv, &song_win, 0, mv.len() - song_win.len()).unwrap();
    let conf = mv_start_confidence(&mv, &song_win, mv_start);
    // 理想位置：mv = pad + song_base，窗在 song_base 内头位移 head_offset
    let expect = pad + head_offset;
    assert_eq!(mv_start, expect, "mv_start={mv_start} expect={expect}");
    assert!(conf > 0.99, "conf={conf}");
    assert!(is_local_trustworthy(3.0, conf));
}

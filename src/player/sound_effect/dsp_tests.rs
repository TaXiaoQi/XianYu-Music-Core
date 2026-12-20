use super::*;

#[test]
fn test_biquad_passthrough() {
    let mut bq = Biquad::new(1);
    bq.set_peaking(1000.0, 44100.0, 0.0, 1.0);
    assert!(bq.passthrough);
    assert_eq!(bq.process(0.5, 0), 0.5);
}

#[test]
fn test_biquad_lowpass_finite() {
    let mut bq = Biquad::new(1);
    bq.set_lowpass(1000.0, 44100.0, 0.707);
    let mut out = 0.0;
    for _ in 0..1000 {
        out = bq.process(0.5, 0);
    }
    assert!(out.is_finite());
}

#[test]
fn test_delay_line_interp() {
    let mut dl = DelayLine::new(16);
    dl.write(1.0);
    assert!((dl.read(0.0) - 1.0).abs() < 1e-5);
}

#[test]
fn test_dc_blocker() {
    let mut dc = DcBlocker::new(44100.0);
    // 恒定直流应被滤除
    let mut last = 1.0;
    for _ in 0..5000 {
        last = dc.process(0.8);
    }
    assert!(last.abs() < 0.05, "dc not blocked: {last}");
}

#[test]
fn test_soft_clip_transparent_below_threshold() {
    // |x| < 0.95 应透传（无失真）
    for x in [0.0f32, 0.1, 0.3, 0.5, 0.7, 0.8, 0.9, 0.94, -0.5, -0.9] {
        let out = soft_clip(x);
        assert!(
            (out - x).abs() < 1e-6,
            "soft_clip should be transparent for |x| < 0.95, got soft_clip({}) = {}",
            x,
            out
        );
    }
}

#[test]
fn test_soft_clip_limits_above_threshold() {
    // |x| > 0.95 应限制到 ≤ 1.0
    for x in [0.96f32, 1.0, 1.5, 2.0, 5.0, -1.0, -2.0] {
        let out = soft_clip(x);
        assert!(
            out.abs() <= 1.0,
            "soft_clip should limit to [-1, 1], got soft_clip({}) = {}",
            x,
            out
        );
    }
}

#[test]
fn test_soft_clip_continuous_at_threshold() {
    // 在阈值 0.95 处应连续（无 click）
    let below = soft_clip(0.949);
    let at = soft_clip(0.95);
    let above = soft_clip(0.951);
    assert!(
        (below - at).abs() < 0.01,
        "soft_clip should be continuous at threshold: {} vs {}",
        below,
        at
    );
    assert!(
        (at - above).abs() < 0.01,
        "soft_clip should be continuous at threshold: {} vs {}",
        at,
        above
    );
}

use super::*;

fn settings_for(mode: SpatialMode) -> SoundEffectSettings {
    let mut s = SoundEffectSettings::default();
    s.spatial_mode = mode;
    s.spatial_speed = 10.0; // 10 秒/圈（8D/36D）或倍率（3D）
    s.spatial_radius = 1.0; // refDistance=1，无距离衰减
    s.spatial_intensity = 10.0;
    s
}

#[test]
fn test_no_nan_8d() {
    let mut rack = SpatialRack::new();
    rack.prepare(44100.0, 2);
    let s = settings_for(SpatialMode::D8);
    rack.update_params(&s);
    for _ in 0..44100 {
        let mut frame = [0.5_f32, 0.4];
        rack.process(&mut frame, 2, &s);
        assert!(frame[0].is_finite(), "L NaN/Inf");
        assert!(frame[1].is_finite(), "R NaN/Inf");
    }
}

#[test]
fn test_no_nan_36d() {
    let mut rack = SpatialRack::new();
    rack.prepare(44100.0, 2);
    let s = settings_for(SpatialMode::D36);
    rack.update_params(&s);
    for _ in 0..44100 {
        let mut frame = [0.5_f32, 0.4];
        rack.process(&mut frame, 2, &s);
        assert!(frame[0].is_finite(), "L NaN/Inf");
        assert!(frame[1].is_finite(), "R NaN/Inf");
    }
}

#[test]
fn test_no_nan_3d() {
    let mut rack = SpatialRack::new();
    rack.prepare(44100.0, 2);
    let s = settings_for(SpatialMode::Surround3d);
    rack.update_params(&s);
    for _ in 0..44100 {
        let mut frame = [0.5_f32, 0.4];
        rack.process(&mut frame, 2, &s);
        assert!(frame[0].is_finite(), "L NaN/Inf");
        assert!(frame[1].is_finite(), "R NaN/Inf");
    }
}

#[test]
fn test_volume_preserved_8d() {
    // 8D 开启后，1 秒内 RMS 不应显著低于输入 RMS（旧版会降到 ~40%）
    let mut rack = SpatialRack::new();
    rack.prepare(44100.0, 2);
    let s = settings_for(SpatialMode::D8);
    rack.update_params(&s);

    let mut sum_sq = 0.0_f32;
    let n = 44100_usize;
    for _ in 0..n {
        let mut frame = [0.5_f32, 0.5]; // 立体声输入
        rack.process(&mut frame, 2, &s);
        sum_sq += frame[0] * frame[0] + frame[1] * frame[1];
    }
    let rms = (sum_sq / (2.0 * n as f32)).sqrt();
    // 输入 RMS = 0.5。8D 双耳合成在中心方位时输出 ≈ 输入，
    // 旋转过程中近耳保持全量，远耳衰减有限。RMS 应 > 0.35（旧版 < 0.2）
    assert!(rms > 0.35, "8D RMS={} 过低（音量损失过大）", rms);
}

#[test]
fn test_volume_preserved_36d() {
    let mut rack = SpatialRack::new();
    rack.prepare(44100.0, 2);
    let s = settings_for(SpatialMode::D36);
    rack.update_params(&s);

    let mut sum_sq = 0.0_f32;
    let n = 44100_usize;
    for _ in 0..n {
        let mut frame = [0.5_f32, 0.5];
        rack.process(&mut frame, 2, &s);
        sum_sq += frame[0] * frame[0] + frame[1] * frame[1];
    }
    let rms = (sum_sq / (2.0 * n as f32)).sqrt();
    // 36D 有距离波动（±60%）+ 空气低通，RMS 略低于 8D 但应 > 0.3
    assert!(rms > 0.3, "36D RMS={} 过低（音量损失过大）", rms);
}

#[test]
fn test_volume_preserved_3d() {
    let mut rack = SpatialRack::new();
    rack.prepare(44100.0, 2);
    let s = settings_for(SpatialMode::Surround3d);
    rack.update_params(&s);

    let mut sum_sq = 0.0_f32;
    let n = 44100_usize;
    for _ in 0..n {
        let mut frame = [0.5_f32, 0.5];
        rack.process(&mut frame, 2, &s);
        sum_sq += frame[0] * frame[0] + frame[1] * frame[1];
    }
    let rms = (sum_sq / (2.0 * n as f32)).sqrt();
    // 3D 归一化等功率 pan（中心 = 1.0），RMS 应接近输入 0.5
    assert!(rms > 0.35, "3D RMS={} 过低（音量损失过大）", rms);
}

#[test]
fn test_bypass_passthrough() {
    let mut rack = SpatialRack::new();
    rack.prepare(44100.0, 2);
    let mut s = SoundEffectSettings::default();
    s.spatial_mode = SpatialMode::None;
    rack.update_params(&s);
    // enabled.target=0，灌足够样本让 enabled 平滑到 ~0
    for _ in 0..20000 {
        let mut frame = [0.5_f32, 0.5];
        rack.process(&mut frame, 2, &s);
    }
    let mut frame = [0.42_f32, -0.17];
    rack.process(&mut frame, 2, &s);
    assert!(
        (frame[0] - 0.42).abs() < 1e-6,
        "bypass 后 L 不等于输入: {}",
        frame[0]
    );
    assert!(
        (frame[1] + 0.17).abs() < 1e-6,
        "bypass 后 R 不等于输入: {}",
        frame[1]
    );
}

#[test]
fn test_rotation_produces_stereo_variation() {
    // 8D 旋转应产生 L/R 通道差异（声源绕头旋转，不可能始终 L=R）
    let mut rack = SpatialRack::new();
    rack.prepare(44100.0, 2);
    let mut s = settings_for(SpatialMode::D8);
    s.spatial_speed = 2.0; // 2 秒/圈（快速旋转，1 秒覆盖半圈）
    rack.update_params(&s);

    let mut max_diff = 0.0_f32;
    for _ in 0..44100 {
        let mut frame = [0.5_f32, 0.5]; // 立体声输入（L=R）
        rack.process(&mut frame, 2, &s);
        max_diff = max_diff.max((frame[0] - frame[1]).abs());
    }
    // 旋转半圈应经过 90° 方位（L≠R 最大差异），max_diff 应 > 0.05
    assert!(
        max_diff > 0.05,
        "8D 旋转未产生 L/R 差异（max_diff={}）",
        max_diff
    );
}

#[test]
fn test_3d_speed_conversion() {
    // 3D 速度参数是倍率，应转换为秒/圈 = 3.6 * speed
    // speed=1.0 → 3.6 秒/圈 → 1 秒后角度 ≈ 2π/3.6 ≈ 1.745 rad
    let mut rack = SpatialRack::new();
    rack.prepare(44100.0, 2);
    let mut s = settings_for(SpatialMode::Surround3d);
    s.spatial_speed = 1.0; // 倍率 1.0 → 3.6 秒/圈
    rack.update_params(&s);
    // 灌 1 秒样本
    for _ in 0..44100 {
        let mut frame = [0.5_f32, 0.5];
        rack.process(&mut frame, 2, &s);
    }
    // 角度应 ≈ 2π/3.6 ≈ 1.745 rad（允许 ±0.1 容差）
    let expected = 2.0 * PI / 3.6;
    assert!(
        (rack.angle - expected).abs() < 0.15,
        "3D 速度转换错误: angle={} expected≈{}",
        rack.angle,
        expected
    );
}

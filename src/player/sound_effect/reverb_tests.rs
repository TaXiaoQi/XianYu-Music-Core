use super::*;

fn settings_for(preset: &str) -> SoundEffectSettings {
    let mut s = SoundEffectSettings::default();
    s.reverb_kind = if preset.starts_with("algo") {
        ReverbKind::Algorithmic
    } else {
        // 反之
        ReverbKind::Convolution
    };
    s.reverb_preset = preset.to_string();
    s.reverb_dry = 0.8;
    s.reverb_wet = 0.5;
    s
}

#[test]
fn test_freeverb_process_no_nan() {
    let mut rack = ReverbRack::new();
    rack.prepare(44100.0, 2);
    let st = settings_for("church");
    rack.update_params(&st);
    let mut nonzero = false;
    for _ in 0..44100 {
        let mut frame = [0.5_f32, 0.5];
        rack.process(&mut frame, 2, &st);
        assert!(frame[0].is_finite(), "L NaN/Inf");
        assert!(frame[1].is_finite(), "R NaN/Inf");
        if frame[0].abs() > 1e-6 || frame[1].abs() > 1e-6 {
            nonzero = true;
        }
    }
    assert!(nonzero, "输出全零，混响未生效");
}

#[test]
fn test_preset_mapping_all_22() {
    let presets = [
        "phone",
        "church",
        "hall",
        "cinema",
        "restaurant",
        "bathroom",
        "room",
        "stereo",
        "matrixReverb1",
        "matrixReverb2",
        "cardioidSpread",
        "magneticStereo",
        "feedbackSuppressor",
        "algoRoom",
        "algoHall",
        "algoChamber",
        "algoTunnel",
        "algoValley",
    ];
    for p in &presets {
        let (room, damp, width, gain, scale) = preset_params(p);
        assert!(room >= 0.0, "preset {} room {} 为负", p, room);
        assert!(
            damp >= 0.0 && damp <= 1.0,
            "preset {} damp {} 越界",
            p,
            damp
        );
        assert!(
            width >= 0.0 && width <= 1.0,
            "preset {} width {} 越界",
            p,
            width
        );
        assert!(gain > 0.0, "preset {} gain {} 非正", p, gain);
        assert!(
            scale > 0.0 && scale <= MAX_ROOM_SCALE,
            "preset {} room_scale {} 越界",
            p,
            scale
        );
    }
}

#[test]
fn test_preset_switch_no_rebuild() {
    let mut rack = ReverbRack::new();
    rack.prepare(44100.0, 2);
    let len_after_prepare = rack.combs_l[0].buffer.len();
    for p in ["church", "phone", "hall", "algoTunnel", "room"] {
        let st = settings_for(p);
        rack.update_params(&st);
        assert_eq!(
            rack.combs_l[0].buffer.len(),
            len_after_prepare,
            "切换到 {} 后 Freeverb 缓冲被重建",
            p
        );
    }
    let s_church = settings_for("church");
    rack.update_params(&s_church);
    let fb_church = rack.combs_l[0].feedback;
    let s_phone = settings_for("phone");
    rack.update_params(&s_phone);
    let fb_phone = rack.combs_l[0].feedback;
    assert_ne!(fb_church, fb_phone, "切换预设后 feedback 未变");
}

#[test]
fn test_sample_rate_scaling() {
    let mut rack44 = ReverbRack::new();
    rack44.prepare(44100.0, 2);
    let cap44 = rack44.combs_l[0].buffer.len();
    let len44 = rack44.combs_l[0].len;

    let mut rack48 = ReverbRack::new();
    rack48.prepare(48000.0, 2);
    let len48 = rack48.combs_l[0].len;

    assert!(
        len48 > len44,
        "48000Hz 梳状有效长度({})应 > 44100Hz({})",
        len48,
        len44
    );
    assert_eq!(len44, 1116);
    assert_eq!(len48, 1215);
    assert!(
        cap44 >= (1116.0_f32 * MAX_ROOM_SCALE) as usize,
        "容量应预留到最大房间尺度，实际 {}",
        cap44
    );
}

#[test]
fn test_bypass_passthrough() {
    let mut rack = ReverbRack::new();
    rack.prepare(44100.0, 2);
    let mut s = SoundEffectSettings::default();
    s.reverb_kind = ReverbKind::None;
    s.reverb_preset = String::new();
    s.reverb_dry = 0.8;
    s.reverb_wet = 0.5;
    rack.update_params(&s);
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
fn test_feedback_extension_long_tail() {
    let fb_small = feedback_from_room(0.2);
    let fb_mid = feedback_from_room(0.5);
    let fb_large = feedback_from_room(0.8);
    assert!(
        fb_mid > fb_small,
        "room=0.5 feedback({})应 > room=0.2({})",
        fb_mid,
        fb_small
    );
    assert!(
        fb_large > fb_mid,
        "room=0.8 feedback({})应 > room=0.5({})",
        fb_large,
        fb_mid
    );
    let fb_clamped = feedback_from_room(2.0);
    assert!(
        fb_clamped <= FEEDBACK_MAX,
        "feedback 超过上限 {}",
        fb_clamped
    );
}

#[test]
fn test_early_reflections_nonzero() {
    let mut er = EarlyReflections::new(44100.0);
    for _ in 0..5000 {
        er.process(0.5);
    }
    let out = er.process(0.0);
    assert!(out.abs() > 1e-6, "早期反射输出为零，未生效");
}

#[test]
fn test_wet_boost_louder_than_before() {
    let mut rack = ReverbRack::new();
    rack.prepare(44100.0, 2);
    let mut s = SoundEffectSettings::default();
    s.reverb_kind = ReverbKind::Convolution;
    s.reverb_preset = "hall".to_string();
    s.reverb_dry = 0.8;
    s.reverb_wet = 2.4;
    rack.update_params(&s);
    let mut sum_sq = 0.0_f32;
    let n = 44100_usize;
    for _ in 0..n {
        let mut frame = [0.5_f32, 0.4];
        rack.process(&mut frame, 2, &s);
        sum_sq += frame[0] * frame[0] + frame[1] * frame[1];
    }
    let rms = (sum_sq / (2.0 * n as f32)).sqrt();
    assert!(rms > 0.1, "hall 预设 RMS={} 过低", rms);
}

// --- 新增：专用算法测试 ---

#[test]
fn test_tunnel_process_no_nan() {
    let mut rack = ReverbRack::new();
    rack.prepare(44100.0, 2);
    let st = settings_for("algoTunnel");
    rack.update_params(&st);
    let mut nonzero = false;
    for _ in 0..44100 * 2 {
        let mut frame = [0.5_f32, 0.4];
        rack.process(&mut frame, 2, &st);
        assert!(frame[0].is_finite(), "Tunnel L NaN/Inf");
        assert!(frame[1].is_finite(), "Tunnel R NaN/Inf");
        if frame[0].abs() > 1e-6 {
            nonzero = true;
        }
    }
    assert!(nonzero, "Tunnel 输出全零，算法未生效");
}

#[test]
fn test_valley_process_no_nan() {
    let mut rack = ReverbRack::new();
    rack.prepare(44100.0, 2);
    let st = settings_for("algoValley");
    rack.update_params(&st);
    let mut nonzero = false;
    for _ in 0..44100 * 2 {
        let mut frame = [0.5_f32, 0.4];
        rack.process(&mut frame, 2, &st);
        assert!(frame[0].is_finite(), "Valley L NaN/Inf");
        assert!(frame[1].is_finite(), "Valley R NaN/Inf");
        if frame[0].abs() > 1e-6 {
            nonzero = true;
        }
    }
    assert!(nonzero, "Valley 输出全零，算法未生效");
}

#[test]
fn test_room_process_no_nan() {
    let mut rack = ReverbRack::new();
    rack.prepare(44100.0, 2);
    let st = settings_for("algoRoom");
    rack.update_params(&st);
    let mut nonzero = false;
    for _ in 0..44100 {
        let mut frame = [0.5_f32, 0.4];
        rack.process(&mut frame, 2, &st);
        assert!(frame[0].is_finite(), "Room L NaN/Inf");
        assert!(frame[1].is_finite(), "Room R NaN/Inf");
        if frame[0].abs() > 1e-6 {
            nonzero = true;
        }
    }
    assert!(nonzero, "Room 输出全零，算法未生效");
}

#[test]
fn test_chamber_process_no_nan() {
    let mut rack = ReverbRack::new();
    rack.prepare(44100.0, 2);
    let st = settings_for("algoChamber");
    rack.update_params(&st);
    let mut nonzero = false;
    for _ in 0..44100 {
        let mut frame = [0.5_f32, 0.4];
        rack.process(&mut frame, 2, &st);
        assert!(frame[0].is_finite(), "Chamber L NaN/Inf");
        assert!(frame[1].is_finite(), "Chamber R NaN/Inf");
        if frame[0].abs() > 1e-6 {
            nonzero = true;
        }
    }
    assert!(nonzero, "Chamber 输出全零，算法未生效");
}

#[test]
fn test_hall_process_no_nan() {
    let mut rack = ReverbRack::new();
    rack.prepare(44100.0, 2);
    let st = settings_for("algoHall");
    rack.update_params(&st);
    let mut nonzero = false;
    for _ in 0..44100 {
        let mut frame = [0.5_f32, 0.4];
        rack.process(&mut frame, 2, &st);
        assert!(frame[0].is_finite(), "Hall L NaN/Inf");
        assert!(frame[1].is_finite(), "Hall R NaN/Inf");
        if frame[0].abs() > 1e-6 {
            nonzero = true;
        }
    }
    assert!(nonzero, "Hall 输出全零，算法未生效");
}

#[test]
fn test_algorithm_switch_no_panic() {
    let mut rack = ReverbRack::new();
    rack.prepare(44100.0, 2);
    for p in [
        "church",
        "algoRoom",
        "algoTunnel",
        "algoValley",
        "algoChamber",
        "algoHall",
        "hall",
        "phone",
    ] {
        let st = settings_for(p);
        rack.update_params(&st);
        for _ in 0..100 {
            let mut frame = [0.5_f32, 0.4];
            rack.process(&mut frame, 2, &st);
        }
    }
}

#[test]
fn test_algo_presets_are_distinct() {
    let labels = [
        "algoRoom",
        "algoHall",
        "algoChamber",
        "algoTunnel",
        "algoValley",
    ];
    let mut feedbacks: Vec<f32> = Vec::new();
    let mut prev: Option<(f32, f32, f32, f32)> = None;
    for l in &labels {
        let p = preset_params(l);
        let fb = feedback_from_room(p.0);
        if let Some(pv) = prev {
            let diff =
                (p.0 - pv.0).abs() + (p.1 - pv.1).abs() + (p.2 - pv.2).abs() + (p.4 - pv.3).abs();
            assert!(diff > 0.05, "预设 {l} 与前一预设参数过于接近");
        }
        prev = Some((p.0, p.1, p.2, p.4));
        feedbacks.push(fb);
    }
    let scales: Vec<f32> = labels.iter().map(|l| preset_params(l).4).collect();
    let (min_s, max_s) = (
        scales.iter().cloned().fold(f32::MAX, f32::min),
        scales.iter().cloned().fold(f32::MIN, f32::max),
    );
    assert!(
        min_s <= 1.0 && max_s >= 1.5,
        "算法预设房间尺度未拉开（{}~{}），听感近似",
        min_s,
        max_s
    );
    let min_fb = feedbacks.iter().cloned().fold(f32::MAX, f32::min);
    let max_fb = feedbacks.iter().cloned().fold(f32::MIN, f32::max);
    assert!(
        max_fb - min_fb > 0.1,
        "算法预设 feedback 差值过小，听感趋同"
    );
}

// --- 卷积混响集成测试 ---

#[test]
#[cfg(feature = "convolution_ir")]
fn test_convolution_reverb_integration() {
    let mut rack = ReverbRack::new();
    rack.prepare(44100.0, 2);
    let mut s = SoundEffectSettings::default();
    s.reverb_kind = ReverbKind::Convolution;
    s.reverb_preset = "hall".to_string();
    s.reverb_dry = 0.8;
    s.reverb_wet = 0.5;
    rack.update_params(&s);

    let mut nonzero = false;
    for _ in 0..44100 * 2 {
        let mut frame = [0.5_f32, 0.4];
        rack.process(&mut frame, 2, &s);
        assert!(frame[0].is_finite(), "Convolution L NaN/Inf");
        assert!(frame[1].is_finite(), "Convolution R NaN/Inf");
        if frame[0].abs() > 1e-6 || frame[1].abs() > 1e-6 {
            nonzero = true;
        }
    }
    assert!(nonzero, "卷积混响输出全零，IR 未加载或处理失败");
}

#[test]
#[cfg(feature = "convolution_ir")]
fn test_convolution_vs_algorithm_different() {
    let mut rack_conv = ReverbRack::new();
    rack_conv.prepare(44100.0, 2);
    let mut s_conv = SoundEffectSettings::default();
    s_conv.reverb_kind = ReverbKind::Convolution;
    s_conv.reverb_preset = "church".to_string();
    s_conv.reverb_dry = 0.5;
    s_conv.reverb_wet = 0.5;
    rack_conv.update_params(&s_conv);

    let mut rack_algo = ReverbRack::new();
    rack_algo.prepare(44100.0, 2);
    let mut s_algo = SoundEffectSettings::default();
    s_algo.reverb_kind = ReverbKind::Algorithmic;
    s_algo.reverb_preset = "algoHall".to_string();
    s_algo.reverb_dry = 0.5;
    s_algo.reverb_wet = 0.5;
    rack_algo.update_params(&s_algo);

    let mut diff_found = false;
    for _ in 0..44100 {
        let mut f_conv = [0.5_f32, 0.4];
        let mut f_algo = [0.5_f32, 0.4];
        rack_conv.process(&mut f_conv, 2, &s_conv);
        rack_algo.process(&mut f_algo, 2, &s_algo);
        if (f_conv[0] - f_algo[0]).abs() > 0.01 || (f_conv[1] - f_algo[1]).abs() > 0.01 {
            diff_found = true;
            break;
        }
    }
    assert!(
        diff_found,
        "卷积混响和算法混响输出完全相同，卷积路径可能未生效"
    );
}

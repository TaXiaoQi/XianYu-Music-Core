use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn test_default_is_passthrough_bypass() {
    let mut proc = PitchRateProcessor::new(2, 44100);
    proc.prepare(44100.0, 2);
    let mut s = SoundEffectSettings::default();
    s.pitch_shift = 100.0;
    s.playback_rate = 100.0;
    s.preserves_pitch = true;
    proc.update_params(&s);
    assert!(!proc.sample_rate_mode);
    assert!(!proc.stretcher.is_active());
    assert_eq!(proc.effective_sample_rate(48000), 48000);
}

#[test]
fn test_chipmunk_rate_is_sample_rate_mode() {
    let mut proc = PitchRateProcessor::new(2, 44100);
    proc.prepare(44100.0, 2);
    let mut s = SoundEffectSettings::default();
    s.pitch_shift = 100.0;
    s.playback_rate = 150.0;
    s.preserves_pitch = false;
    proc.update_params(&s);
    assert!(proc.sample_rate_mode);
    assert!(!proc.stretcher.is_active());
    assert_eq!(proc.effective_sample_rate(44100), 66150);
}

#[test]
fn test_preserve_pitch_rate_uses_wsola() {
    let mut proc = PitchRateProcessor::new(2, 44100);
    proc.prepare(44100.0, 2);
    let mut s = SoundEffectSettings::default();
    s.pitch_shift = 100.0;
    s.playback_rate = 150.0;
    s.preserves_pitch = true;
    proc.update_params(&s);
    assert!(!proc.sample_rate_mode);
    assert!(proc.stretcher.is_active());
    assert_eq!(proc.effective_sample_rate(44100), 44100);
}

#[test]
fn test_pitch_shift_keeps_tempo() {
    let mut proc = PitchRateProcessor::new(2, 44100);
    proc.prepare(44100.0, 2);
    let mut s = SoundEffectSettings::default();
    s.pitch_shift = 80.0;
    s.playback_rate = 100.0;
    s.preserves_pitch = true;
    proc.update_params(&s);
    assert!(proc.active);
    assert!(proc.stretcher.is_active());
    assert_eq!(proc.effective_sample_rate(44100), 44100);
}

#[test]
fn test_no_nan_through_wsola_path() {
    let mut proc = PitchRateProcessor::new(2, 44100);
    let data: Vec<f32> = (0..48000 * 2)
        .map(|i| ((i as f32 / 44100.0) * 440.0 * std::f32::consts::TAU).sin() * 0.5)
        .collect();
    let sink = std::sync::Arc::new(std::sync::Mutex::new(data.clone()));
    let inner = iterator_test_source(sink);
    proc.prepare(44100.0, 2);
    let mut s = SoundEffectSettings::default();
    s.pitch_shift = 100.0;
    s.playback_rate = 130.0;
    s.preserves_pitch = true;
    proc.update_params(&s);

    let mut out = [0.0f32; 2];
    let mut produced = 0usize;
    while proc.fill(&mut inner.clone(), &mut out) && produced < 200_000 {
        assert!(out.iter().all(|v| v.is_finite()), "产生 NaN");
        produced += 1;
    }
    assert!(produced > 1000, "拉伸路径产出过少: {produced}");
}

#[test]
fn test_pitch_shift_semitone_accuracy() {
    let sr = 44100.0_f32;
    let freq = 440.0_f32;
    let semitones = 3.0_f32;
    let expected = freq * 2.0f32.powf(semitones / 12.0);

    let mut data: Vec<f32> = Vec::with_capacity((sr as usize) * 6 * 2);
    for i in 0..(sr as usize) * 6 {
        let s = (freq * (i as f32 / sr) * std::f32::consts::TAU).sin() * 0.5;
        data.push(s);
        data.push(s);
    }
    let sink = std::sync::Arc::new(std::sync::Mutex::new(data));
    let inner = iterator_test_source(sink);

    let mut proc = PitchRateProcessor::new(2, 44100);
    proc.prepare(44100.0, 2);
    let mut s = SoundEffectSettings::default();
    s.pitch_shift = 100.0 * 2.0f32.powf(semitones / 12.0);
    s.playback_rate = 100.0;
    s.preserves_pitch = true;
    proc.update_params(&s);

    let mut out = [0.0f32; 2];
    let mut collected: Vec<f32> = Vec::new();
    let mut src = inner;
    while proc.fill(&mut src, &mut out) && collected.len() < 44100 * 6 {
        collected.push(out[0]);
        collected.push(out[1]);
    }
    assert!(collected.len() > 44100 * 2, "产出过少");

    let measured = measure_freq(&collected, sr);
    let err = (measured - expected).abs() / expected;
    assert!(
        err < 0.01,
        "+3 半音实测 {measured:.2}Hz 偏离期望 {expected:.2}Hz 达 {err:.4}"
    );
}

#[test]
fn test_resampler_only_pitch_accuracy() {
    let sr = 44100.0_f32;
    let freq = 440.0_f32;
    let semitones = 3.0_f32;
    let expected = freq * 2.0f32.powf(semitones / 12.0);

    let mut data: Vec<f32> = Vec::with_capacity((sr as usize) * 6 * 2);
    for i in 0..(sr as usize) * 6 {
        let s = (freq * (i as f32 / sr) * std::f32::consts::TAU).sin() * 0.5;
        data.push(s);
        data.push(s);
    }
    let sink = std::sync::Arc::new(std::sync::Mutex::new(data));
    let inner = iterator_test_source(sink);

    let mut proc = PitchRateProcessor::new(2, 44100);
    proc.prepare(44100.0, 2);
    let mut s = SoundEffectSettings::default();
    let p = 100.0 * 2.0f32.powf(semitones / 12.0);
    s.pitch_shift = p;
    s.playback_rate = p;
    s.preserves_pitch = true;
    proc.update_params(&s);
    assert!(!proc.stretcher.is_active(), "隔离条件失效");

    let mut out = [0.0f32; 2];
    let mut collected: Vec<f32> = Vec::new();
    let mut src = inner;
    while proc.fill(&mut src, &mut out) && collected.len() < 44100 * 6 {
        collected.push(out[0]);
        collected.push(out[1]);
    }
    let measured = measure_freq(&collected, sr);
    let err = (measured - expected).abs() / expected;
    assert!(
        err < 0.01,
        "纯重采样 +3 半音实测 {measured:.2}Hz 偏离期望 {expected:.2}Hz 达 {err:.4}"
    );
}

fn measure_freq(collected: &[f32], sr: f32) -> f32 {
    let begin = sr as usize;
    let end = (3.0 * sr) as usize;
    let mut crossings = 0usize;
    let mut prev = collected[begin * 2];
    for f in begin + 1..end {
        let v = collected[f * 2];
        if prev <= 0.0 && v > 0.0 {
            crossings += 1;
        }
        prev = v;
    }
    crossings as f32 / 2.0
}

#[test]
fn test_cubic_kernel_pure() {
    let sr = 44100.0_f64;
    let freq = 440.0_f64;
    let ratio = 2.0f64.powf(3.0 / 12.0);
    let n = (sr * 3.0) as usize;
    let src: Vec<f32> = (0..n)
        .map(|i| (freq * i as f64 / sr * std::f64::consts::TAU).sin() as f32 * 0.5)
        .collect();
    let mut out: Vec<f32> = Vec::new();
    let mut pos = 0.0_f64;
    while pos + 3.0 < n as f64 - 1.0 {
        let idx = pos.floor() as usize;
        let t = (pos - idx as f64) as f32;
        let t2 = t * t;
        let t3 = t2 * t;
        let s0 = src[idx];
        let s1 = src[idx + 1];
        let s2 = src[idx + 2];
        let s3 = src[idx + 3];
        let v = 0.5
            * ((2.0 * s1)
                + (-s0 + s2) * t
                + (2.0 * s0 - 5.0 * s1 + 4.0 * s2 - s3) * t2
                + (-s0 + 3.0 * s1 - 3.0 * s2 + s3) * t3);
        out.push(v);
        pos += ratio;
    }
    let begin = (sr as usize).min(out.len() - 1);
    let end = ((2.0 * sr) as usize).min(out.len());
    let mut crossings = 0usize;
    let mut prev = out[begin];
    for i in begin + 1..end {
        if prev <= 0.0 && out[i] > 0.0 {
            crossings += 1;
        }
        prev = out[i];
    }
    let measured = crossings as f32;
    let expected = (freq * ratio) as f32;
    let err = (measured - expected).abs() / expected;
    assert!(err < 0.01, "纯核实测 {measured:.2}Hz 期望 {expected:.2}Hz");
}

fn iterator_test_source(data: Arc<Mutex<Vec<f32>>>) -> TestSource {
    TestSource { data, pos: 0 }
}

struct TestSource {
    data: Arc<Mutex<Vec<f32>>>,
    pos: usize,
}
impl Clone for TestSource {
    fn clone(&self) -> Self {
        TestSource {
            data: self.data.clone(),
            pos: self.pos,
        }
    }
}
impl Iterator for TestSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let d = self.data.lock().unwrap_or_else(|e| e.into_inner());
        if self.pos < d.len() {
            let v = d[self.pos];
            self.pos += 1;
            Some(v)
        } else {
            None
        }
    }
}
impl std::fmt::Debug for TestSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestSource").finish()
    }
}

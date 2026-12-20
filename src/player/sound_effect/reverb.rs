#![allow(dead_code)]
use super::convolution::ConvolutionReverb;
use super::dsp::{soft_clip, SmoothedValue};
use super::{ReverbKind, SoundEffectSettings};
// ===== FIXED_GAIN =====
const FIXED_GAIN: f32 = 0.040;
const WET_BOOST: f32 = 1.00;
const ER_GAIN: f32 = 0.0;
const SCALE_ROOM: f32 = 0.280;
const OFFSET_ROOM: f32 = 0.70;
const ROOM_EXTEND_SLOPE: f32 = 0.0150;
const FEEDBACK_MAX: f32 = 0.92;
const SCALE_DAMP: f32 = 0.55;
const ALLPASS_FEEDBACK: f32 = 0.50;
const LIMITER_CEILING: f32 = 0.950;
const MAX_ROOM_SCALE: f32 = 2.3;
const COMB_L: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const COMB_R: [usize; 8] = [1139, 1211, 1300, 1379, 1445, 1514, 1580, 1640];
const ALLPASS_L: [usize; 4] = [556, 441, 341, 225];
const ALLPASS_R: [usize; 4] = [579, 464, 364, 248];
const ER_DELAYS_MS: [f32; 6] = [11.00, 19.00, 29.00, 37.00, 47.00, 61.0];
const ER_GAINS: [f32; 6] = [0.650, 0.520, 0.450, 0.380, 0.320, 0.25];
// ===== 梳状滤波器 =====
struct Comb {
    // 梳状滤波器
    buffer: Vec<f32>,
    idx: usize,
    len: usize,
    feedback: f32,
    filter_store: f32,
    damp1: f32,
    damp2: f32,
} // 梳状滤波器
impl Comb {
    // 梳状滤波器
    fn with_capacity(cap: usize) -> Self {
        Self {
            buffer: vec![0.0; cap.max(1)],
            idx: 0,
            len: cap.max(1),
            feedback: 0.5,
            filter_store: 0.0,
            damp1: 0.5,
            damp2: 0.5,
        }
    }

    fn set_len(&mut self, new_len: usize) {
        let new_len = new_len.max(1).min(self.buffer.len());
        if new_len != self.len {
            self.buffer.fill(0.0);
            self.idx = 0;
            self.filter_store = 0.0;
            self.len = new_len;
        }
    }

    fn clear(&mut self) {
        self.buffer.fill(0.0);
        self.idx = 0;
        self.filter_store = 0.0;
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let output = self.buffer[self.idx];
        self.filter_store = output * self.damp2 + self.filter_store * self.damp1;
        self.buffer[self.idx] = input + self.filter_store * self.feedback;
        self.idx = if self.idx + 1 >= self.len {
            0
        } else {
            // 反之
            self.idx + 1
        };
        output
    }
} // 梳状滤波器
  // ===== 全通滤波器 =====
struct Allpass {
    // 全通滤波器
    buffer: Vec<f32>,
    idx: usize,
    len: usize,
    feedback: f32,
} // 全通滤波器
impl Allpass {
    // 全通滤波器
    fn with_capacity(cap: usize) -> Self {
        Self {
            buffer: vec![0.0; cap.max(1)],
            idx: 0,
            len: cap.max(1),
            feedback: ALLPASS_FEEDBACK,
        }
    }

    fn set_len(&mut self, new_len: usize) {
        let new_len = new_len.max(1).min(self.buffer.len());
        if new_len != self.len {
            self.buffer.fill(0.0);
            self.idx = 0;
            self.len = new_len;
        }
    }

    fn clear(&mut self) {
        self.buffer.fill(0.0);
        self.idx = 0;
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let bufout = self.buffer[self.idx];
        let output = -input + bufout;
        self.buffer[self.idx] = input + bufout * self.feedback;
        self.idx = if self.idx + 1 >= self.len {
            0
        } else {
            // 反之
            self.idx + 1
        };
        output
    }
} // 全通滤波器
  // ===== 早期反射 =====
struct EarlyReflections {
    // 早期反射
    delays: [Vec<f32>; 6],
    indices: [usize; 6],
    gains: [f32; 6],
} // 早期反射
impl EarlyReflections {
    // 早期反射
    fn new(sample_rate: f32) -> Self {
        let sr = sample_rate;
        let delays = std::array::from_fn(|i| {
            let len = ((ER_DELAYS_MS[i] * sr / 1000.0).round() as usize).max(1);
            vec![0.0; len]
        });
        Self {
            delays,
            indices: [0; 6],
            gains: ER_GAINS,
        }
    }

    fn clear(&mut self) {
        for d in &mut self.delays {
            d.fill(0.0);
        }
        self.indices = [0; 6];
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let mut sum = 0.0_f32;
        for i in 0..6 {
            let out = self.delays[i][self.indices[i]];
            self.delays[i][self.indices[i]] = input;
            self.indices[i] = if self.indices[i] + 1 >= self.delays[i].len() {
                0
            } else {
                // 反之
                self.indices[i] + 1
            };
            sum += out * self.gains[i];
        }
        sum
    }
} // 早期反射
  // ===== build_combs =====
fn build_combs(bases: [usize; 8], sample_rate: f32) -> [Comb; 8] {
    let cap = |b: usize| -> usize {
        (((b as f32 * sample_rate / 44100.0) * MAX_ROOM_SCALE).round() as usize).max(1)
    };
    let base = |b: usize| -> usize { ((b as f32 * sample_rate / 44100.0).round() as usize).max(1) };
    let mut arr: [Comb; 8] = std::array::from_fn(|i| Comb::with_capacity(cap(bases[i])));
    for (i, c) in arr.iter_mut().enumerate() {
        c.set_len(base(bases[i]));
    }
    arr
}
fn build_allpasses(bases: [usize; 4], sample_rate: f32) -> [Allpass; 4] {
    let cap = |b: usize| -> usize {
        (((b as f32 * sample_rate / 44100.0) * MAX_ROOM_SCALE).round() as usize).max(1)
    };
    let base = |b: usize| -> usize { ((b as f32 * sample_rate / 44100.0).round() as usize).max(1) };
    let mut arr: [Allpass; 4] = std::array::from_fn(|i| Allpass::with_capacity(cap(bases[i])));
    for (i, a) in arr.iter_mut().enumerate() {
        a.set_len(base(bases[i]));
    }
    arr
} // build_allpasses
  // ===== 混响处理链 =====
pub struct ReverbRack {
    // 混响处理链
    sample_rate: f32,
    channels: usize,
    enabled: SmoothedValue,

    // --- FFT 卷积混响引擎（ReverbKind::Convolution 时使用）---
    convolution: ConvolutionReverb,

    // --- Freeverb 路径（ReverbKind::Algorithmic 时使用）---
    combs_l: [Comb; 8],
    combs_r: [Comb; 8],
    allpass_l: [Allpass; 4],
    allpass_r: [Allpass; 4],
    early_l: EarlyReflections,
    early_r: EarlyReflections,

    // --- 公共参数 ---
    cur_preset: String,
    cur_kind: ReverbKind,
    room_size: f32,
    damping: f32,
    width: f32,
    input_gain: f32,
    room_scale: f32,
    limiter_gain: f32,
} // 混响处理链
impl Default for ReverbRack {
    fn default() -> Self {
        Self::new()
    }
}

impl ReverbRack {
    // 混响处理链
    pub fn new() -> Self {
        Self {
            sample_rate: 44100.0,
            channels: 2,
            enabled: SmoothedValue::new(0.0),
            convolution: ConvolutionReverb::new(),
            combs_l: build_combs(COMB_L, 44100.0),
            combs_r: build_combs(COMB_R, 44100.0),
            allpass_l: build_allpasses(ALLPASS_L, 44100.0),
            allpass_r: build_allpasses(ALLPASS_R, 44100.0),
            early_l: EarlyReflections::new(44100.0),
            early_r: EarlyReflections::new(44100.0),
            cur_preset: String::new(),
            cur_kind: ReverbKind::None,
            room_size: 0.5,
            damping: 0.5,
            width: 1.0,
            input_gain: 1.0,
            room_scale: 1.0,
            limiter_gain: 1.0,
        }
    }

    pub fn prepare(&mut self, sample_rate: f32, channels: usize) {
        self.sample_rate = sample_rate;
        self.channels = channels;
        self.enabled.set_time_constant(0.05, sample_rate);
        self.convolution.prepare(sample_rate);
        self.combs_l = build_combs(COMB_L, sample_rate);
        self.combs_r = build_combs(COMB_R, sample_rate);
        self.allpass_l = build_allpasses(ALLPASS_L, sample_rate);
        self.allpass_r = build_allpasses(ALLPASS_R, sample_rate);
        self.early_l = EarlyReflections::new(sample_rate);
        self.early_r = EarlyReflections::new(sample_rate);
        self.cur_kind = ReverbKind::None;
        self.cur_preset.clear();
        self.room_scale = 1.0;
        self.limiter_gain = 1.0;
    }

    pub fn reset(&mut self) {
        self.convolution.reset();
        for c in &mut self.combs_l {
            c.clear();
        }
        for c in &mut self.combs_r {
            c.clear();
        }
        for a in &mut self.allpass_l {
            a.clear();
        }
        for a in &mut self.allpass_r {
            a.clear();
        }
        self.early_l.clear();
        self.early_r.clear();
        self.limiter_gain = 1.0;
    }

    pub fn update_params(&mut self, s: &SoundEffectSettings) {
        let active = s.reverb_kind != ReverbKind::None && !s.reverb_preset.is_empty();
        self.enabled.set_target(if active { 1.0 } else { 0.0 });

        if s.reverb_kind == ReverbKind::Convolution && !s.reverb_preset.is_empty() {
            self.convolution.load_preset(&s.reverb_preset);
        }

        let (room, damp, width, gain, scale) = preset_params(&s.reverb_preset);

        if s.reverb_kind != self.cur_kind
            || s.reverb_preset != self.cur_preset
            || room != self.room_size
            || damp != self.damping
            || width != self.width
            || gain != self.input_gain
            || scale != self.room_scale
        {
            self.cur_kind = s.reverb_kind.clone();
            self.cur_preset = s.reverb_preset.clone();
            self.room_size = room;
            self.damping = damp;
            self.width = width;
            self.input_gain = gain;
            self.room_scale = scale;

            let want_len = |base: usize| -> usize {
                (((base as f32 * self.sample_rate / 44100.0) * scale).round() as usize).max(1)
            };
            for (i, c) in self.combs_l.iter_mut().enumerate() {
                c.set_len(want_len(COMB_L[i]));
            }
            for (i, c) in self.combs_r.iter_mut().enumerate() {
                c.set_len(want_len(COMB_R[i]));
            }
            for (i, a) in self.allpass_l.iter_mut().enumerate() {
                a.set_len(want_len(ALLPASS_L[i]));
            }
            for (i, a) in self.allpass_r.iter_mut().enumerate() {
                a.set_len(want_len(ALLPASS_R[i]));
            }

            let fb = feedback_from_room(room);
            let damp1 = damp * SCALE_DAMP;
            let damp2 = 1.0 - damp1;
            for c in &mut self.combs_l {
                c.feedback = fb;
                c.damp1 = damp1;
                c.damp2 = damp2;
            }
            for c in &mut self.combs_r {
                c.feedback = fb;
                c.damp1 = damp1;
                c.damp2 = damp2;
            }
        }
    }

    pub fn process(&mut self, frame: &mut [f32], channels: u16, s: &SoundEffectSettings) {
        if channels != 2 || frame.len() < 2 {
            return;
        }
        let w = self.enabled.tick();
        if w < 0.001 {
            return;
        }

        let in_l = frame[0];
        let in_r = frame[1];

        let (wet_l, wet_r) =
            if s.reverb_kind == ReverbKind::Convolution && self.convolution.is_loaded() {
                self.convolution.process(in_l, in_r)
            } else {
                // 反之
                self.process_freeverb(in_l, in_r)
            };
        let dry_gain = 1.0 + (s.reverb_dry.clamp(0.0, 1.0) - 1.0) * w;
        let wet = s.reverb_wet.clamp(0.0, 1.0) * w;
        let wet1 = wet * (self.width * 0.5 + 0.5);
        let wet2 = wet * (self.width * 0.5 - 0.5);
        let wet_out_l = wet_l * wet1 + wet_r * wet2;
        let wet_out_r = wet_r * wet1 + wet_l * wet2;
        let mixed_l = in_l * dry_gain + wet_out_l;
        let mixed_r = in_r * dry_gain + wet_out_r;

        let peak = mixed_l.abs().max(mixed_r.abs()).max(1e-9);
        let target_gain = if peak > LIMITER_CEILING {
            LIMITER_CEILING / peak
        } else {
            // 反之
            1.0
        };
        let coeff = if target_gain < self.limiter_gain {
            0.5
        } else {
            // 反之
            0.0005
        };
        self.limiter_gain += (target_gain - self.limiter_gain) * coeff;
        let comp = 1.0 + (self.limiter_gain - 1.0) * w;
        frame[0] = soft_clip(mixed_l * comp);
        frame[1] = soft_clip(mixed_r * comp);
    }

    // --- Freeverb 处理 ---
    #[inline]
    fn process_freeverb(&mut self, in_l: f32, in_r: f32) -> (f32, f32) {
        let er_l = self.early_l.process(in_l) * ER_GAIN;
        let er_r = self.early_r.process(in_r) * ER_GAIN;
        let ig = FIXED_GAIN * self.input_gain;
        let input_l = in_l * ig;
        let input_r = in_r * ig;
        let mut out_l = 0.0_f32;
        for c in &mut self.combs_l {
            out_l += c.process(input_l);
        }
        for a in &mut self.allpass_l {
            out_l = a.process(out_l);
        }
        let mut out_r = 0.0_f32;
        for c in &mut self.combs_r {
            out_r += c.process(input_r);
        }
        for a in &mut self.allpass_r {
            out_r = a.process(out_r);
        }
        (out_l * WET_BOOST + er_l, out_r * WET_BOOST + er_r)
    }
} // 混响处理链
  // ===== feedback_from_room =====
#[inline(always)]
fn feedback_from_room(room: f32) -> f32 {
    // 房间尺寸→反馈系数
    if room <= 1.0 {
        (room * SCALE_ROOM + OFFSET_ROOM).min(FEEDBACK_MAX)
    } else {
        // 反之
        (OFFSET_ROOM + SCALE_ROOM + (room - 1.0) * ROOM_EXTEND_SLOPE).min(FEEDBACK_MAX)
    }
} // feedback_from_room
  // ===== preset_params =====
fn preset_params(preset: &str) -> (f32, f32, f32, f32, f32) {
    match preset {
        // --- 13 个卷积混响预设（IR 路径使用；延迟线与 Freeverb 无关，统一 scale=1.0）---
        "phone" => (0.10, 0.80, 0.0, 1.0, 1.0),
        "church" => (0.55, 0.55, 0.70, 1.0, 1.0),
        "hall" => (0.60, 0.50, 0.70, 1.0, 1.0),
        "cinema" => (0.50, 0.55, 0.60, 1.0, 1.0),
        "restaurant" => (0.30, 0.65, 0.50, 1.0, 1.0),
        "bathroom" => (0.20, 0.70, 0.40, 1.0, 1.0),
        "room" => (0.30, 0.60, 0.50, 1.0, 1.0),
        "stereo" => (0.45, 0.50, 0.65, 1.0, 1.0),
        "matrixReverb1" => (0.40, 0.55, 0.60, 1.0, 1.0),
        "matrixReverb2" => (0.45, 0.60, 0.60, 1.0, 1.0),
        "cardioidSpread" => (0.40, 0.55, 0.65, 1.0, 1.0),
        "magneticStereo" => (0.50, 0.55, 0.65, 1.0, 1.0),
        "feedbackSuppressor" => (0.35, 0.70, 0.50, 1.0, 1.0),
        // --- 5 个算法混响预设（Freeverb 表达能力内，room_size/damping/width/room_scale 均差异化）---
        "algoRoom" => (0.20, 0.62, 0.30, 1.0, 0.70),
        "algoChamber" => (0.44, 0.88, 0.45, 1.0, 1.00),
        "algoHall" => (0.60, 0.45, 0.75, 1.0, 1.40),
        "algoTunnel" => (0.70, 0.55, 0.25, 1.0, 1.70),
        "algoValley" => (0.78, 0.35, 0.80, 1.0, 2.10),
        _ => (0.40, 0.55, 0.60, 1.0, 1.0),
    }
} // preset_params
  // ===== tests =====

#[cfg(test)]
#[path = "reverb_tests.rs"]
mod tests;

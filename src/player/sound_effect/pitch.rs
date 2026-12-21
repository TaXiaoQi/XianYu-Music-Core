use super::phase_vocoder::PhaseVocoder;
use super::SoundEffectSettings;
use std::collections::VecDeque;
#[derive(Clone)]
struct AaBiquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: Vec<f32>,
    x2: Vec<f32>,
    y1: Vec<f32>,
    y2: Vec<f32>,
    cutoff: f32,
    enabled: bool,
}

impl AaBiquad {
    fn disabled(channels: usize) -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            x1: vec![0.0; channels],
            x2: vec![0.0; channels],
            y1: vec![0.0; channels],
            y2: vec![0.0; channels],
            cutoff: 0.0,
            enabled: false,
        }
    }

    fn set_lowpass(&mut self, sample_rate: f32, fc: f32, channels: usize) {
        if channels != self.x1.len() {
            *self = Self::disabled(channels);
        }
        let fc = fc.clamp(20.0, 0.49 * sample_rate);
        let w0 = std::f32::consts::TAU * fc / sample_rate;
        let cosw = w0.cos();
        let alpha = w0.sin() / (2.0 * std::f32::consts::SQRT_2);
        let a0 = 1.0 + alpha;
        self.b0 = ((1.0 - cosw) * 0.5) / a0;
        self.b1 = (1.0 - cosw) / a0;
        self.b2 = self.b0;
        self.a1 = (-2.0 * cosw) / a0;
        self.a2 = (1.0 - alpha) / a0;
        self.cutoff = fc;
        self.enabled = true;
    }

    fn reset_state(&mut self) {
        self.x1.iter_mut().for_each(|v| *v = 0.0);
        self.x2.iter_mut().for_each(|v| *v = 0.0);
        self.y1.iter_mut().for_each(|v| *v = 0.0);
        self.y2.iter_mut().for_each(|v| *v = 0.0);
    }

    #[inline]
    fn tick(&mut self, c: usize, x: f32) -> f32 {
        if !self.enabled {
            return x;
        }
        let y = self.b0 * x + self.b1 * self.x1[c] + self.b2 * self.x2[c]
            - self.a1 * self.y1[c]
            - self.a2 * self.y2[c];
        self.x2[c] = self.x1[c];
        self.x1[c] = x;
        self.y2[c] = self.y1[c];
        self.y1[c] = y;
        y
    }
}

pub struct PitchRateProcessor {
    // PitchRateProcessor
    channels: usize,  // 声道数
    sample_rate: f32, // 采样率
    // ---- 重采样（变调） ----
    ratio: f64,               // 重采样比率
    read_pos: f64,            // 读取位置
    input_buf: VecDeque<f32>, // 输入缓冲
    active: bool,             // 激活状态
    aa_filter: AaBiquad,

    // ---- 纯黑胶变速（sample_rate 调整，样本直通） ----
    sample_rate_mode: bool, // 变速模式
    rate_multiplier: f32,   // 速率倍率
    // ---- 相位声码器（变速保持音钳 / 变调速度补偿） ----
    stretcher: PhaseVocoder,

    eof: bool, // 结束标记
} // PitchRateProcessor
impl PitchRateProcessor {
    // PitchRateProcessor
    pub fn new(channels: u16, sample_rate: u32) -> Self {
        // new
        let ch = channels as usize; // 声道数换算
        let sr = sample_rate as f32;
        let mut stretcher = PhaseVocoder::new();
        stretcher.prepare(sr, ch);
        Self {
            // 初始化
            channels: ch.max(1), // 至少单声道
            sample_rate: sr,
            ratio: 1.0,                               // 直通比率
            read_pos: 0.0,                            // 起始位置
            input_buf: VecDeque::with_capacity(8192), // 预分配输入缓冲
            active: false,                            // 默认旁路
            aa_filter: AaBiquad::disabled(ch.max(1)),
            sample_rate_mode: false, // 默认关闭
            rate_multiplier: 1.0,    // 一倍速
            stretcher,
            eof: false, // 未结束
        } // new
    } // new
    pub fn prepare(&mut self, sample_rate: f32, channels: usize) {
        // prepare
        self.sample_rate = sample_rate; // 更新采样率
        self.channels = channels.max(1); // 更新声道数
        self.input_buf.clear(); // 清空缓冲
        self.read_pos = 0.0; // 重置读取位
        self.eof = false; // 清除结束标记
        self.aa_filter = AaBiquad::disabled(self.channels);
        self.stretcher.prepare(sample_rate, self.channels);
    } // prepare
    pub fn reset(&mut self) {
        // reset
        self.input_buf.clear(); // 清空缓冲
        self.read_pos = 0.0; // 重置读取位
        self.eof = false; // 清除结束标记
        self.aa_filter.reset_state();
        self.stretcher.reset();
    } // reset
    pub fn update_params(&mut self, s: &SoundEffectSettings) {
        // update_params
        let raw_rate = if !s.playback_rate.is_finite() || s.playback_rate <= 0.0 {
            100.0
        } else {
            s.playback_rate
        };
        let raw_pitch = if !s.pitch_shift.is_finite() || s.pitch_shift <= 0.0 {
            100.0
        } else {
            s.pitch_shift
        };
        let t = (raw_rate / 100.0).clamp(0.25, 4.0);
        let p = (raw_pitch / 100.0).clamp(0.25, 4.0);
        let pitch_changed = (p - 1.0).abs() >= 0.001;
        let rate_changed = (t - 1.0).abs() >= 0.001;
        let preserves = s.preserves_pitch;
        if !pitch_changed && !rate_changed {
            self.active = false; // 退出激活
            self.sample_rate_mode = false; // 关闭变速模式
            self.rate_multiplier = 1.0; // 恢复一倍速
            self.ratio = 1.0; // 恢复直通
            if self.aa_filter.enabled {
                self.aa_filter.enabled = false;
                self.aa_filter.cutoff = 0.0;
                self.aa_filter.reset_state();
            }
            self.stretcher.set_stretch(1.0);
            self.stretcher.reset();
            return;
        } // update_params

        if !preserves && !pitch_changed {
            self.active = false;
            self.sample_rate_mode = true;
            self.rate_multiplier = t;
            self.ratio = 1.0;
            if self.aa_filter.enabled {
                self.aa_filter.enabled = false;
                self.aa_filter.cutoff = 0.0;
                self.aa_filter.reset_state();
            }
            self.stretcher.set_stretch(1.0);
            self.stretcher.reset();
            return;
        }

        let pitch_eff = if preserves { p } else { p * t };
        let tempo = t;
        let resample_ratio = pitch_eff;
        let stretch_factor = (tempo / pitch_eff).clamp(0.25, 4.0);
        self.ratio = resample_ratio as f64;
        self.active = (resample_ratio - 1.0).abs() >= 0.001;

        if self.active && resample_ratio > 1.05 {
            let want = 0.45 * self.sample_rate / resample_ratio;
            if (self.aa_filter.cutoff - want).abs() > want * 0.05 || !self.aa_filter.enabled {
                self.aa_filter
                    .set_lowpass(self.sample_rate, want, self.channels);
            }
        } else if self.aa_filter.enabled && !self.active {
            self.aa_filter.enabled = false;
            self.aa_filter.cutoff = 0.0;
            self.aa_filter.reset_state();
        }

        self.sample_rate_mode = false;
        self.rate_multiplier = 1.0;
        self.stretcher.set_stretch(stretch_factor);
    } // update_params
    pub fn effective_sample_rate(&self, inner_rate: u32) -> u32 {
        // effective_sample_rate
        if self.sample_rate_mode {
            ((inner_rate as f32) * self.rate_multiplier)
                .round()
                .max(1.0) as u32
        } else {
            // 反之
            inner_rate // 原样返回
        } // effective_sample_rate
    } // effective_sample_rate
    fn fill_resampled<I: Iterator<Item = f32>>(&mut self, inner: &mut I, out: &mut [f32]) -> bool {
        let ch = self.channels; // 取声道数
        if !self.active {
            for c in 0..ch.min(out.len()) {
                match inner.next() {
                    Some(s) => out[c] = s,
                    None => {
                        self.eof = true;
                        return false;
                    }
                } // fill_resampled
            } // fill_resampled
            return true; // 继续供给
        } // fill_resampled
        if !self.eof {
            // 未到流末尾
            self.ensure_input(inner); // 补充输入
        } // fill_resampled
        let need_frames = (self.read_pos as usize) + 4;
        if self.input_buf.len() < need_frames * ch {
            // 缓冲不足
            if self.eof {
                // 已到末尾
                let idx = self.read_pos as usize; // 帧下标
                if idx * ch < self.input_buf.len() {
                    // 仍有余量
                    for c in 0..ch.min(out.len()) {
                        // 逐声道复制
                        out[c] = self.input_buf.get(idx * ch + c).copied().unwrap_or(0.0);
                        // 尾部样本直出
                    } // fill_resampled
                    return true;
                }
                for c in 0..ch.min(out.len()) {
                    out[c] = 0.0;
                } // fill_resampled
                return false; // 供给完毕
            } // fill_resampled
            for c in 0..ch.min(out.len()) {
                out[c] = 0.0;
            } // fill_resampled
            return true; // 填零继续
        } // fill_resampled
        let idx = self.read_pos.floor() as usize; // 插值基准帧
        let t = (self.read_pos - idx as f64) as f32;
        let t2 = t * t;
        let t3 = t2 * t;
        for c in 0..ch.min(out.len()) {
            // 逐声道插值
            let s0 = self.input_buf[idx * ch + c]; // 前帧样本
            let s1 = self.input_buf[(idx + 1) * ch + c]; // 当前帧样本
            let s2 = self.input_buf[(idx + 2) * ch + c];
            let s3 = self.input_buf[(idx + 3) * ch + c];
            out[c] = 0.5
                * ((2.0 * s1)
                    + (-s0 + s2) * t
                    + (2.0 * s0 - 5.0 * s1 + 4.0 * s2 - s3) * t2
                    + (-s0 + 3.0 * s1 - 3.0 * s2 + s3) * t3);
        } // fill_resampled
        self.read_pos += self.ratio; // 推进读取位
        let consumed = self.read_pos.floor() as usize; // 已消费帧数
        if consumed > 0 {
            // 有消费才清理
            let to_remove = (consumed * ch).min(self.input_buf.len()); // 待丢弃样本
            for _ in 0..to_remove {
                // 弹出旧样本
                self.input_buf.pop_front(); // 移除队首
            } // fill_resampled
            self.read_pos -= consumed as f64; // 回退余量
        } // fill_resampled
        true // 成功
    } // fill_resampled
    fn ensure_input<I: Iterator<Item = f32>>(&mut self, inner: &mut I) {
        // 按需补充输入
        if self.eof {
            // 已结束
            return; // 直接返回
        } // ensure_input
        let consumption = self.ratio.max(1.0); // 每帧消费量
        let max_per_call = (consumption.ceil() as usize).max(1).min(32); // 单次上限
        let target = (self.read_pos as usize) + 4;
        let ch = self.channels;
        for _ in 0..max_per_call {
            // 分批补充
            let need_more = self.input_buf.len() < target * ch;
            if !need_more {
                // 已够用
                break; // 停止补充
            } // ensure_input
            let mut frame_eof = false; // 帧末标记
            for c in 0..ch {
                match inner.next() {
                    // 读取下一样本
                    Some(s) => self.input_buf.push_back(self.aa_filter.tick(c, s)),
                    None => {
                        // 源枯竭
                        frame_eof = true; // 标记帧末
                        self.input_buf.push_back(0.0); // 补静音
                    } // ensure_input
                } // ensure_input
            } // ensure_input
            if frame_eof {
                // 帧末处理
                self.eof = true; // 标记结束
                for _ in 0..ch * 4 {
                    self.input_buf.push_back(0.0); // 填充静音
                } // ensure_input
                break; // 结束补充
            } // ensure_input
        } // ensure_input
    } // ensure_input

    pub fn fill<I: Iterator<Item = f32>>(&mut self, inner: &mut I, out: &mut [f32]) -> bool {
        let ch = self.channels.min(out.len());
        let stretch_active = self.stretcher.is_active();

        if !self.active && !stretch_active && !self.sample_rate_mode {
            return self.fill_resampled(inner, out);
        }

        if self.sample_rate_mode {
            return self.fill_resampled(inner, out);
        }

        if !stretch_active {
            return self.fill_resampled(inner, out);
        }

        loop {
            if self.stretcher.emittable_frames() >= 1 {
                self.stretcher.pop_output(out);
                return true;
            }

            if self.stretcher.produce() {
                continue;
            }

            let mut frame_buf = [0.0f32; 8];
            let got = self.fill_resampled(inner, &mut frame_buf[..ch]);
            if got {
                self.stretcher.push_input(&frame_buf[..ch]);
                continue;
            }

            if !self.stretcher.is_drained() {
                self.stretcher.set_input_eof();
                self.stretcher.flush();
                if self.stretcher.emittable_frames() >= 1 {
                    self.stretcher.pop_output(out);
                    return true;
                }
                return false;
            }
            return false;
        }
    }
} // effective_sample_rate

#[cfg(test)]
#[path = "pitch_tests.rs"]
mod tests;

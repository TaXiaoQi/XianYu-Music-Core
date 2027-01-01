//! 无缝拼接：把「下一首」提前解码好，当前曲到 EOF 时直接接上，不打断输出。
//!
//! 与 AAudio 会话配合：整条 DSP 链与输出流保持存活，只有采样来源切换，
//! 所以听感连续（不插静音、不重启流）。采样率/声道与当前流不一致时无法拼接，
//! 由准备阶段用 [`can_splice`] 提前拒掉，退回普通切歌。
//!
//! 「下一首」经 [`NextSlot`] 交接：准备线程写入，预读线程里的本生产者取用，
//! 这样交接不需要动 `BufferedSource` 的命令通道。

use crate::error::CoreError;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::buffered_source::BlockProducer;

/// 已准备好的下一首：生产者 + 它的格式信息。
pub struct PreparedSource {
    pub producer: Box<dyn BlockProducer + Send>,
    pub sample_rate: u32,
    pub channels: u16,
    pub duration: Option<Duration>,
}

/// 交接槽：准备线程写入 `Some`，取消时写 `None`，生产者到 EOF 时取走。
pub type NextSlot = Arc<Mutex<Option<PreparedSource>>>;

pub fn new_next_slot() -> NextSlot {
    Arc::new(Mutex::new(None))
}

/// 拼接是否与当前流兼容：采样率与声道必须一致，否则只能普通切歌。
pub fn can_splice(current_rate: u32, current_channels: u16, next: &PreparedSource) -> bool {
    next.sample_rate == current_rate && next.channels == current_channels
}

/// 过渡状态：无缝拼接发生时通知上层（Dart 轮询到 `seq` 变化即知已切到下一首）。
pub struct TransitionState {
    /// 拼接次数。
    pub seq: AtomicU64,
    /// 拼接后新曲时长（毫秒），供进度条更新。
    pub duration_ms: AtomicU64,
}

impl TransitionState {
    pub fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            duration_ms: AtomicU64::new(0),
        }
    }
}

impl Default for TransitionState {
    fn default() -> Self {
        Self::new()
    }
}

/// 队列生产者：持有当前源 + 交接槽，EOF 时把槽里的下一首接上。
pub struct QueueProducer {
    cur: Box<dyn BlockProducer + Send>,
    slot: NextSlot,
    transition: Arc<TransitionState>,
    /// 当前源的格式（供准备阶段判断能否拼接）。
    sample_rate: u32,
    channels: u16,
    /// 当前源的时长（供上层查询；交叉淡入淡出靠它算尾段起点）。
    duration: Option<Duration>,
    /// 当前源已产出的帧数（判断是否进入尾段）。
    frames_emitted: u64,
    /// 交叉淡入淡出时长（毫秒，运行期可改）；0 = 只做无缝拼接（默认）。
    /// 用共享原子量是因为生产者活在预读线程里，音频线程只能通过句柄改它。
    crossfade_ms: Arc<AtomicU64>,
    /// 交叉进行中时持有的下一首（已从槽里取出，混完提升为当前源）。
    mixing: Option<PreparedSource>,
    /// 本次交叉的总帧数与已完成帧数。
    crossfade_total: u64,
    crossfade_done: u64,
    /// 混音时 A 一侧多出来的样本（两个源块长不等时留到下一轮，不能丢）。
    mix_carry: Vec<f32>,
}

impl QueueProducer {
    pub fn new(
        cur: Box<dyn BlockProducer + Send>,
        sample_rate: u32,
        channels: u16,
        duration: Option<Duration>,
        slot: NextSlot,
        transition: Arc<TransitionState>,
    ) -> Self {
        Self {
            cur,
            slot,
            transition,
            sample_rate,
            channels,
            duration,
            frames_emitted: 0,
            crossfade_ms: Arc::new(AtomicU64::new(0)),
            mixing: None,
            crossfade_total: 0,
            crossfade_done: 0,
            mix_carry: Vec::new(),
        }
    }

    /// 设置交叉淡入淡出时长（0 = 关闭，只做无缝拼接）。
    pub fn set_crossfade(&mut self, crossfade: Duration) {
        self.crossfade_ms
            .store(crossfade.as_millis() as u64, Ordering::Relaxed);
    }

    /// 交叉时长的共享句柄：音频线程收到运行期命令时直接写入，不用重启管线。
    pub fn crossfade_handle(&self) -> Arc<AtomicU64> {
        self.crossfade_ms.clone()
    }

    /// 交叉窗帧数（需要采样率与总时长已知）。
    fn tail_frames(&self) -> Option<u64> {
        let ms = self.crossfade_ms.load(Ordering::Relaxed);
        if ms == 0 {
            return None;
        }
        let total = self.duration?;
        let total_frames = (total.as_millis() as u64 * self.sample_rate as u64) / 1000;
        let tail = ((ms * self.sample_rate as u64) / 1000).max(1);
        if total_frames <= tail {
            // 太短的曲子不交叉（整体淡入淡出会很怪）
            return None;
        }
        if self.frames_emitted + tail < total_frames {
            return None;
        }
        Some(tail)
    }

    /// 进入尾段且槽里有下一首时，取出下一首开始交叉。
    fn start_crossfade_if_due(&mut self) {
        if self.mixing.is_some() {
            return;
        }
        let Some(tail) = self.tail_frames() else {
            return;
        };
        let prepared = match self.slot.lock() {
            Ok(mut g) => g.take(),
            Err(_) => None,
        };
        let Some(p) = prepared else { return };
        self.mixing = Some(p);
        self.crossfade_total = tail;
        self.crossfade_done = 0;
    }

    /// 交叉一步：A 尾段 × B 首段按等功率曲线混音；交叉完成时把 B 提升为当前源。
    ///
    /// 返回 None 表示本次不产出（A 先到 EOF：把 B 放回槽里交给拼接路径处理）。
    fn mix_step(&mut self, max_samples: usize) -> Option<Vec<f32>> {
        let ch = self.channels.max(1) as usize;
        let want = ((max_samples / ch).max(1)) * ch;
        // A：优先用掉上一轮多出来的样本（两源块长不等时不能丢）
        let a = if self.mix_carry.is_empty() {
            match self.cur.produce(want) {
                Some(a) if !a.is_empty() => a,
                _ => {
                    // A 比交叉窗更早结束：下一首此时已被交叉消费过一段，必须
                    // 归零回起点再放回槽里（失败则丢弃，绝不把半截源交回拼接路径）
                    self.recycle_mixing();
                    return None;
                }
            }
        } else {
            std::mem::take(&mut self.mix_carry)
        };
        // B 按 A 的样本数取（生产者契约不会超发），取少了就以短的为准
        let b = match self
            .mixing
            .as_mut()
            .and_then(|m| m.producer.produce(a.len()))
        {
            Some(b) if !b.is_empty() => b,
            // 下一首意外提前结束：放弃交叉，直接交出 A
            _ => {
                self.mixing = None;
                self.frames_emitted += (a.len() / ch) as u64;
                return Some(a);
            }
        };
        let n = (a.len() / ch).min(b.len() / ch);
        // A 多出来的尾巴留到下一轮，丢掉就是丢样本
        if a.len() > n * ch {
            self.mix_carry = a[n * ch..].to_vec();
        }
        let tail = self.crossfade_total.max(1) as f32;
        let mut out = Vec::with_capacity(n * ch);
        for f in 0..n {
            let t = ((self.crossfade_done + f as u64) as f32 / tail).clamp(0.0, 1.0);
            // 等功率律：cos²+sin²=1，两段音乐不成比例地互相淹没
            let ga = (t * std::f32::consts::FRAC_PI_2).cos();
            let gb = (t * std::f32::consts::FRAC_PI_2).sin();
            for c in 0..ch {
                out.push(a[f * ch + c] * ga + b[f * ch + c] * gb);
            }
        }
        self.frames_emitted += n as u64;
        self.crossfade_done += n as u64;
        if self.crossfade_done >= self.crossfade_total {
            // 交叉结束：B 提升为当前源并报一次过渡（Dart 靠它推进队列）
            if let Some(mixing) = self.mixing.take() {
                self.sample_rate = mixing.sample_rate;
                self.channels = mixing.channels;
                self.duration = mixing.duration;
                self.cur = mixing.producer;
                self.frames_emitted = 0;
                if let Some(d) = self.duration {
                    self.transition
                        .duration_ms
                        .store(d.as_millis() as u64, Ordering::Relaxed);
                }
                self.transition.seq.fetch_add(1, Ordering::Relaxed);
            }
            self.crossfade_total = 0;
            self.crossfade_done = 0;
            self.mix_carry.clear();
        }
        Some(out)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// 交接槽的共享句柄（准备线程写入用）。
    pub fn slot(&self) -> NextSlot {
        self.slot.clone()
    }

    /// 接上下一首，返回是否成功拼接。
    fn splice(&mut self) -> bool {
        let prepared = match self.slot.lock() {
            Ok(mut g) => g.take(),
            Err(_) => None,
        };
        match prepared {
            Some(p) => {
                self.sample_rate = p.sample_rate;
                self.channels = p.channels;
                self.duration = p.duration;
                self.cur = p.producer;
                // 帧计数必须跟着归零到新曲起点：否则「尾段判定」以为还在曲尾，
                // 一旦槽里又排了下一首，会立刻把它交叉混进来（新曲刚开头就被换掉）。
                self.frames_emitted = 0;
                self.mix_carry.clear();
                if let Some(d) = p.duration {
                    self.transition
                        .duration_ms
                        .store(d.as_millis() as u64, Ordering::Relaxed);
                }
                // 先写时长再 +1，读侧看到 seq 变化时时长已就位
                self.transition.seq.fetch_add(1, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    /// 中止进行中的交叉：已取出的下一首可能已被消费过开头若干帧，先归零
    /// 回起点才允许退回槽位；归零失败或槽位已被更新的预排占用时直接丢弃。
    fn recycle_mixing(&mut self) {
        self.crossfade_total = 0;
        self.crossfade_done = 0;
        self.mix_carry.clear();
        let Some(mut p) = self.mixing.take() else {
            return;
        };
        if p.producer.try_seek(Duration::ZERO).is_err() {
            return;
        }
        if let Ok(mut g) = self.slot.lock() {
            if g.is_none() {
                *g = Some(p);
            }
        }
    }
}

impl BlockProducer for QueueProducer {
    fn produce(&mut self, max_samples: usize) -> Option<Vec<f32>> {
        let ch = self.channels.max(1) as usize;
        loop {
            // 交叉淡入淡出进行中：先出混音块
            if self.mixing.is_some() {
                if let Some(block) = self.mix_step(max_samples) {
                    return Some(block);
                }
            }
            match self.cur.produce(max_samples) {
                // 内层可能返回空块（包装层丢静音时），继续取
                Some(b) if b.is_empty() => continue,
                Some(b) => {
                    self.frames_emitted += (b.len() / ch) as u64;
                    // 进入尾段就把下一首取出来，下一次调用开始混音
                    self.start_crossfade_if_due();
                    return Some(b);
                }
                None => {
                    // 当前曲到头：槽里有下一首就直接接上，同一调用内继续产出，
                    // 调用方看不到接缝（既不插静音也不停流）。
                    if !self.splice() {
                        return None;
                    }
                }
            }
        }
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), CoreError> {
        // 交叉途中 seek：用户跳走了，进行中的交叉没有意义——中止它；下一首
        // 已消耗过开头若干帧，必须归零回起点后才能退回槽位（否则之后拼接
        // 会从半截开始，丢开头）。归零失败/槽位有更新预排时直接丢弃。
        self.recycle_mixing();
        // 帧计数跟着跳到新位置：否则向后 seek 后尾段判定仍以为「快播完了」，
        // 会立刻又进入交叉。
        self.frames_emitted = (pos.as_millis() as u64 * self.sample_rate as u64) / 1000;
        self.cur.try_seek(pos)
    }
}

#[cfg(test)]
#[path = "queue_producer_tests.rs"]
mod tests;

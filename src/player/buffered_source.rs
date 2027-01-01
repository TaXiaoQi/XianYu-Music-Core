//! 预读取缓冲源：后台线程预解码，音频线程仅做 O(1) 通道读取。
//!
//! ## 解决的问题
//! 系统内存/CPU 占用波动大时，音频回调线程被 OS 调度抢占，若抢占时长超过
//! 输出缓冲即发生 underrun → 卡音破音。根因是线程抢占而非单样本 CPU 开销。
//!
//! ## 方案
//! 将解码（含网络流式 sleep、瞬时慢帧）与下游效果链处理移至独立后台线程，
//! 音频回调线程仅从有界通道读取已就绪样本。单次块读取耗时极短，即使被抢占
//! 数十毫秒，恢复后可瞬间补满输出缓冲。
//!
//! 本模块从桌面端抽取并剥离 rodio 依赖：不再要求内部源实现 `rodio::Source`，
//! 改为接收实现 [`BlockProducer`] 的样本块生成器（移动端解码器/缓冲播放引擎适配），
//! 对外暴露块级消费接口 [`BufferedSource::next_block`]。
//!
//! ## 关键设计
//! - **有界 `sync_channel` + `try_send`**：后台线程用非阻塞 `try_send` 推送样本块，
//!   通道满时短 sleep 重试，绝不长时间阻塞 → 始终能及时响应 seek 命令，无死锁。
//! - **块传输**：每块 1024 样本（~11.6ms @ 44100 立体声），减少通道原子操作开销。
//! - **seek 同步 rendezvous**：音频线程发 Seek 命令 → 后台线程 seek 内部源 + 回 ack
//!   → 音频线程排空陈旧样本。后台线程因 `try_send` 不阻塞，seek 必然及时响应。
//! - **Drop 信号**：Drop 时发 Stop 命令并丢弃句柄，后台线程检测到通道断开后退出。

use crate::error::CoreError;
use std::collections::VecDeque;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// 每个样本块的样本数。1024 样本 ≈ 11.6ms @ 44100Hz 立体声。
/// 较大块降低通道开销，较小块降低起播延迟与 seek 排空代价。
pub const BLOCK_SAMPLES: usize = 1024;

/// 有界通道容量（块数）。64 块 × 1024 样本 ≈ 744ms 缓冲 @ 44100 立体声，
/// 足以吸收数百毫秒的解码抖动 / 网络停顿 / 系统调度抢占。
const CHANNEL_BLOCKS: usize = 64usize;

/// 后台线程满载时的退避间隔。通道满/EOF 等命令时按此节奏轮询：
/// 4ms 让稳态唤醒频率从 2500 次/s 降到 250 次/s（鸿蒙低端机上
/// 400µs 自旋足以拖垮整机 UI 调度），seek/stop 响应仍 <5ms 无感知。
const BACKOFF: Duration = Duration::from_millis(4_u64);

#[cfg(test)]
const CONSUMER_WAIT_TIMEOUT: Duration = Duration::from_millis(500);
#[cfg(not(test))]
/// 消费者等块超时：recv_timeout 是「最长等待」，通道来块立即返回。
/// 20ms 上限只在真饥饿时生效——把超时静音块（4KB 分配+DSP+ring 锁）
/// 的频率从 2500 次/s 压到 50 次/s，避免分配器锁竞争拖累全局。
const CONSUMER_WAIT_TIMEOUT: Duration = Duration::from_millis(20_u64);

// Windows 线程优先级 FFI：提升生产者线程优先级，防止系统负载下被抢占导致
// 744ms 缓冲排空 → 静音卡顿。生产者只需略高于普通优先级即可在系统繁忙时
// 仍能及时填充缓冲（音频回调线程本身不受影响）。
#[cfg(windows)]
#[link(name = "kernel32")] // 链接系统库
extern "system" {
    // 外部函数
    fn GetCurrentThread() -> isize;
    fn SetThreadPriority(handle: isize, priority: i32) -> i32;
}
#[cfg(windows)]
const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;
/// 提升当前线程优先级到 ABOVE_NORMAL（仅 Windows，其他平台 no-op）。
#[cfg(windows)]
fn elevate_thread_priority() {
    // 提升线程优先级
    // SAFETY: GetCurrentThread 返回当前线程伪句柄（-2），SetThreadPriority 设置当前线程优先级。
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
}
#[cfg(not(windows))]
#[inline]
fn elevate_thread_priority() { /* 平台占位 */
}

/// 后台线程命令。
enum Command {
    // 生产者命令
    /// 跳转到指定位置
    Seek { pos: Duration, id: u64 },
    /// 停止并退出
    Stop,
}

/// seek 执行结果回执。
struct SeekAck {
    /// 对应的 Seek 请求序号（丢弃超时后迟到的旧回执）。
    id: u64,
    ok: bool,
}

/// 解码缓冲监控状态（由 BufferedSource 的消费/生产线程维护，播放线程只读）。
pub struct BufferedMonitor {
    /// 缓冲饥饿：消费线程取不到样本块（网络/磁盘 I/O 未跟上）。
    pub starved: AtomicBool,
    /// 缓冲已补充：生产线程最近一个轮询周期成功推送了数据块。
    /// 播放线程用 swap(false) 读取后清除，避免「暂停后消费线程不再读取导致饥饿标志滞留」。
    pub produced: AtomicBool,
}

impl BufferedMonitor {
    pub fn new() -> Self {
        Self {
            starved: AtomicBool::new(false),
            produced: AtomicBool::new(false),
        }
    }
}

impl Default for BufferedMonitor {
    fn default() -> Self {
        Self::new()
    }
}

/// 样本块生产者：被后台预读取线程反复调用以填充缓冲。
///
/// 移动端解码器/缓冲播放源实现此性状即可接入预读取机制，无需 rodio 依赖。
pub trait BlockProducer {
    /// 产出最多 `max_samples` 个交错 PCM 样本；返回 `None` 表示已到 EOF。
    fn produce(&mut self, max_samples: usize) -> Option<Vec<f32>>;
    /// 跳转到指定播放位置。返回 `Ok(())` 表示成功。
    fn try_seek(&mut self, pos: Duration) -> Result<(), CoreError>;
}

/// 装箱句柄本身也是块生产者：预拼接载荷经命令通道交接后直接套包装层
/// （桌面端把 Box<dyn BlockProducer> 再交给 SkipDuration / 包装源时需要）。
impl BlockProducer for Box<dyn BlockProducer + Send> {
    fn produce(&mut self, max_samples: usize) -> Option<Vec<f32>> {
        (**self).produce(max_samples)
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), CoreError> {
        (**self).try_seek(pos)
    }
}

/// 预读取缓冲源。
///
/// 构造时把 `producer` 移入后台线程，音频线程通过 [`next_block`](Self::next_block)
/// 从有界通道读取样本块。`sample_rate` / `channels` / `total_duration` 在构造时捕获。
pub struct BufferedSource<P> {
    sample_rx: Receiver<Vec<f32>>,
    cmd_tx: SyncSender<Command>,
    ack_rx: Receiver<SeekAck>,
    /// 停止标志：Drop 或外部会话取消时置位，生产者循环与流缓存读取都可感知。
    stop_flag: Arc<AtomicBool>,
    /// 递增的 seek 请求序号。
    seek_seq: u64,
    sample_rate: u32,
    channels: u16,
    total_duration: Option<Duration>,
    /// 当前正在消费的样本块（交错 f32）。
    current_block: VecDeque<f32>,
    /// 内部源是否已耗尽（EOF）且缓冲排空。
    exhausted: bool,
    /// 可选：缓冲监控。消费线程置 `starved`（饥饿），生产线程置 `produced`（已补充）。
    monitor: Option<Arc<BufferedMonitor>>,
    /// 后台线程句柄（Drop 时 take + join）。
    thread_handle: Option<thread::JoinHandle<()>>,
    _marker: PhantomData<P>,
}

impl<P> BufferedSource<P>
where
    P: BlockProducer + Send + 'static,
{
    /// 更新缓冲监控的饥饿（或补充）标志（可空：无外部观察者时 no-op）。
    #[inline]
    fn set_starvation(&self, value: bool) {
        if let Some(monitor) = &self.monitor {
            monitor.starved.store(value, Ordering::Relaxed);
        }
    }

    /// 构造并启动后台预读取线程。
    pub fn new(
        producer: P,
        sample_rate: u32,
        channels: u16,
        total_duration: Option<Duration>,
    ) -> Self {
        Self::new_tracked(producer, sample_rate, channels, total_duration, None)
    }

    /// 构造并启动后台预读取线程，可选项 `monitor` 同步缓冲饥饿/补充状态。
    pub fn new_tracked(
        producer: P,
        sample_rate: u32,
        channels: u16,
        total_duration: Option<Duration>,
        monitor: Option<Arc<BufferedMonitor>>,
    ) -> Self {
        Self::new_tracked_with_abort(
            producer,
            sample_rate,
            channels,
            total_duration,
            monitor,
            Arc::new(AtomicBool::new(false)),
        )
    }

    /// 同 [`Self::new_tracked`]，但复用外部会话的取消标志作为停止信号：
    /// 控制面置位后生产者循环/阻塞读取立即退出，不必等 Drop 或命令通道。
    pub fn new_tracked_with_abort(
        producer: P,
        sample_rate: u32,
        channels: u16,
        total_duration: Option<Duration>,
        monitor: Option<Arc<BufferedMonitor>>,
        abort: Arc<AtomicBool>,
    ) -> Self {
        // 命令通道：音频线程 → 后台线程。容量 16 容纳突发 seek。
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<Command>(16);
        // 样本块通道：后台线程 → 音频线程。有界，提供背压。
        let (sample_tx, sample_rx) = mpsc::sync_channel::<Vec<f32>>(CHANNEL_BLOCKS);
        // seek 回执通道：后台线程 → 音频线程。有界 + try_send 回执，生产者绝不因回执阻塞。
        let (ack_tx, ack_rx) = mpsc::sync_channel::<SeekAck>(16);

        // 停止标志：Drop / 会话取消时置位，后台线程在退避 sleep 与阻塞读取中都能及时退出。
        let stop_flag = abort;
        let stop_flag_clone = stop_flag.clone();
        let monitor_clone = monitor.clone();

        let thread_handle = thread::Builder::new()
            .name("xy-buffered-source".to_string())
            .spawn(move || {
                crate::player::stream_cache::set_thread_reader_abort(stop_flag_clone.clone());
                // panic 捕获：生产者静默死亡会被音频侧当成自然 EOF，先留痕
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    producer_loop(
                        producer,
                        cmd_rx,
                        sample_tx,
                        ack_tx,
                        stop_flag_clone,
                        monitor_clone,
                    )
                }));
                if res.is_err() {
                    PRODUCER_PANICKED.store(true, Ordering::Relaxed);
                }
            })
            .ok();

        let mut source = Self {
            sample_rx,
            cmd_tx,
            ack_rx,
            stop_flag,
            seek_seq: 0,
            sample_rate,
            channels,
            total_duration,
            current_block: VecDeque::with_capacity(BLOCK_SAMPLES),
            exhausted: false,
            monitor,
            thread_handle,
            _marker: PhantomData,
        };
        // 预填充首个样本块，消除启动竞态（构造在音频线程外执行，短暂阻塞可接受）。
        source.prefill_one_block();
        source
    }

    /// 阻塞等待首个样本块填入 current_block（构造与 seek 后调用）。
    /// - 收到块：填入 current_block，next_block() 立即有真实样本。
    /// - Disconnected：后台线程已退出（空源或 Drop），标记 exhausted。
    /// - 超时：保留空 current_block，next_block() 用静音兜底（罕见，仅极端慢启动）。
    fn prefill_one_block(&mut self) {
        const PREFILL_TIMEOUT: Duration = Duration::from_millis(500);
        let deadline = Instant::now() + PREFILL_TIMEOUT;
        loop {
            if self.stop_flag.load(Ordering::Relaxed) {
                return;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                // 超时保留空 current_block，next_block() 会用静音兜底
                return;
            }
            match self
                .sample_rx
                .recv_timeout(remaining.min(Duration::from_millis(25)))
            {
                Ok(block) => {
                    self.set_starvation(false);
                    if block.is_empty() {
                        self.exhausted = true;
                    } else {
                        self.current_block = block.into_iter().collect();
                    }
                    return;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    // 后台线程已退出（空源）→ 标记耗尽
                    self.exhausted = true;
                    return;
                }
            }
        }
    }

    /// 采样率。
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// 声道数。
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// 总时长（未知时为 `None`）。
    pub fn total_duration(&self) -> Option<Duration> {
        self.total_duration
    }

    /// 块级消费接口：取回下一个样本块（交错 f32，最多 [`BLOCK_SAMPLES`] 样本）。
    ///
    /// - 返回 `Some(block)`：有真实样本。
    /// - 返回 `None`：流已耗尽（EOF）。
    /// - 通道短暂为空时返回静音块兜底避免 underrun，同时置饥饿标志供看门狗降级。
    pub fn next_block(&mut self) -> Option<Vec<f32>> {
        if self.exhausted {
            return None;
        }

        // 1. 当前块还有剩余样本，直接返回
        if !self.current_block.is_empty() {
            let out: Vec<f32> = self.current_block.drain(..).collect();
            return Some(out);
        }

        // 2. 当前块耗尽，从通道拉取下一块
        match self.sample_rx.recv_timeout(CONSUMER_WAIT_TIMEOUT) {
            Ok(block) => {
                self.set_starvation(false);
                if block.is_empty() {
                    // 空块视为 EOF 信号
                    self.exhausted = true;
                    None
                } else {
                    Some(block)
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // 通道暂时空：后台线程正在生产或被抢占。返回静音块避免 underrun 爆音，
                // 同时置饥饿标志：看门狗据此自动暂停/恢复，避免长时间无声。
                self.set_starvation(true);
                Some(vec![0.0; BLOCK_SAMPLES])
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                // 后台线程退出（EOF 或 Drop）→ 流结束。
                self.exhausted = true;
                self.set_starvation(false);
                None
            }
        }
    }

    /// 块级 seek：同步 rendezvous（发命令 → 等后台完成 → 排空陈旧样本 → 预填充首块）。
    pub fn try_seek(&mut self, pos: Duration) -> Result<(), CoreError> {
        if self.stop_flag.load(Ordering::Relaxed) {
            return Err(CoreError::from("BufferedSource 已停止".to_string()));
        }
        self.seek_seq = self.seek_seq.wrapping_add(1).max(1);
        let id = self.seek_seq;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut cmd = Command::Seek { pos, id };
        // 非阻塞发送：命令通道满时带截止时间等待，同时感知停止标志
        loop {
            match self.cmd_tx.try_send(cmd) {
                Ok(()) => break,
                Err(TrySendError::Full(c)) => {
                    cmd = c;
                    if self.stop_flag.load(Ordering::Relaxed) {
                        return Err(CoreError::from("BufferedSource 已停止".to_string()));
                    }
                    if Instant::now() >= deadline {
                        return Err(CoreError::from("发送 seek 命令超时(2s)".to_string()));
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                Err(TrySendError::Disconnected(_)) => {
                    return Err(CoreError::from("BufferedSource 后台线程已退出".to_string()));
                }
            }
        }
        // 等待与本次 id 匹配的回执（超时 seek 的迟到旧回执按 id 丢弃）
        let ok = loop {
            if self.stop_flag.load(Ordering::Relaxed) {
                return Err(CoreError::from("生产者 seek 已取消".to_string()));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(CoreError::from("生产者 seek 超时(2s)".to_string()));
            }
            match self
                .ack_rx
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(ack) if ack.id == id => break ack.ok,
                Ok(_) => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(CoreError::from("BufferedSource 后台线程已退出".to_string()));
                }
            }
        };
        if !ok {
            return Err(match take_last_seek_error() {
                Some(e) => CoreError::from(format!("生产者 seek 失败: {e}")),
                None => CoreError::from("生产者 seek 失败".to_string()),
            });
        }

        // 排空通道中 seek 前的陈旧样本块
        while self.sample_rx.try_recv().is_ok() {}
        self.current_block.clear();
        self.exhausted = false;
        // 预填充 seek 后首个样本块，消除 seek 后短暂静音
        self.prefill_one_block();
        Ok(())
    }

    /// 排空通道中未消费的样本块（seek 超时/失败路径用：生产者稍后补新位置的
    /// 块，不排空会先回放 seek 前位置的样本）。
    pub fn drain_stale(&mut self) {
        while self.sample_rx.try_recv().is_ok() {}
        self.current_block.clear();
    }
}

/// 生产者线程 panic 标志：线程静默死亡会让音频侧把 panic 误判成自然 EOF，
/// 这里置位后由播放引擎在 EOF 退出时读走，并入死亡消息保留真实死因。
static PRODUCER_PANICKED: AtomicBool = AtomicBool::new(false);

/// 生产者侧最近一次 seek 失败的具体原因（ack 只传 Ok/Failed，错误文本在
/// 这里留存，供播放引擎并入 seek 诊断/死亡消息，定位 symphonia 层失败原因）。
static LAST_SEEK_ERROR: std::sync::OnceLock<std::sync::Mutex<Option<String>>> =
    std::sync::OnceLock::new();

fn record_seek_error(err: &str) {
    let slot = LAST_SEEK_ERROR.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(err.to_string());
    }
}

/// 读取并清除最近一次生产者 seek 失败原因。
pub fn take_last_seek_error() -> Option<String> {
    let slot = LAST_SEEK_ERROR.get_or_init(|| std::sync::Mutex::new(None));
    slot.lock().ok().and_then(|mut g| g.take())
}

/// 读取并清除生产者 panic 标志。
pub fn take_producer_panicked() -> bool {
    PRODUCER_PANICKED.swap(false, Ordering::Relaxed)
}

/// 后台生产者循环：持续从 producer 读取样本块并推入通道，响应 seek/stop 命令。
fn producer_loop<P: BlockProducer + Send>(
    mut producer: P,
    cmd_rx: Receiver<Command>,
    sample_tx: SyncSender<Vec<f32>>,
    ack_tx: SyncSender<SeekAck>,
    stop_flag: Arc<AtomicBool>,
    monitor: Option<Arc<BufferedMonitor>>,
) {
    // 提升生产者线程优先级（Windows: ABOVE_NORMAL），防止系统负载下被抢占导致缓冲排空。
    elevate_thread_priority();

    let mut eof = false;
    let handle_seek = |producer: &mut P, pos: Duration, id: u64| {
        if stop_flag.load(Ordering::Relaxed) {
            return;
        }
        let ok = match producer.try_seek(pos) {
            Ok(()) => true,
            Err(e) => {
                record_seek_error(&e);
                false
            }
        };
        // 回执非阻塞：消费者超时丢弃或回执通道满都不会卡住生产者
        let _ = ack_tx.try_send(SeekAck { id, ok });
    };

    loop {
        // 1. 检查停止标志（Drop 触发，退避 sleep 中也能及时退出）
        if stop_flag.load(Ordering::Relaxed) {
            return;
        }

        // 2. 非阻塞检查命令（Stop 优先；多个 Seek 合并取最新一条）
        match drain_commands(&cmd_rx) {
            CommandBatch::Stop => return,
            CommandBatch::Seek(pos, id) => {
                handle_seek(&mut producer, pos, id);
                // seek 后重置 EOF，恢复生产
                eof = false;
                continue;
            }
            CommandBatch::None => {}
        }

        // 3. EOF 后只等命令（不生产）
        if eof {
            match cmd_rx.recv_timeout(BACKOFF) {
                Ok(Command::Stop) => return,
                Ok(Command::Seek { pos, id }) => {
                    handle_seek(&mut producer, pos, id);
                    eof = false;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if stop_flag.load(Ordering::Relaxed) {
                        return;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            continue;
        }

        // 4. 生产一个样本块
        let block = match producer.produce(BLOCK_SAMPLES) {
            Some(b) => b,
            None => {
                // EOF：主动 drop sample_tx 让音频侧感知 Disconnected
                return;
            }
        };

        // 5. 推送块（非阻塞 try_send，满则短退避重试，期间可响应命令）
        if !block.is_empty() {
            let mut block = block;
            loop {
                if stop_flag.load(Ordering::Relaxed) {
                    return;
                }
                // 命令优先：seek 期间不应继续推旧样本
                match cmd_rx.try_recv() {
                    Ok(Command::Stop) => return,
                    Ok(Command::Seek { pos, id }) => {
                        handle_seek(&mut producer, pos, id);
                        eof = false;
                        // 丢弃当前块（seek 前的陈旧数据）
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }

                match sample_tx.try_send(block) {
                    Ok(()) => {
                        // 成功推送数据块 → 通知播放线程缓冲已补充（看门狗据此判断可恢复）
                        if let Some(monitor) = &monitor {
                            monitor.produced.store(true, Ordering::Relaxed);
                        }
                        break;
                    }
                    Err(mpsc::TrySendError::Full(b)) => {
                        block = b;
                        thread::sleep(BACKOFF);
                    }
                    Err(mpsc::TrySendError::Disconnected(_)) => return,
                }
            }
        }

        // EOF 且无剩余数据：退出（音频侧通过通道断开感知 EOF）
        if eof {
            return;
        }
    }
}

impl<P> Drop for BufferedSource<P> {
    fn drop(&mut self) {
        // 先置停止标志：生产者循环、阻塞读与 seek 等待都能立即感知并退出。
        self.stop_flag.store(true, Ordering::SeqCst);
        // 再补一条 Stop 命令（通道可能满，尽力而为）
        let _ = self.cmd_tx.try_send(Command::Stop);
        // 有界等待线程退出，超时 detach，绝不在 Drop 里无界 join。
        if let Some(handle) = self.thread_handle.take() {
            let deadline = Instant::now() + Duration::from_millis(300);
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(2));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

/// 批量非阻塞收命令的结果：Stop 优先，多个 Seek 只保留最新一条。
enum CommandBatch {
    None,
    Stop,
    Seek(Duration, u64),
}

fn drain_commands(rx: &Receiver<Command>) -> CommandBatch {
    let mut latest: Option<(Duration, u64)> = None;
    for _ in 0..64 {
        match rx.try_recv() {
            Ok(Command::Stop) => return CommandBatch::Stop,
            Ok(Command::Seek { pos, id }) => latest = Some((pos, id)),
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => return CommandBatch::Stop,
        }
    }
    match latest {
        Some((pos, id)) => CommandBatch::Seek(pos, id),
        None => CommandBatch::None,
    }
}

#[cfg(test)]
#[path = "buffered_source_tests.rs"]
mod tests;

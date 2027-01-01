//! 播放控制面公共工具：有界等待/回收、锁容错与命令批处理（三端输出后端复用）。

use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// 取锁但不容忍毒化：持锁闭包 panic 不应让整个控制面永久不可用。
pub fn lock_unpoison<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 有界等待工作线程结束：超时则放弃等待并 detach 句柄（句柄 drop 即 detach），
/// 绝不在控制面做无界 `join`。返回是否在期限内完成回收。
pub fn join_handle_bounded(handle: JoinHandle<()>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while !handle.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    if handle.is_finished() {
        let _ = handle.join();
        true
    } else {
        // 未结束：此处离开作用域 drop handle = detach，线程在取消标志生效后自行退出。
        false
    }
}

/// 一批非阻塞读取到的命令。
pub enum CommandBatch<T> {
    /// 通道断开或批内出现停止命令：调用方应立即停止工作线程。
    Stop,
    /// 待顺序执行的命令（批内至多一条 Seek，且是最新的一条）。
    Commands(Vec<T>),
}

/// 批量非阻塞取命令：
/// - 遇到停止命令/通道断开立即返回 [`CommandBatch::Stop`]；
/// - 批内多条 Seek 只保留最后一条（连续拖动进度不应排队多次 2s seek 饿死 Stop）；
/// - 其余命令保持原有相对顺序。最多取 `max` 条。
pub fn drain_command_batch<T>(
    rx: &Receiver<T>,
    max: usize,
    is_stop: impl Fn(&T) -> bool,
    is_seek: impl Fn(&T) -> bool,
) -> CommandBatch<T> {
    let mut cmds: Vec<T> = Vec::new();
    for _ in 0..max {
        match rx.try_recv() {
            Ok(cmd) => {
                let stop = is_stop(&cmd);
                cmds.push(cmd);
                if stop {
                    return CommandBatch::Stop;
                }
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => return CommandBatch::Stop,
        }
    }
    if let Some(keep) = cmds.iter().rposition(|c| is_seek(c)) {
        let mut idx = 0usize;
        cmds.retain(|c| {
            let drop_it = is_seek(c) && idx != keep;
            idx += 1;
            !drop_it
        });
    }
    CommandBatch::Commands(cmds)
}

#[cfg(test)]
#[path = "control_util_tests.rs"]
mod tests;

//! 登录限频与退避（对齐 Mobile HttpLoginGate）。

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use super::common::{lerr, LResult};

const MIN_INTERVAL_MS: i64 = 30 * 1000;
const MAX_BACKOFF_MS: i64 = 10 * 60 * 1000;

pub(super) fn wait_ms_from(failures: u32, elapsed_ms: i64) -> i64 {
    // 首次失败不退避（手滑输错只等最小间隔）；从第二次失败开始翻倍，封顶 10 分钟。
    let shift = if failures <= 1 {
        0
    } else {
        (failures - 1).min(4)
    };
    let backoff = MIN_INTERVAL_MS
        .saturating_mul(1i64 << shift)
        .min(MAX_BACKOFF_MS);
    let remain = backoff - elapsed_ms;
    if remain > 0 {
        remain
    } else {
        0
    }
}

#[derive(Default)]
struct GateState {
    last_attempt: Option<Instant>,
    failures: u32,
}

fn gate_map() -> &'static Mutex<HashMap<String, GateState>> {
    static GATE: OnceLock<Mutex<HashMap<String, GateState>>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn gate_lock() -> MutexGuard<'static, HashMap<String, GateState>> {
    gate_map()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) fn gate_ensure_allowed(provider: &str) -> LResult<()> {
    let guard = gate_lock();
    if let Some(state) = guard.get(provider) {
        if let Some(last) = state.last_attempt {
            let elapsed = i64::try_from(last.elapsed().as_millis()).unwrap_or(i64::MAX);
            let wait = wait_ms_from(state.failures, elapsed);
            if wait > 0 {
                return Err(lerr(format!(
                    "操作过于频繁，请 {} 秒后再试",
                    wait / 1000 + 1
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn gate_record_attempt(provider: &str) {
    gate_lock()
        .entry(provider.to_string())
        .or_default()
        .last_attempt = Some(Instant::now());
}

pub(super) fn gate_record_failure(provider: &str) {
    gate_lock()
        .entry(provider.to_string())
        .or_default()
        .failures += 1;
}

pub(super) fn gate_record_success(provider: &str) {
    gate_lock().remove(provider);
}

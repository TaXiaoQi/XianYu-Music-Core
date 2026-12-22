//! 30 天全功能试用状态计算（纯逻辑，不涉及存储/网络）。
//!
//! 宿主侧存储建议：
//! - 用系统安全存储保存 `trial_start_ms` / `max_seen_ms` / 匿名 `device_id`；
//! - 登录或联网时调用服务端 `trial_status`（body: `{ "device_hash": "<sha256(device_id)>" }`），
//!   把本地与服务端状态合并后再计算：
//!   - `trial_start_ms` 取两者中**最早**值（防卸载重装重置试用）；
//!   - `max_seen_ms` 取两者中**最大**值（防系统时钟回拨）；
//! - 在线时用服务端 `server_time_ms` 校准；离线时依赖本地 `max_seen_ms`。
//!
//! 注意：客户端源码公开，本地状态与计时都可被改包绕过；该模块只防普通用户的
//! 重装/改时间，不构成安全边界。真正的付费权益应通过商店验单 + 服务端权益校验。

pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;
pub const TRIAL_DAYS: i64 = 30;
pub const TRIAL_DURATION_MS: i64 = TRIAL_DAYS * DAY_MS;
/// 允许的时钟回拨容差（NTP 校准等正常抖动）
pub const CLOCK_ROLLBACK_TOLERANCE_MS: i64 = 5 * 60 * 1000;

/// 一次试用判定的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrialState {
    pub trial_start_ms: i64,
    /// 历史见过的最大时间（用于防回拨）
    pub max_seen_ms: i64,
    /// 判定实际采用的时间（`now.max(max_seen_ms)`）
    pub effective_now_ms: i64,
    pub expires_at_ms: i64,
    pub remaining_ms: i64,
    pub expired: bool,
    pub clock_rollback_suspected: bool,
}

impl TrialState {
    /// 剩余天数（向上取整；已过期返回 0）
    pub fn remaining_days(&self) -> i64 {
        if self.expired || self.remaining_ms <= 0 {
            0
        } else {
            (self.remaining_ms + DAY_MS - 1) / DAY_MS
        }
    }
}

/// 计算试用状态：不信任回拨后的当前时间，取 `now` 与 `max_seen_ms` 的较大值。
pub fn evaluate_trial(trial_start_ms: i64, max_seen_ms: i64, now_ms: i64) -> TrialState {
    let max_seen_ms = max_seen_ms.max(trial_start_ms);
    let clock_rollback_suspected = now_ms.saturating_add(CLOCK_ROLLBACK_TOLERANCE_MS) < max_seen_ms;
    let effective_now_ms = now_ms.max(max_seen_ms);
    let expires_at_ms = trial_start_ms.saturating_add(TRIAL_DURATION_MS);
    let expired = effective_now_ms >= expires_at_ms;
    let remaining_ms = if expired {
        0
    } else {
        expires_at_ms - effective_now_ms
    };
    TrialState {
        trial_start_ms,
        max_seen_ms,
        effective_now_ms,
        expires_at_ms,
        remaining_ms,
        expired,
        clock_rollback_suspected,
    }
}

/// 合并本地与服务端状态：开始时间取最早、最大时间取最大。
///
/// 任一侧为 `None` 时返回另一侧；两侧都无返回 `None`。
pub fn merge_trial_state(
    local: Option<(i64, i64)>,
    server: Option<(i64, i64)>,
) -> Option<(i64, i64)> {
    match (local, server) {
        (Some((ls, lm)), Some((ss, sm))) => Some((ls.min(ss), lm.max(sm))),
        (Some(v), None) => Some(v),
        (None, Some(v)) => Some(v),
        (None, None) => None,
    }
}

/// 校验服务端/本地状态的基本合法性（时间戳必须为正，且 start <= max_seen）。
pub fn is_valid_trial_state(trial_start_ms: i64, max_seen_ms: i64) -> bool {
    trial_start_ms > 0 && max_seen_ms >= trial_start_ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_trial_has_30_days() {
        let start = 1_700_000_000_000;
        let state = evaluate_trial(start, start, start);
        assert!(!state.expired);
        assert_eq!(state.remaining_days(), TRIAL_DAYS);
        assert!(!state.clock_rollback_suspected);
        assert_eq!(state.expires_at_ms, start + TRIAL_DURATION_MS);
    }

    #[test]
    fn expires_exactly_at_30_days() {
        let start = 1_700_000_000_000;
        let before = evaluate_trial(start, start, start + TRIAL_DURATION_MS - 1);
        assert!(!before.expired);
        assert_eq!(before.remaining_days(), 1);
        let at = evaluate_trial(start, start, start + TRIAL_DURATION_MS);
        assert!(at.expired);
        assert_eq!(at.remaining_days(), 0);
    }

    #[test]
    fn clock_rollback_does_not_extend_trial() {
        let start = 1_700_000_000_000;
        let max_seen = start + 10 * DAY_MS;
        // 用户把时钟回拨到第 2 天
        let state = evaluate_trial(start, max_seen, start + 2 * DAY_MS);
        assert!(state.clock_rollback_suspected);
        assert_eq!(state.effective_now_ms, max_seen);
        assert_eq!(state.remaining_days(), 20);
    }

    #[test]
    fn small_clock_skew_is_not_rollback() {
        let start = 1_700_000_000_000;
        let max_seen = start + DAY_MS;
        let state = evaluate_trial(start, max_seen, max_seen - 60_000);
        assert!(!state.clock_rollback_suspected);
        assert_eq!(state.effective_now_ms, max_seen);
    }

    #[test]
    fn merge_takes_earliest_start_and_latest_seen() {
        let merged = merge_trial_state(Some((1_000, 5_000)), Some((900, 4_000)));
        assert_eq!(merged, Some((900, 5_000)));
        assert_eq!(merge_trial_state(Some((1, 2)), None), Some((1, 2)));
        assert_eq!(merge_trial_state(None, Some((1, 2))), Some((1, 2)));
        assert_eq!(merge_trial_state(None, None), None);
    }

    #[test]
    fn invalid_state_is_rejected() {
        assert!(is_valid_trial_state(1, 1));
        assert!(!is_valid_trial_state(0, 0));
        assert!(!is_valid_trial_state(2, 1));
    }
}

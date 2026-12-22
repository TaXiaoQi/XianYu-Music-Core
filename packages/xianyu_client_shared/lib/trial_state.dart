/// 30 天全功能试用 + 一次性买断（不分 Pro）的纯状态计算。
///
/// 与 Core Rust `xianyu_core::trial` 保持同一语义；存储与网络同步由各端
/// `TrialService` 负责。
class TrialState {
  const TrialState({
    required this.trialStartMs,
    required this.maxSeenMs,
    required this.effectiveNowMs,
    required this.expiresAtMs,
    required this.remainingMs,
    required this.expired,
    required this.clockRollbackSuspected,
    required this.unlocked,
    required this.allPlatform,
  });

  final int trialStartMs;
  final int maxSeenMs;
  final int effectiveNowMs;
  final int expiresAtMs;
  final int remainingMs;
  final bool expired;
  final bool clockRollbackSuspected;
  final bool unlocked;
  final bool allPlatform;

  int get remainingDays {
    if (unlocked || expired || remainingMs <= 0) return 0;
    return (remainingMs + kTrialDayMs - 1) ~/ kTrialDayMs;
  }

  /// 是否允许继续使用客户端：已买断/赞助，或仍在 30 天试用期内。
  bool get usable => unlocked || !expired;
}

const int kTrialDayMs = 24 * 60 * 60 * 1000;
const int kTrialDays = 30;
const int kTrialDurationMs = kTrialDays * kTrialDayMs;
const int kTrialClockRollbackToleranceMs = 5 * 60 * 1000;

TrialState evaluateTrialState({
  required int trialStartMs,
  required int maxSeenMs,
  required int nowMs,
  bool unlocked = false,
  bool allPlatform = false,
}) {
  final safeMaxSeen = maxSeenMs > trialStartMs ? maxSeenMs : trialStartMs;
  final rollback = nowMs + kTrialClockRollbackToleranceMs < safeMaxSeen;
  final effectiveNow = nowMs > safeMaxSeen ? nowMs : safeMaxSeen;
  final expiresAt = trialStartMs + kTrialDurationMs;
  final expired = effectiveNow >= expiresAt;
  final remaining = expired ? 0 : expiresAt - effectiveNow;
  return TrialState(
    trialStartMs: trialStartMs,
    maxSeenMs: safeMaxSeen,
    effectiveNowMs: effectiveNow,
    expiresAtMs: expiresAt,
    remainingMs: remaining,
    expired: expired,
    clockRollbackSuspected: rollback,
    unlocked: unlocked,
    allPlatform: allPlatform,
  );
}

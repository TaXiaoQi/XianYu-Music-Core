// failure_ledger.rs - 插件失败熔断/负缓存决策单点（分类 + TTL 表 + 失败账本）。
//
// 三端口径归纳（以现有实现为准，桌面口径为 TTL 基准）：
// - 分类规则：复用 error_patterns 正则表。判定顺序 Deterministic →
//   Capability → Auth → Transient。Deterministic/Capability 先于 Auth，
//   与三端实现一致（桌面 pluginSandboxManager.markAuthFailure 先查
//   isCapabilityError；「卡密不支持该平台或音质」同时命中鉴权词与能力型，
//   按能力型处理，不计入鉴权熔断）。
// - TTL 口径（三端原值）：
//   | 类别          | 桌面                          | Mobile                        | Watch                |
//   | Deterministic | 60s（lxPluginEngineRequest）  | 60s（auth_ban.dart :94）      | 60s（:931）          |
//   | Capability    | 60s（同上）                   | 60s（auth_ban.dart :99）      | 60s（:935）          |
//   | Auth          | 30s 基数，第 5 次连续失败起逐级翻倍，上限 300s（pluginSandboxManager AUTH_BAN_*） | 同 30s/5/上限 300s | 同 30s/5/上限 300s |
//   | Transient     | 无                            | 30s 临时 / 600s 持久（player_provider :1937） | 无 |
//
// 行为变化点（统一口径引入）：
// 1. Auth 上限 300s → 600s：Mobile 源级持久失败档（10min）映射为 Auth 类
//    递增上限。低 streak（<13 次连续失败）下与原三端口径完全一致；仅极高
//    streak 时熔断时长上限从 5min 延长到 10min。
// 2. Transient 类为新增分类（Mobile player_provider 临时故障语义），桌面/
//    Watch 原无此分类；消费方按需启用（ban_ttl 30s 固定档）。
//
// 桌面 TS 无法直接调 Rust 纯函数：本模块的「分类正则表 + TTL 表」由
// tests/core_fixtures.rs 生成 failure_ledger_policy.json，桌面消费该 fixture；
// Mobile/Watch 分类正则已走 frb 常量取表（error_patterns），TTL 由 Dart 端
// 防漂移测试锁定与本 fixture 一致。

use super::error_patterns;
use std::collections::HashMap;

/// 失败分类。Transient 为兜底类：超时/限流等可自愈错误（Mobile
/// player_provider._temporarySourceFailurePattern 语义），不在此精确枚举，
/// 未命中前三类的失败默认归入 Transient。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FailureClass {
    /// 封 IP / 插件实例缺失等重试注定同样失败（Watch :866 语义）。
    Deterministic,
    /// 平台/档位级能力缺失（卡密不支持该平台或音质）。
    Capability,
    /// 鉴权失效（API 密钥/卡密/401/403/playauth）。
    Auth,
    /// 临时性故障（超时/限流/人机验证等可自愈错误；兜底类）。
    Transient,
}

impl FailureClass {
    pub fn as_str(self) -> &'static str {
        match self {
            FailureClass::Deterministic => "deterministic",
            FailureClass::Capability => "capability",
            FailureClass::Auth => "auth",
            FailureClass::Transient => "transient",
        }
    }
}

/// 失败分类（判定顺序与三端宿主一致：能力型先于鉴权，确定性最先）。
pub fn classify_failure(message: &str) -> FailureClass {
    if error_patterns::is_deterministic_failure(message) {
        return FailureClass::Deterministic;
    }
    if error_patterns::is_capability(message) {
        return FailureClass::Capability;
    }
    if error_patterns::is_auth_failure(message) {
        return FailureClass::Auth;
    }
    FailureClass::Transient
}

/// Auth 熔断起始阈值（三端一致：连续失败第 5 次起熔断）。
pub const AUTH_BAN_THRESHOLD: u32 = 5;
/// Auth TTL 基数（秒，三端一致）。
pub const AUTH_BAN_TTL_BASE_SECS: u64 = 30;
/// Auth 逐级翻倍档位数上限（streak-5 最多左移 8 位，三端一致）。
const AUTH_BAN_MAX_DOUBLINGS: u32 = 8;
/// Auth TTL 上限（秒）。统一口径：600s（Mobile 源级持久失败档 10min 映射；
/// 三端原值 300s，低 streak 下行为不变，见模块注释行为变化点 1）。
pub const AUTH_BAN_TTL_MAX_SECS: u64 = 600;
/// Deterministic / Capability 负缓存 TTL（秒，三端一致 60s）。
pub const DETERMINISTIC_BAN_TTL_SECS: u64 = 60;
pub const CAPABILITY_BAN_TTL_SECS: u64 = 60;
/// Transient 临时故障 TTL（秒，Mobile player_provider 临时档）。
pub const TRANSIENT_BAN_TTL_SECS: u64 = 30;

/// 同一类别第 `consecutive_failures` 次连续失败后应熔断的秒数。
/// 返回 0 表示尚未达到熔断条件（仅 Auth streak < 5 时出现），调用方只记账
/// 不熔断。非 Auth 类按固定档；Auth 从第 5 次起 30s 逐级翻倍至 600s 封顶。
pub fn ban_ttl(class: FailureClass, consecutive_failures: u32) -> u64 {
    match class {
        FailureClass::Deterministic => DETERMINISTIC_BAN_TTL_SECS,
        FailureClass::Capability => CAPABILITY_BAN_TTL_SECS,
        FailureClass::Auth => {
            if consecutive_failures < AUTH_BAN_THRESHOLD {
                return 0;
            }
            let doublings = (consecutive_failures - AUTH_BAN_THRESHOLD).min(AUTH_BAN_MAX_DOUBLINGS);
            (AUTH_BAN_TTL_BASE_SECS << doublings).min(AUTH_BAN_TTL_MAX_SECS)
        }
        FailureClass::Transient => TRANSIENT_BAN_TTL_SECS,
    }
}

/// 账本条目：键（如 `pluginId` 或 `pluginId|platform|quality`）→ 最近失败
/// 分类、连续失败次数、熔断截止时间（Unix 秒；0 表示记账中尚未熔断）。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    class: FailureClass,
    failures: u32,
    banned_until: u64,
}

/// 失败账本。`now` 由调用方注入（Unix 秒）以便测试；进程内存态，无持久化
/// （与三端现有 Map/静态字典一致）。
#[derive(Default)]
pub struct FailureLedger {
    entries: HashMap<String, Entry>,
}

impl FailureLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// 键是否处于熔断窗口内。过期条目就地复活（删除，等价三端「过期即
    /// 清除并重置连续计数」语义），下次失败按全新序列记账。
    pub fn is_banned(&mut self, key: &str, now: u64) -> bool {
        match self.entries.get(key) {
            Some(entry) if now < entry.banned_until => true,
            // banned_until == 0：已达计数但未熔断（Auth 阈值前），保留计数。
            Some(entry) if entry.banned_until == 0 => false,
            Some(_) => {
                self.entries.remove(key);
                false
            }
            None => false,
        }
    }

    /// 记一次失败。同类连续失败计数 +1；达到 TTL 表条件时设置熔断截止。
    /// 熔断窗口内被挡住的重复记账（三端语义：熔断期间的重试不刷新截止
    /// 时间）直接忽略；类别切换视为新序列从头计数；已过期条目先复活再记。
    pub fn record_failure(&mut self, key: &str, class: FailureClass, now: u64) {
        let expired = match self.entries.get(key) {
            Some(entry) => now >= entry.banned_until && entry.banned_until > 0,
            None => false,
        };
        if expired {
            self.entries.remove(key);
        }
        let (failures, refresh_ban) = match self.entries.get(key) {
            // 熔断窗口内：只挡不记（与桌面 markAuthFailure / Mobile /
            // Watch 的 isBanned 早退一致）。
            Some(entry) if now < entry.banned_until => return,
            Some(entry) if entry.class == class => (entry.failures + 1, true),
            Some(_) => (1, true),
            None => (1, true),
        };
        let ttl = ban_ttl(class, failures);
        let banned_until = if refresh_ban && ttl > 0 { now + ttl } else { 0 };
        self.entries.insert(
            key.to_string(),
            Entry {
                class,
                failures,
                banned_until,
            },
        );
    }

    /// 记一次成功：解除该键的熔断与连续计数（三端语义：任一成功响应即解除）。
    pub fn record_success(&mut self, key: &str) {
        self.entries.remove(key);
    }

    /// 当前连续失败次数（过期条目按 0 返回并复活）。
    pub fn consecutive_failures(&mut self, key: &str, now: u64) -> u32 {
        if self.is_banned(key, now) {
            return self.entries.get(key).map(|e| e.failures).unwrap_or(0);
        }
        0
    }

    /// 最近一次失败分类（无记录或已过期返回 None）。
    pub fn last_class(&mut self, key: &str, now: u64) -> Option<FailureClass> {
        if self.is_banned(key, now) {
            return self.entries.get(key).map(|e| e.class);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------- 分类边界 ----------------

    #[test]
    fn classify_deterministic_first() {
        assert_eq!(
            classify_failure("Block IP detected"),
            FailureClass::Deterministic
        );
        assert_eq!(
            classify_failure("插件实例不存在"),
            FailureClass::Deterministic
        );
    }

    #[test]
    fn classify_capability_beats_auth() {
        // 「卡密不支持该平台」同时含鉴权词（卡密）与能力型——三端按能力型
        // 处理，不计入鉴权熔断。
        assert_eq!(
            classify_failure("卡密不支持该平台"),
            FailureClass::Capability
        );
        assert_eq!(
            classify_failure("无此音质: hires"),
            FailureClass::Capability
        );
        assert_eq!(classify_failure("未开放平台"), FailureClass::Capability);
        assert_eq!(
            classify_failure("不支持的音质: 192k"),
            FailureClass::Capability
        );
    }

    #[test]
    fn classify_auth_union() {
        assert_eq!(classify_failure("API密钥无效"), FailureClass::Auth);
        assert_eq!(classify_failure("HTTP 403"), FailureClass::Auth);
        assert_eq!(classify_failure("卡密不存在"), FailureClass::Auth);
        // Desktop playauth 扩展分支。
        assert_eq!(
            classify_failure("解密 playauth 失败: bad token"),
            FailureClass::Auth
        );
    }

    #[test]
    fn classify_transient_fallback() {
        assert_eq!(classify_failure("网络超时"), FailureClass::Transient);
        assert_eq!(classify_failure("请求过于频繁"), FailureClass::Transient);
        assert_eq!(classify_failure(""), FailureClass::Transient);
    }

    // ---------------- TTL 递增 ----------------

    #[test]
    fn ttl_fixed_classes() {
        assert_eq!(ban_ttl(FailureClass::Deterministic, 1), 60);
        assert_eq!(ban_ttl(FailureClass::Deterministic, 100), 60);
        assert_eq!(ban_ttl(FailureClass::Capability, 1), 60);
        assert_eq!(ban_ttl(FailureClass::Transient, 1), 30);
    }

    #[test]
    fn ttl_auth_escalation() {
        // 阈值前不熔断。
        assert_eq!(ban_ttl(FailureClass::Auth, 0), 0);
        assert_eq!(ban_ttl(FailureClass::Auth, 4), 0);
        // 第 5 次起 30s 逐级翻倍。
        assert_eq!(ban_ttl(FailureClass::Auth, 5), 30);
        assert_eq!(ban_ttl(FailureClass::Auth, 6), 60);
        assert_eq!(ban_ttl(FailureClass::Auth, 7), 120);
        assert_eq!(ban_ttl(FailureClass::Auth, 8), 240);
        // 300s 与统一上限 600s 之间：13 次时 30<<8=7680 封顶到 600。
        assert_eq!(ban_ttl(FailureClass::Auth, 12), 600);
        assert_eq!(ban_ttl(FailureClass::Auth, 100), 600);
    }

    // ---------------- 账本：熔断 / 复活 / 成功解除 ----------------

    #[test]
    fn ledger_ban_and_expiry_revival() {
        let mut ledger = FailureLedger::new();
        let key = "kw";

        // Deterministic：首次即熔断 60s。
        ledger.record_failure(key, FailureClass::Deterministic, 1000);
        assert!(ledger.is_banned(key, 1000));
        assert!(ledger.is_banned(key, 1059));
        // 过期复活：1060 起解除，计数清零。
        assert!(!ledger.is_banned(key, 1060));
        assert_eq!(ledger.consecutive_failures(key, 1060), 0);
        assert_eq!(ledger.last_class(key, 1060), None);
        // 复活后重新记账按全新序列。
        ledger.record_failure(key, FailureClass::Deterministic, 1061);
        assert_eq!(ledger.consecutive_failures(key, 1061), 1);
    }

    #[test]
    fn ledger_blocked_retry_does_not_refresh() {
        let mut ledger = FailureLedger::new();
        let key = "p1";
        ledger.record_failure(key, FailureClass::Deterministic, 0);
        assert!(ledger.is_banned(key, 0));
        // 熔断窗口内重复记账不刷新截止时间（三端语义）。
        ledger.record_failure(key, FailureClass::Deterministic, 59);
        assert!(
            !ledger.is_banned(key, 60),
            "截止时间应仍为 60，未被 59+60 刷新"
        );
    }

    #[test]
    fn ledger_auth_threshold_and_escalation() {
        let mut ledger = FailureLedger::new();
        let key = "p2";
        for i in 0..5u64 {
            ledger.record_failure(key, FailureClass::Auth, i);
            if i < 4 {
                assert!(!ledger.is_banned(key, i), "第 {} 次未达阈值", i + 1);
            }
        }
        assert!(ledger.is_banned(key, 4), "第 5 次连续失败起熔断 30s");
        assert!(!ledger.is_banned(key, 34));
        // 复活后序列重置，需重新攒满 5 次。
        for i in 0..4u64 {
            ledger.record_failure(key, FailureClass::Auth, 100 + i);
            assert!(!ledger.is_banned(key, 100 + i));
        }
    }

    #[test]
    fn ledger_class_switch_resets_streak() {
        let mut ledger = FailureLedger::new();
        let key = "p3";
        // 4 次 Auth（未达阈值）后切到 Deterministic：从头计但首次即熔断。
        for i in 0..4u64 {
            ledger.record_failure(key, FailureClass::Auth, i);
        }
        ledger.record_failure(key, FailureClass::Deterministic, 100);
        assert!(ledger.is_banned(key, 100));
    }

    #[test]
    fn ledger_success_clears() {
        let mut ledger = FailureLedger::new();
        ledger.record_failure("p4", FailureClass::Capability, 0);
        assert!(ledger.is_banned("p4", 0));
        ledger.record_success("p4");
        assert!(!ledger.is_banned("p4", 0));
        assert_eq!(ledger.consecutive_failures("p4", 0), 0);
    }

    #[test]
    fn ledger_keys_are_independent() {
        let mut ledger = FailureLedger::new();
        ledger.record_failure("kw|320k", FailureClass::Capability, 0);
        assert!(ledger.is_banned("kw|320k", 0));
        assert!(!ledger.is_banned("kw|flac", 0));
        assert!(!ledger.is_banned("tx|320k", 0));
    }
}

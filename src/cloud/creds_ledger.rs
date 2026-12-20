//! 网盘凭据账本单点（Desktop `cloudCredentialsStore.ts` / Mobile
//! `cloud_credentials_store.dart` / Watch 同款 store 收敛）。
//!
//! 收敛三块决策逻辑：
//! 1. 账本条目（CloudAccount）v1/v2 schema 校验（两端 fromJson 容错语义）；
//! 2. 同步载荷版本判定与 LWW 双时钟合并语义（v2 整体替换 / v1 旧格式并集合并）；
//! 3. 双时钟（changeAt/syncedAt）待上传判定 + 3s 防抖常量单点
//!    （Desktop `UPLOAD_DEBOUNCE_MS=3000` / Mobile `sync_provider.dart` 防抖 3s）。
//!
//! 端上运行时仍用各自本地实现；本模块作为语义单点被 fixture 锁锁定
//! （见 `tests/creds_localfirst_fixtures.rs`）。

use crate::error::CoreError;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// 凭据变更自动上传防抖窗口（秒）。Desktop `UPLOAD_DEBOUNCE_MS = 3000`；
/// Mobile `sync_provider.dart`「凭据落盘触发：防抖 3s 合并短时间内的多次变更」。
/// 防抖常量单点，两端对齐此处。
pub const CRED_UPLOAD_DEBOUNCE_SECS: i64 = 3;

/// 密封格式前缀（三端互认）：`xy1:<iv>:<密文>`，AES-256-CBC。
pub const SEAL_PREFIX: &str = "xy1:";

/// 密封明文顶层保留键（协议 v2）：产生端的本地变更时刻（epoch ms）。
pub const KEY_TS: &str = "__ts__";

/// 保留键：目录选择（`providerId|accountId → [path]`）。
pub const KEY_FOLDER_SEL: &str = "__fsel__";

/// 保留键：已选目录名称缓存（纯展示，不参与时钟）。
pub const KEY_FOLDER_NAMES: &str = "__fnames__";

/// 同步元数据落盘键（changeAt/syncedAt 双时钟）。
pub const SYNC_META_KEY: &str = "xianyu.cloud.creds.sync_meta.v1";

/// 遗留兜底账号 ID 形态：md5(cookie/refreshToken) 前 12 位 **小写** hex
/// （两端正则均为 `^[0-9a-f]{12}$`，大写不匹配）。
pub fn is_legacy_account_id(id: &str) -> bool {
    id.len() == 12
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// ===================== 账本条目 schema =====================

/// 账本条目（CloudAccount 三端收敛形态）。
///
/// 字段校验采用两端 `fromJson` 的容错语义：字符串字段非字符串时强转
/// （null → 空串）；`cred` 仅收对象且值强转字符串；`boundAt` 非 number
/// 归 0。顶层非对象（数组/标量）为 schema 违例。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerEntry {
    pub provider: String,
    pub account_id: String,
    pub nickname: String,
    pub cred: BTreeMap<String, String>,
    /// 绑定时刻（epoch ms；非法归 0，同两端 fromJson）。
    pub bound_at: i64,
}

fn coerce_str(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string().replace('"', ""),
    }
}

/// v1/v2 账本条目 schema 校验：条目必须是 JSON 对象，字段按两端容错语义归一。
pub fn validate_ledger_entry(v: &Value) -> Result<LedgerEntry, CoreError> {
    let obj: &Map<String, Value> = match v {
        Value::Object(m) => m,
        _ => {
            return Err(CoreError::from(format!(
                "账本条目 schema 违例：期望对象，得到 {v}"
            )))
        }
    };
    let mut cred = BTreeMap::new();
    if let Some(Value::Object(raw)) = obj.get("cred") {
        for (k, val) in raw {
            cred.insert(k.clone(), coerce_str(val));
        }
    }
    Ok(LedgerEntry {
        provider: obj.get("provider").map(coerce_str).unwrap_or_default(),
        account_id: obj.get("accountId").map(coerce_str).unwrap_or_default(),
        nickname: obj.get("nickname").map(coerce_str).unwrap_or_default(),
        cred,
        bound_at: obj.get("boundAt").and_then(Value::as_i64).unwrap_or(0),
    })
}

/// 条目 toJson（与两端 CloudAccount.toJson 同键序/键名）。
pub fn entry_to_json(e: &LedgerEntry) -> Value {
    let cred: Value = e
        .cred
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect::<Map<String, Value>>()
        .into();
    serde_json::json!({
        "provider": e.provider,
        "accountId": e.account_id,
        "nickname": e.nickname,
        "cred": cred,
        "boundAt": e.bound_at,
    })
}

// ===================== 同步载荷版本判定 =====================

/// 密封明文载荷版本：v2（带 `__ts__`）走整体替换；Legacy（旧格式，无
/// `__ts__`）走并集合并；顶层非对象（两端 `obj == null` / 类型异常）不应用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadKind {
    /// 协议 v2：带 `__ts__`（有效 epoch ms，> 0）。
    V2 { ts: i64 },
    /// 旧格式：无有效 `__ts__`（缺失/非数/非正数均视为旧格式，同两端 parseSyncTs）。
    Legacy,
    /// 顶层非对象：两端均按「不应用」处理。
    Invalid,
}

/// 密封明文 JSON → 载荷版本判定。`__ts__` 保留键合法性规则：
/// `typeof v === 'number' && isFinite && v > 0`（Desktop parseSyncTs；
/// Mobile 为 `tsRaw is int`，Core 采用桌面超集语义）。
pub fn payload_kind(payload: &Value) -> PayloadKind {
    let obj = match payload {
        Value::Object(m) => m,
        _ => return PayloadKind::Invalid,
    };
    match obj.get(KEY_TS) {
        Some(v) => match v.as_f64() {
            Some(f) if f.is_finite() && f > 0.0 => PayloadKind::V2 { ts: f as i64 },
            _ => PayloadKind::Legacy,
        },
        None => PayloadKind::Legacy,
    }
}

// ===================== 双时钟（changeAt/syncedAt） =====================

/// 本地同步元数据：changeAt=最近本地变更时刻；syncedAt=最近一次与云端对齐
/// （上传成功或下载应用）的时刻。null = 安装后从未变更/对齐。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncMeta {
    pub change_at: Option<i64>,
    pub synced_at: Option<i64>,
}

/// 待上传判定（防抖窗口过后的时钟等价语义）。
///
/// 端上形态：变更触发 setTimeout(debounce) 后上传，上传前查
/// `changeAt != null && changeAt != syncedAt`（Mobile `needsUpload` /
/// Desktop `meta.changeAt === meta.syncedAt` 跳过）。Core 等价收敛为纯时钟
/// 判定：`now` 距 `changeAt` 不足防抖窗口时视为「变更仍在窗口内」不触发，
/// 窗口过后且未对齐（changeAt != syncedAt）才需要上传。
pub fn needs_upload(meta: &SyncMeta, now_ms: i64, debounce_secs: i64) -> bool {
    let Some(change_at) = meta.change_at else {
        return false;
    };
    if meta.synced_at == meta.change_at {
        return false;
    }
    now_ms >= change_at + debounce_secs * 1000
}

/// 上传成功后对齐：syncedAt = changeAt（Mobile markSynced）。
pub fn mark_synced(meta: &SyncMeta) -> SyncMeta {
    SyncMeta {
        change_at: meta.change_at,
        synced_at: meta.change_at,
    }
}

/// 下载应用完成后对齐：内容与云端一致，changeAt 不推到 now（防
/// 「拉取→上传→对端拉取」同步风暴）。cloudTs 为 Some 时双钟均对齐 cloudTs，
/// None 时仅补 syncedAt（旧格式无变化路径：两端置 now，由调用方传入）。
pub fn align_synced(meta: &SyncMeta, cloud_ts: Option<i64>) -> SyncMeta {
    SyncMeta {
        change_at: cloud_ts.or(meta.change_at),
        synced_at: cloud_ts.or(meta.synced_at),
    }
}

// ===================== LWW 判定与合并语义 =====================

/// v2 下发 LWW 裁决：本地存在更新的未同步变更（cloudTs < changeAt）→ 跳过
/// 下发（防止轮换类盘旧包覆盖新凭据）；否则应用（相等也应用，整体替换）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LwwDecision {
    /// 应用云端（整体替换），双钟对齐 cloudTs。
    ApplyReplace,
    /// 本地较新，跳过下发（applied=false）。
    SkipLocalNewer,
}

pub fn lww_decision(local_change_at: Option<i64>, cloud_ts: i64) -> LwwDecision {
    if let Some(local) = local_change_at {
        if cloud_ts < local {
            return LwwDecision::SkipLocalNewer;
        }
    }
    LwwDecision::ApplyReplace
}

/// 同盘同昵称去重（桌面语义）：昵称 trim 非空时视为同一账号的重登，保留
/// boundAt 较新的一条；空昵称不参与去重。返回（去重后列表, 移除条数）。
pub fn dedupe_by_nickname(list: Vec<LedgerEntry>) -> (Vec<LedgerEntry>, usize) {
    let mut kept: Vec<(usize, String)> = Vec::new(); // (idx, nickname)
    let mut drop: Vec<usize> = Vec::new();
    for i in 0..list.len() {
        let nick = list[i].nickname.trim().to_string();
        if nick.is_empty() {
            continue;
        }
        if let Some(&(j, _)) = kept.iter().find(|(_, n)| *n == nick) {
            if list[i].bound_at > list[j].bound_at {
                drop.push(j);
                kept.retain(|(idx, _)| *idx != j);
                kept.push((i, nick));
            } else {
                drop.push(i);
            }
        } else {
            kept.push((i, nick));
        }
    }
    if drop.is_empty() {
        return (list, 0);
    }
    let removed = drop.len();
    let out: Vec<LedgerEntry> = list
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !drop.contains(i))
        .map(|(_, e)| e)
        .collect();
    (out, removed)
}

/// 旧格式（v1）并集合并：按 accountId upsert（incoming 覆盖同 id 条目），
/// 新条目追加；合并后按昵称去重（桌面 `_applyMergeLegacy` 超集语义）。
///
/// 已知分叉（记录不收敛）：Mobile `importFromSync` 旧格式路径只做 accountId
/// upsert、不做昵称去重；Core 采用桌面超集（upsert + 昵称去重），
/// Mobile 端可在后续版本对齐。
pub fn merge_accounts_union(
    local: Vec<LedgerEntry>,
    incoming: Vec<LedgerEntry>,
) -> (Vec<LedgerEntry>, bool) {
    let before = stable_entries_json(&local);
    let mut merged = local;
    for a in incoming {
        if let Some(slot) = merged.iter_mut().find(|x| x.account_id == a.account_id) {
            *slot = a;
        } else {
            merged.push(a);
        }
    }
    let (deduped, _removed) = dedupe_by_nickname(merged);
    let changed = stable_entries_json(&deduped) != before;
    (deduped, changed)
}

/// 内容对比稳定序列化：按 accountId 排序后逐条 toJson 序列化（同两端
/// `_accountsJson`/`stableCredJson` 的「键序无关」对比语义）。
pub fn stable_entries_json(entries: &[LedgerEntry]) -> String {
    let mut sorted: Vec<&LedgerEntry> = entries.iter().collect();
    sorted.sort_by(|a, b| a.account_id.cmp(&b.account_id));
    let arr: Vec<Value> = sorted.iter().map(|e| entry_to_json(e)).collect();
    serde_json::to_string(&arr).unwrap_or_default()
}

/// 账本表（`providerId → [entries]`）稳定序列化：provider 键排序 + 盘内
/// 条目按 accountId 排序（内容对比不依赖键序/条目序）。
pub fn stable_ledger_json(map: &BTreeMap<String, Vec<LedgerEntry>>) -> String {
    let obj: Map<String, Value> = map
        .iter()
        .map(|(k, v)| {
            let mut sorted: Vec<&LedgerEntry> = v.iter().collect();
            sorted.sort_by(|a, b| a.account_id.cmp(&b.account_id));
            let arr: Vec<Value> = sorted.iter().map(|e| entry_to_json(e)).collect();
            (k.clone(), Value::Array(arr))
        })
        .collect();
    serde_json::to_string(&Value::Object(obj)).unwrap_or_default()
}

// ===================== 单测 =====================

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(id: &str, nick: &str, bound_at: i64) -> LedgerEntry {
        LedgerEntry {
            provider: "baidu".into(),
            account_id: id.into(),
            nickname: nick.into(),
            cred: BTreeMap::from([("cookie".into(), "c".into())]),
            bound_at,
        }
    }

    #[test]
    fn legacy_id_regex_lowercase_only() {
        assert!(is_legacy_account_id("0123456789ab"));
        assert!(!is_legacy_account_id("0123456789AB")); // 大写不匹配（两端正则一致）
        assert!(!is_legacy_account_id("u_1234567890"));
        assert!(!is_legacy_account_id("0123456789abc"));
    }

    #[test]
    fn entry_schema_coercion() {
        let e = validate_ledger_entry(&json!({
            "provider": "quark",
            "accountId": 123,
            "nickname": null,
            "cred": { "cookie": "ck", "pass": 42 },
            "boundAt": 1700000000000i64
        }))
        .unwrap();
        assert_eq!(e.account_id, "123");
        assert_eq!(e.nickname, "");
        assert_eq!(e.cred.get("pass").unwrap(), "42");
        assert_eq!(e.bound_at, 1700000000000);
        assert!(validate_ledger_entry(&json!([])).is_err());
        let legacy_missing_bound = validate_ledger_entry(&json!({ "provider": "x" })).unwrap();
        assert_eq!(legacy_missing_bound.bound_at, 0);
    }

    #[test]
    fn payload_kind_parse() {
        assert_eq!(
            payload_kind(&json!({ "__ts__": 100 })),
            PayloadKind::V2 { ts: 100 }
        );
        assert_eq!(payload_kind(&json!({ "__ts__": 0 })), PayloadKind::Legacy); // 非正视为旧格式
        assert_eq!(payload_kind(&json!({ "__ts__": "x" })), PayloadKind::Legacy);
        assert_eq!(payload_kind(&json!({ "a": [] })), PayloadKind::Legacy);
        assert_eq!(payload_kind(&json!([])), PayloadKind::Invalid);
    }

    #[test]
    fn needs_upload_dual_clock() {
        let t = 1_700_000_000_000i64;
        // 未变更：不上传
        assert!(!needs_upload(
            &SyncMeta::default(),
            t + 100_000,
            CRED_UPLOAD_DEBOUNCE_SECS
        ));
        // 已对齐：不上传
        assert!(!needs_upload(
            &SyncMeta {
                change_at: Some(t),
                synced_at: Some(t)
            },
            t + 100_000,
            CRED_UPLOAD_DEBOUNCE_SECS
        ));
        // 未对齐但防抖窗口内：不上传（Desktop setTimeout 3s 的时钟等价语义）
        assert!(!needs_upload(
            &SyncMeta {
                change_at: Some(t),
                synced_at: Some(t - 1000)
            },
            t + CRED_UPLOAD_DEBOUNCE_SECS * 1000 - 1,
            CRED_UPLOAD_DEBOUNCE_SECS
        ));
        // 未对齐且窗口过：上传
        assert!(needs_upload(
            &SyncMeta {
                change_at: Some(t),
                synced_at: Some(t - 1000)
            },
            t + CRED_UPLOAD_DEBOUNCE_SECS * 1000,
            CRED_UPLOAD_DEBOUNCE_SECS
        ));
    }

    #[test]
    fn lww_and_align() {
        assert_eq!(lww_decision(Some(200), 100), LwwDecision::SkipLocalNewer);
        assert_eq!(lww_decision(Some(100), 100), LwwDecision::ApplyReplace); // 相等应用
        assert_eq!(lww_decision(None, 100), LwwDecision::ApplyReplace);
        let m = SyncMeta {
            change_at: Some(7),
            synced_at: Some(3),
        };
        assert_eq!(
            mark_synced(&m),
            SyncMeta {
                change_at: Some(7),
                synced_at: Some(7)
            }
        );
        // 对齐云端时钟：changeAt 不推 now（防同步风暴）
        assert_eq!(
            align_synced(&m, Some(50)),
            SyncMeta {
                change_at: Some(50),
                synced_at: Some(50)
            }
        );
    }

    #[test]
    fn union_merge_and_dedupe() {
        let local = vec![entry("a", "张三", 100), entry("b", "", 100)];
        let incoming = vec![entry("a", "张三-new", 200), entry("c", "张三", 300)];
        let (merged, changed) = merge_accounts_union(local, incoming);
        assert!(changed);
        // 昵称全异（张三 / 张三-new / 空）→ 三条全保留
        let ids: Vec<&str> = merged.iter().map(|e| e.account_id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
        // 同昵称去重：两条同昵称保留 boundAt 较新
        let (_, removed) =
            dedupe_by_nickname(vec![entry("x", "李四", 100), entry("y", "李四", 200)]);
        assert_eq!(removed, 1);
    }

    #[test]
    fn stable_json_key_order_free() {
        let m1 = BTreeMap::from([("p".into(), vec![entry("a", "n", 1), entry("b", "n2", 2)])]);
        let m2 = BTreeMap::from([("p".into(), vec![entry("b", "n2", 2), entry("a", "n", 1)])]);
        assert_eq!(stable_ledger_json(&m1), stable_ledger_json(&m2));
    }
}

//! 歌曲信息 → MV 标识抽取键序表 + 判定函数单点实现。
//!
//! 收敛对象：
//! - 桌面 `useBilibiliVideoBackground.ts` 的 `MV_ID_KEYS` / `hasMvIdentityHint`
//!   （检查 `nestedValue(song.rawData, key)`）
//! - 移动 `mv_provider.dart` 的 `_kMvIdKeys` / `_hasMvIdentityHint`
//!   （检查 `mvSongOf(c)` 合并后 map 的顶层键；musicfree/anime 格式会把
//!   `musicInfo` 展开、并把 `rawData` 中 mv/mvVid/mvId/vid 四键回填顶层）
//!
//! 下沉范围：键序表、取值与有效性判定（trim / 空串 / "0" / "false" / "null"
//! 视为无 MV 标识）。明确不下沉：
//! - 错误文案（`_shortMvError` / `shortMvError`）：错误码枚举与播放器 UI 耦合，
//!   留在端上。
//! - 插件门控：桌面 `isMusicVideoSong` 要求 `source_type === "plugin"` 且有
//!   `plugin_id`/`rawData.pluginId`，移动端 probe key 同样依赖 pluginId——
//!   属端上 Song/QueueItem 模型语义，由端上在调用本判定前自行把关。
//! - 探测结果缓存（移动 `_mvProbeResult`）：带状态的端内行为。

use serde_json::Value;

/// MV 标识候选键，按优先级排序（两端实现逐键一致，语义分叉为零）。
pub const MV_ID_KEYS: [&str; 16] = [
    "mv",
    "mvHash",
    "mvdata",
    "mvVid",
    "mvId",
    "vid",
    "vid_hash",
    "vhash",
    "bvid",
    "aid",
    "cid",
    "id",
    "songmid",
    "mvid",
    "mid",
    "hash",
];

/// 候选值是否构成有效 MV 标识：trim 后非空且不是 "0" / "false" / "null"
/// （大小写不敏感，与两端实现一致）。数字值先转字符串再判定。
fn is_valid_mv_value(raw: &Value) -> bool {
    match raw {
        Value::String(s) => {
            let s = s.trim();
            !(s.is_empty() || s == "0" || s.eq_ignore_ascii_case("false") || s.eq_ignore_ascii_case("null"))
        }
        Value::Number(n) => {
            // 字符串化后判占位（0/"0" 视为无标识，与两端 String(n) 语义一致）
            let s = n.to_string();
            !(s == "0" || s.eq_ignore_ascii_case("false") || s.eq_ignore_ascii_case("null"))
        }
        Value::Bool(b) => *b, // false → "false" 占位；true 有效
        Value::Null => false,
        _ => false,
    }
}

/// 从单个 JSON 对象里按 `MV_ID_KEYS` 顺序取第一个有效 MV 标识。
fn probe_object(obj: &serde_json::Map<String, Value>) -> Option<(usize, &'static str, String)> {
    for (i, key) in MV_ID_KEYS.iter().enumerate() {
        if let Some(v) = obj.get(*key) {
            if is_valid_mv_value(v) {
                // 字符串值取 trim 后形态；其余取字符串化结果
                let s = if let Value::String(s) = v {
                    s.trim().to_string()
                } else {
                    match v {
                        Value::Bool(b) => b.to_string(),
                        Value::Number(n) => n.to_string(),
                        _ => continue,
                    }
                };
                return Some((i, key, s));
            }
        }
    }
    None
}

/// 从歌曲信息中抽取 MV 标识：先查顶层键（移动端合并后 map 语义），
/// 顶层无果再查嵌套 `rawData` 对象（桌面端 nestedValue(rawData) 语义）。
/// 两处均无有效值返回 `None`。
///
/// 返回 `(键序位, 键名, 标识字符串)`。
pub fn extract_mv_id(song: &Value) -> Option<(usize, &'static str, String)> {
    let obj = song.as_object()?;
    if let Some(hit) = probe_object(obj) {
        return Some(hit);
    }
    let raw = obj.get("rawData")?;
    probe_object(raw.as_object()?)
}

/// 歌曲信息里是否带有效 MV 标识（两端 `hasMvIdentityHint` 的单点判定）。
pub fn has_mv_identity_hint(song: &Value) -> bool {
    extract_mv_id(song).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keys_table_matches_both_ends() {
        // 桌面 MV_ID_KEYS / 移动 _kMvIdKeys 的字面顺序（收敛基线）
        assert_eq!(
            MV_ID_KEYS,
            [
                "mv",
                "mvHash",
                "mvdata",
                "mvVid",
                "mvId",
                "vid",
                "vid_hash",
                "vhash",
                "bvid",
                "aid",
                "cid",
                "id",
                "songmid",
                "mvid",
                "mid",
                "hash",
            ]
        );
    }

    #[test]
    fn valid_values() {
        for v in ["abc", "  abc  ", "123", "true"] {
            assert!(is_valid_mv_value(&json!(v)), "{v}");
        }
    }

    #[test]
    fn invalid_values() {
        for v in ["", "   ", "0", "false", "FALSE", "null", "Null", "nULL"] {
            assert!(!is_valid_mv_value(&json!(v)), "{v}");
        }
        assert!(!is_valid_mv_value(&json!(null)));
        // 对象/数组不构成标识
        assert!(!is_valid_mv_value(&json!({})));
        assert!(!is_valid_mv_value(&json!([])));
    }

    #[test]
    fn priority_order() {
        let song = json!({ "vid": "V1", "bvid": "BV1", "aid": 42 });
        let hit = extract_mv_id(&song).unwrap();
        assert_eq!(hit.1, "vid");
        assert_eq!(hit.2, "V1");
    }

    #[test]
    fn skips_placeholder_then_next_key() {
        let song = json!({ "mv": "0", "mvHash": " ", "mvId": "real" });
        let hit = extract_mv_id(&song).unwrap();
        assert_eq!(hit.1, "mvId");
    }

    #[test]
    fn top_level_wins_over_rawdata() {
        let song = json!({ "mv": "top", "rawData": { "mv": "nested" } });
        assert_eq!(extract_mv_id(&song).unwrap().2, "top");
    }

    #[test]
    fn falls_back_to_rawdata() {
        // 桌面语义：rawData 内取值
        let song = json!({ "source_type": "plugin", "rawData": { "bvid": "BVxx" } });
        assert_eq!(extract_mv_id(&song).unwrap().2, "BVxx");
    }

    #[test]
    fn no_hint_cases() {
        assert!(!has_mv_identity_hint(&json!({})));
        assert!(!has_mv_identity_hint(&json!({ "mv": null })));
        assert!(!has_mv_identity_hint(&json!({ "aid": 0 })));
        assert!(!has_mv_identity_hint(&json!({ "id": "false" })));
        assert!(!has_mv_identity_hint(&json!("not-an-object")));
    }
}

//! 设置分节 LWW 合并（移植自 Desktop `src/services/domain/settingsSync.ts` 的
//! `mergeSettingsBySection`，并与 Mobile `sync_provider.settings.dart` 的手写循环对齐）。
//!
//! 语义（严格按桌面实现）：
//! - `cloud_ts[key] > local_ts[key]` 且云端 payload 含该分节 → 采纳云端分节，记入 `cloud_won_keys`；
//! - 否则保持本端值；若 `local_ts > cloud_ts` 记入 `local_won_keys`（待上传云端）；
//! - 持平（`cts == lts`）保持本端值，不记入任何一侧；
//! - 时间戳缺失按 0 处理（全新设备优先采纳云端，旧数据不反覆盖云端）；
//! - 云端 payload 缺失该分节时不采纳云端，即使时间戳更大。

use serde_json::{Map, Value};

/// 合并结果：`merged` 为合并后的完整设置（本端为基底，云端较新分节已替换），
/// `merged_ts` 为合并后各分节的时间戳账本（section → 毫秒）。
#[derive(Debug, Clone, PartialEq)]
pub struct MergedSettings {
    pub merged: Value,
    pub cloud_won_keys: Vec<String>,
    pub local_won_keys: Vec<String>,
    pub merged_ts: Value,
}

/// 读取时间戳账本中某分节的毫秒值；缺失或非数字按 0 处理。
fn ts_of(table: &Value, key: &str) -> i64 {
    table
        .get(key)
        .and_then(Value::as_i64)
        .or_else(|| table.get(key).and_then(Value::as_f64).map(|f| f as i64))
        .unwrap_or(0)
}

/// 按分节 LWW 合并本地与云端设置。
///
/// `section_keys` 为参与同步的分节键集合（桌面端由 `isSyncableSettingSection`
/// 过滤得到，此处由调用方传入）；两端时间戳账本为 `{ 分节: 毫秒 }` JSON 对象。
pub fn merge_settings_by_section(
    local_ts: &Value,
    cloud_ts: &Value,
    local_payload: &Value,
    cloud_payload: &Value,
    section_keys: &[&str],
) -> MergedSettings {
    let mut merged_map: Map<String, Value> = match local_payload {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    let mut cloud_won_keys = Vec::new();
    let mut local_won_keys = Vec::new();
    let mut merged_ts_map = Map::new();

    for key in section_keys {
        let cts = ts_of(cloud_ts, key);
        let lts = ts_of(local_ts, key);
        let cloud_has = cloud_payload.get(*key).is_some_and(|v| !v.is_null());
        if cts > lts && cloud_has {
            merged_map.insert((*key).to_string(), cloud_payload[*key].clone());
            merged_ts_map.insert((*key).to_string(), Value::from(cts));
            cloud_won_keys.push((*key).to_string());
        } else {
            merged_ts_map.insert((*key).to_string(), Value::from(lts));
            if lts > cts {
                local_won_keys.push((*key).to_string());
            }
        }
    }

    MergedSettings {
        merged: Value::Object(merged_map),
        cloud_won_keys,
        local_won_keys,
        merged_ts: Value::Object(merged_ts_map),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: &Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn 云端较新分节采纳云端() {
        let local = json!({"theme": "dark", "volume": 0.5});
        let cloud = json!({"theme": "light", "volume": 0.8, "playMode": 1});
        let keys = ["theme", "volume", "playMode"];
        let r = merge_settings_by_section(
            &json!({"theme": 100, "volume": 200}),
            &json!({"theme": 300, "volume": 50}),
            &local,
            &cloud,
            &keys,
        );
        // 桌面语义：merged 以本端为基底，持平的云端独有分节不进入 merged，
        // 但时间戳账本仍为其建项
        assert_eq!(
            r.merged,
            json!({"theme": "light", "volume": 0.5}),
            "持平的云端独有分节不进入 merged，但 merged_ts 有账目"
        );
        assert_eq!(
            obj(&r.merged_ts),
            obj(&json!({"theme": 300, "volume": 200, "playMode": 0}))
        );
        assert_eq!(r.cloud_won_keys, vec!["theme".to_string()]);
        assert_eq!(r.local_won_keys, vec!["volume".to_string()]);
    }

    #[test]
    fn 持平保持本端值() {
        let local = json!({"theme": "dark"});
        let cloud = json!({"theme": "light"});
        let r = merge_settings_by_section(
            &json!({"theme": 100}),
            &json!({"theme": 100}),
            &local,
            &cloud,
            &["theme"],
        );
        assert_eq!(r.merged["theme"], "dark");
        assert!(r.cloud_won_keys.is_empty());
        assert!(r.local_won_keys.is_empty());
        assert_eq!(r.merged_ts["theme"], 100);
    }

    #[test]
    fn 缺失时间戳按0处理_全新设备采纳云端() {
        let local = json!({"theme": "dark"});
        let cloud = json!({"theme": "light"});
        // 本地无账本、云端有分节账本 → 云端较新
        let r = merge_settings_by_section(
            &json!({}),
            &json!({"theme": 999}),
            &local,
            &cloud,
            &["theme"],
        );
        assert_eq!(r.cloud_won_keys, vec!["theme".to_string()]);
        assert_eq!(r.merged["theme"], "light");
        // 双方都缺失 → 都按 0，持平保持本端（旧数据不反覆盖云端）
        let r2 = merge_settings_by_section(&json!({}), &json!({}), &local, &cloud, &["theme"]);
        assert_eq!(r2.merged["theme"], "dark");
        assert!(r2.cloud_won_keys.is_empty());
        assert_eq!(r2.merged_ts["theme"], 0);
    }

    #[test]
    fn 云端载荷缺失分节时不采纳云端() {
        let local = json!({"theme": "dark"});
        let cloud = json!({});
        let r = merge_settings_by_section(
            &json!({"theme": 100}),
            &json!({"theme": 999}),
            &local,
            &cloud,
            &["theme"],
        );
        assert_eq!(r.merged["theme"], "dark");
        // 时间戳账本记本端 lts（桌面 else 分支 mergedSectionTs[key] = lts）
        assert_eq!(r.merged_ts["theme"], 100);
        assert!(r.cloud_won_keys.is_empty());
        assert!(r.local_won_keys.is_empty());
    }

    #[test]
    fn 云端空值分节视为缺失() {
        let local = json!({"theme": "dark"});
        let cloud = json!({"theme": null});
        let r = merge_settings_by_section(
            &json!({"theme": 100}),
            &json!({"theme": 999}),
            &local,
            &cloud,
            &["theme"],
        );
        assert_eq!(r.merged["theme"], "dark");
    }

    #[test]
    fn 本地较新整体待上传() {
        let local = json!({"theme": "dark", "volume": 0.9});
        let cloud = json!({"theme": "light", "volume": 0.1});
        let r = merge_settings_by_section(
            &json!({"theme": 500, "volume": 600}),
            &json!({"theme": 100, "volume": 100}),
            &local,
            &cloud,
            &["theme", "volume"],
        );
        assert_eq!(r.merged, local);
        assert_eq!(
            r.local_won_keys,
            vec!["theme".to_string(), "volume".to_string()]
        );
        assert!(r.cloud_won_keys.is_empty());
        assert_eq!(obj(&r.merged_ts), obj(&json!({"theme": 500, "volume": 600})));
    }
}

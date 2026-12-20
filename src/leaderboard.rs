//! 排行榜 payload 归一化（纯逻辑，三端单点实现）。
//!
//! 服务端 `get_leaderboard` 返回 snake_case 原始条目；本模块做唯一一处
//! 字段归一化与语义判定，移动端（frb）与桌面端（Tauri command）共用：
//! - `nickname` 空缺回落 `username`；
//! - `is_me` 仅在调用方传入本人 `ciyuanxi_id` 时才置真（未登录/他人视角
//!   不得误标）——修复移动端曾直信服务端标记、与桌面端语义漂移的问题；
//! - `total_users` 缺失回落榜长。
//!
//! 输出保持 snake_case（`is_me`/`ciyuanxi_id`），与移动端
//! `LeaderboardEntry.fromJson` 的键约定一致；桌面端适配层做 snake→camel
//! 的薄映射。

use crate::error::CoreError;
use serde_json::{Map, Value};

fn normalize_entry(raw: &Value, viewer_ciyuanxi_id: Option<&str>) -> Option<Value> {
    let obj = raw.as_object()?;
    let username = obj
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let nickname = obj
        .get("nickname")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&username)
        .to_string();
    let entry_cyid = obj
        .get("ciyuanxi_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // is_me 双保险：服务端标记 + 调用方本人视角（登录 id 匹配条目 id；
    // 服务端未回填条目 id 时仅信服务端标记）
    let is_me = viewer_ciyuanxi_id
        .map(|viewer| !viewer.is_empty())
        .unwrap_or(false)
        && obj.get("is_me").and_then(Value::as_bool).unwrap_or(false)
        && (entry_cyid.is_empty() || entry_cyid == viewer_ciyuanxi_id.unwrap_or_default());
    Some(json_entry(
        obj.get("rank").and_then(Value::as_i64).unwrap_or(0),
        username,
        nickname,
        obj.get("ciyuanxi_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        obj.get("avatar")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        obj.get("duration").and_then(Value::as_i64).unwrap_or(0),
        is_me,
    ))
}

#[allow(clippy::too_many_arguments)]
fn json_entry(
    rank: i64,
    username: String,
    nickname: String,
    cyid: String,
    avatar: String,
    duration: i64,
    is_me: bool,
) -> Value {
    let mut m = Map::new();
    m.insert("rank".into(), Value::from(rank));
    m.insert("username".into(), Value::from(username));
    m.insert("nickname".into(), Value::from(nickname));
    m.insert("ciyuanxi_id".into(), Value::from(cyid));
    m.insert("avatar".into(), Value::from(avatar));
    m.insert("duration".into(), Value::from(duration));
    m.insert("is_me".into(), Value::from(is_me));
    Value::Object(m)
}

/// 归一化单个周期 payload：
/// 输入 `{"leaderboard":[...], "me":{...}|null, "total_users":n, "period":..}`；
/// 输出 `{"leaderboard":[...], "me":{...}|null, "total_users":n, "period":..}`
/// （条目已按上述规则归一化）。`viewer_ciyuanxi_id` 为空（未登录）时
/// `me` 一律置 null、`is_me` 全 false。
pub fn normalize_leaderboard_payload(
    payload_json: &str,
    viewer_ciyuanxi_id: Option<&str>,
) -> Result<String, CoreError> {
    let payload: Value =
        serde_json::from_str(payload_json).map_err(|e| format!("排行榜 payload 解析失败: {e}"))?;
    let obj = payload
        .as_object()
        .ok_or_else(|| "排行榜 payload 必须是 JSON 对象".to_string())?;
    let has_viewer = viewer_ciyuanxi_id.map(|s| !s.is_empty()).unwrap_or(false);

    let leaderboard: Vec<Value> = obj
        .get("leaderboard")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|e| normalize_entry(e, viewer_ciyuanxi_id))
                .collect()
        })
        .unwrap_or_default();

    let me = if has_viewer {
        obj.get("me")
            .filter(|v| v.is_object())
            .and_then(|v| normalize_entry(v, viewer_ciyuanxi_id))
    } else {
        None
    };

    let total_users = obj
        .get("total_users")
        .and_then(Value::as_i64)
        .filter(|n| *n > 0)
        .unwrap_or(leaderboard.len() as i64);
    let period = obj
        .get("period")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("total")
        .to_string();

    let mut out = Map::new();
    out.insert("leaderboard".into(), Value::Array(leaderboard));
    out.insert("me".into(), me.unwrap_or(Value::Null));
    out.insert("total_users".into(), Value::from(total_users));
    out.insert("period".into(), Value::from(period));
    Ok(Value::Object(out).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PAYLOAD: &str = r#"{
        "leaderboard": [
            {"rank":1,"username":"u1","nickname":"一","ciyuanxi_id":"c1","avatar":"a1","duration":100,"is_me":true},
            {"rank":2,"username":"u2","nickname":"","avatar":"","duration":50,"is_me":false}
        ],
        "me": {"rank":9,"username":"me","nickname":"","ciyuanxi_id":"c1","duration":3,"is_me":true},
        "period": "daily"
    }"#;

    #[test]
    fn normalizes_with_viewer() {
        let out = normalize_leaderboard_payload(PAYLOAD, Some("c1")).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        let first = &v["leaderboard"][0];
        assert_eq!(first["nickname"], json!("一"));
        assert_eq!(first["is_me"], json!(true));
        // nickname 空缺回落 username；ciyuanxi_id 空缺归一为空串
        let second = &v["leaderboard"][1];
        assert_eq!(second["nickname"], json!("u2"));
        assert_eq!(second["ciyuanxi_id"], json!(""));
        assert_eq!(second["is_me"], json!(false));
        // me 归一：nickname 回落 + is_me 强制 true
        assert_eq!(v["me"]["nickname"], json!("me"));
        assert_eq!(v["me"]["is_me"], json!(true));
        // total_users 缺失回落榜长
        assert_eq!(v["total_users"], json!(2));
        assert_eq!(v["period"], json!("daily"));
    }

    #[test]
    fn anonymous_view_clears_me() {
        let out = normalize_leaderboard_payload(PAYLOAD, None).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(v["me"].is_null());
        for entry in v["leaderboard"].as_array().unwrap() {
            assert_eq!(entry["is_me"], json!(false));
        }
    }

    #[test]
    fn viewer_mismatch_clears_me_flag() {
        // me 条目带 ciyuanxi_id=c1；请求者 other → is_me 双保险归 false
        let out = normalize_leaderboard_payload(PAYLOAD, Some("other")).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["me"]["username"], json!("me"));
        assert_eq!(v["me"]["is_me"], json!(false));
        // 匿名视角 me 直接置 null
        let anon: Value =
            serde_json::from_str(&normalize_leaderboard_payload(PAYLOAD, None).unwrap()).unwrap();
        assert!(anon["me"].is_null());
    }

    #[test]
    fn malformed_payload_rejected() {
        assert!(normalize_leaderboard_payload("not-json", None).is_err());
        assert!(normalize_leaderboard_payload("[1]", None).is_err());
    }
}

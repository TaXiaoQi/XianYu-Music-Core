//! 阿里云盘登录状态机（WebView 凭据补全，refresh_token 单次有效）。

use serde_json::{Map, Value};

use super::common::*;

// ── 阿里云盘 ─────────────────────────────────────────────

fn aliyun_parse_token(raw: &str) -> LResult<Map<String, Value>> {
    let direct = serde_json::from_str::<Value>(raw);
    if let Ok(v) = direct {
        return Ok(match v {
            Value::Object(m) => m,
            _ => Map::new(),
        });
    }
    let retry = if raw.contains("\\\"") {
        let wrapped = format!("\"{raw}\"");
        serde_json::from_str::<Value>(&wrapped)
            .ok()
            .and_then(|v| match v {
                Value::String(dec) => Some(dec),
                _ => None,
            })
            .and_then(|dec| serde_json::from_str::<Value>(&dec).ok())
            .map(|v| match v {
                Value::Object(m) => m,
                _ => Map::new(),
            })
    } else {
        None
    };
    if let Some(map) = retry {
        return Ok(map);
    }
    let bare = raw.trim();
    if !bare.is_empty() && !bare.contains('{') {
        let mut map = Map::new();
        map.insert("rt".to_string(), Value::String(bare.to_string()));
        return Ok(map);
    }
    Err(lerr("登录凭据解析失败，请重新登录"))
}

fn aliyun_field_of(
    parsed: &Map<String, Value>,
    data: Option<&Map<String, Value>>,
    keys: &[&str],
) -> String {
    for key in keys {
        let v = parsed
            .get(*key)
            .filter(|v| !v.is_null())
            .or_else(|| data.and_then(|d| d.get(*key)).filter(|v| !v.is_null()));
        if let Some(val) = v {
            let s = js_to_string(val).unwrap_or_default();
            if !s.is_empty() {
                return s;
            }
        }
    }
    String::new()
}

pub(super) fn aliyun_complete_login(req: &CloudReq) -> LResult<LoginReply> {
    let (raw, _) = captured_from_req(req);
    if raw.is_empty() {
        return Err(lerr("未捕获到登录凭据，请重新登录"));
    }
    let parsed = aliyun_parse_token(&raw)?;
    let data = as_obj(parsed.get("data"));
    let refresh_token = aliyun_field_of(&parsed, data, &["rt", "refresh_token"]);
    if refresh_token.is_empty() {
        return Err(lerr("未捕获到登录凭据，请重新登录"));
    }
    let uid = aliyun_field_of(&parsed, data, &["uid", "user_id"]);
    let nick = aliyun_field_of(&parsed, data, &["nick", "nick_name", "user_name", "name"]);
    let account_id = if uid.is_empty() {
        prefix_chars(&refresh_token, 12)
    } else {
        uid.clone()
    };
    let nickname = if nick.is_empty() {
        "阿里云盘".to_string()
    } else {
        nick.clone()
    };
    Ok(LoginReply::Account(account_with_pairs(
        "aliyun",
        &account_id,
        &nickname,
        vec![
            ("refreshToken", refresh_token),
            ("userId", uid),
            ("nickname", nick),
            ("accountId", account_id.clone()),
        ],
    )))
}

#[cfg(test)]
#[path = "aliyun_tests.rs"]
mod tests;

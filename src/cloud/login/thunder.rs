//! 迅雷云盘登录状态机（WebView 凭据补全）。

use serde_json::{Map, Value};

use crate::cloud::md5_hex;

use super::common::*;

pub(super) fn thunder_complete_login(req: &CloudReq) -> LResult<LoginReply> {
    let (raw, _) = captured_from_req(req);
    if raw.is_empty() {
        return Err(lerr("未捕获到登录凭据，请重新登录"));
    }
    let parsed = match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(map)) => map,
        Ok(_) => Map::new(),
        Err(_) => {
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
            let Some(map) = retry else {
                return Err(lerr("登录凭据解析失败，请重新登录"));
            };
            map
        }
    };
    let refresh_token = nullish_default(parsed.get("rt"), "");
    if refresh_token.is_empty() {
        return Err(lerr("未捕获到登录凭据，请重新登录"));
    }
    let uid = nullish_default(parsed.get("uid"), "");
    let nick = nullish_default(parsed.get("nick"), "");
    let mut dev = nullish_default(parsed.get("dev"), "");
    if let Some(stripped) = dev.strip_prefix("wdi10.") {
        dev = stripped.to_string();
    }
    if dev.chars().count() >= 32 {
        dev = prefix_chars(&dev, 32);
    }
    if dev.len() != 32
        || !dev
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    {
        dev = md5_hex(&refresh_token);
    }
    let account_id = if uid.is_empty() {
        prefix12(&md5_hex(&refresh_token))
    } else {
        uid.clone()
    };
    let nickname = if nick.is_empty() {
        "迅雷云盘".to_string()
    } else {
        nick
    };
    let at = nullish_default(parsed.get("at"), "");
    Ok(LoginReply::Account(account_with_pairs(
        "thunder",
        &account_id,
        &nickname,
        vec![
            ("accessToken", at),
            ("refreshToken", refresh_token),
            ("userId", uid),
            ("deviceId", dev),
            ("ua", DESKTOP_WEBVIEW_UA.to_string()),
        ],
    )))
}

#[cfg(test)]
#[path = "thunder_tests.rs"]
mod tests;

//! 百度网盘登录状态机（Cookie / OAuth access_token 凭据补全）。

use regex::Regex;
use serde_json::{Map, Value};

use crate::cloud::http;
use crate::cloud::md5_hex;

use super::common::*;
use super::request::get_follow;

const BAIDU_MOBILE_UA: &str = "Mozilla/5.0 (Linux; Android 13; M2102K1C) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36";

// ── 百度 ─────────────────────────────────────────────────

fn parse_baidu_cookie_json(raw: &str) -> Option<CookieJar> {
    let t = raw.trim();
    if !t.starts_with('[') && !t.starts_with('{') {
        return None;
    }
    let dec: Value = serde_json::from_str(t).ok()?;
    if let Value::Object(map) = &dec {
        if !matches!(map.get("cookies"), Some(Value::Array(_))) {
            let mut pairs = CookieJar::new();
            for (k, v) in map {
                if !v.is_null() {
                    jar_upsert(&mut pairs, k.clone(), js_to_string(v).unwrap_or_default());
                }
            }
            return Some(pairs);
        }
    }
    let items: Vec<&Value> = match &dec {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(map) => map
            .get("cookies")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut pairs = CookieJar::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let k = nullish_chain(obj.get("name"), obj.get("key"), "");
        let v = nullish_chain(obj.get("value"), None, "");
        if !k.is_empty() && !v.is_empty() && v != "undefined" {
            jar_upsert(&mut pairs, k, v);
        }
    }
    Some(pairs)
}

fn parse_baidu_cookie_plain(raw: &str) -> Option<CookieJar> {
    let mut pairs = CookieJar::new();
    for piece in raw.split([';', '\n', '\r']) {
        let p = piece.trim();
        if p.is_empty() {
            continue;
        }
        let eq = p.find('=');
        let colon = p.find(':');
        let idx = match eq {
            Some(i) => i as isize,
            None => colon.map(|i| i as isize).unwrap_or(-1),
        };
        if idx <= 0 {
            continue;
        }
        let i = idx as usize;
        let k = p[..i].trim();
        let v = p[i + 1..].trim();
        let key_ok = !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if key_ok && !v.is_empty() {
            jar_upsert(&mut pairs, k.to_string(), v.to_string());
        }
    }
    Some(pairs)
}

fn parse_baidu_cookie_input(raw: &str) -> Option<CookieJar> {
    let pairs = parse_baidu_cookie_json(raw).or_else(|| parse_baidu_cookie_plain(raw))?;
    if pairs.iter().any(|(k, _)| k == "BDUSS") {
        Some(pairs)
    } else {
        None
    }
}

fn baidu_cookie_account(pairs: &[(String, String)], nickname: &str) -> LResult<Value> {
    let bduss = pairs
        .iter()
        .find(|(k, _)| k == "BDUSS")
        .map(|(_, v)| v.clone())
        .ok_or_else(|| lerr("未捕获到登录凭据，请重试"))?;
    let account_id = prefix12(&md5_hex(&bduss));
    let cred: Map<String, Value> = pairs
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    Ok(account_value(
        "baidu",
        &account_id,
        nickname,
        Value::Object(cred),
        now_ms(),
    ))
}

fn baidu_parse_access_token(raw: &str) -> LResult<(String, Option<String>)> {
    let parsed = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        });
    let mut access_token = parsed
        .as_ref()
        .and_then(|m| m.get("access_token"))
        .filter(|v| !v.is_null())
        .and_then(js_to_string);
    let refresh_token = parsed
        .as_ref()
        .and_then(|m| m.get("refresh_token"))
        .filter(|v| !v.is_null())
        .and_then(js_to_string);
    if raw.starts_with("at:") && access_token.is_none() {
        access_token = Some(raw[3..].to_string());
    }
    match access_token {
        Some(token) if !token.is_empty() => Ok((token, refresh_token)),
        _ => Err(lerr("百度 OAuth 授权已停用，请改用 Cookie 登录")),
    }
}

fn baidu_oauth_account(
    access_token: &str,
    refresh_token: Option<&String>,
    uid: &str,
    nickname: &str,
    now: i64,
) -> Value {
    let account_id = if uid.is_empty() {
        prefix12(&md5_hex(access_token))
    } else {
        uid.to_string()
    };
    let nickname = if nickname.is_empty() {
        "百度网盘".to_string()
    } else {
        nickname.to_string()
    };
    let expires_at = now + 30 * 24 * 60 * 60 * 1000;
    let mut cred = Map::new();
    cred.insert(
        "accessToken".to_string(),
        Value::String(access_token.to_string()),
    );
    if let Some(rt) = refresh_token.filter(|rt| !rt.is_empty()) {
        cred.insert("refreshToken".to_string(), Value::String(rt.clone()));
    }
    cred.insert(
        "accessExpireMs".to_string(),
        Value::String(expires_at.to_string()),
    );
    account_value("baidu", &account_id, &nickname, Value::Object(cred), now)
}

pub(super) async fn baidu_complete_login(req: &CloudReq) -> LResult<LoginReply> {
    let (token, cookies) = captured_from_req(req);
    let mut raw = token;
    if raw.is_empty() {
        if cookies.is_empty() {
            return Err(lerr("未捕获到授权凭据，请重试"));
        }
        raw = jar_header(&cookies);
    }
    if let Some(cookie_pairs) = parse_baidu_cookie_input(&raw) {
        let mut nickname = "百度网盘".to_string();
        let cookie_header = jar_header(&cookie_pairs);
        let h = headers(&[
            ("User-Agent", BAIDU_MOBILE_UA),
            ("Referer", "https://pan.baidu.com/"),
            ("Cookie", &cookie_header),
        ]);
        // 昵称尽力取：失败不影响绑定。
        if let Ok(resp) = get_follow("https://pan.baidu.com/disk/main", &h).await {
            if resp.is_ok() {
                if let Ok(re) = Regex::new(r#""username":"([^"]{1,64})""#) {
                    if let Some(m) = re.captures(&resp.body) {
                        let name = m.get(1).map(|x| x.as_str()).unwrap_or("");
                        if !name.is_empty() {
                            nickname = name.to_string();
                        }
                    }
                }
            }
        }
        let account = baidu_cookie_account(&cookie_pairs, &nickname)?;
        return Ok(LoginReply::Account(account));
    }
    let (access_token, refresh_token) = baidu_parse_access_token(&raw)?;
    let mut uid = String::new();
    let mut nickname = String::new();
    let uinfo_url = format!(
        "https://pan.baidu.com/rest/2.0/xpan/nas?method=uinfo&access_token={}",
        http::url_encode(&access_token)
    );
    let h = headers(&[
        ("User-Agent", BAIDU_MOBILE_UA),
        ("Referer", "https://pan.baidu.com/"),
    ]);
    if let Ok(info) = get_follow(&uinfo_url, &h).await {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&info.body) {
            uid = nullish_chain(map.get("baidu_id"), map.get("uk"), "");
            nickname = nullish_chain(map.get("netdisk_name"), map.get("name"), "");
        }
    }
    let account = baidu_oauth_account(
        &access_token,
        refresh_token.as_ref(),
        &uid,
        &nickname,
        now_ms(),
    );
    Ok(LoginReply::Account(account))
}

#[cfg(test)]
#[path = "baidu_tests.rs"]
mod tests;

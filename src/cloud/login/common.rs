//! 登录状态机公共工具：账号载荷、Cookie / 表单 / JS 语义辅助与入参读取。

use std::collections::BTreeMap;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Map, Value};

use crate::cloud::biz_err;
use crate::cloud::http::{self, Outbound};
pub(super) use crate::cloud::types::CloudReq;
use crate::error::CoreError;

/// 登录状态机统一结果类型：错误直接携带 `(HTTP 状态码, 文案)`。
pub(super) type LResult<T> = Result<T, (i32, String)>;
pub(super) type CookieJar = Vec<(String, String)>;

pub(super) const DESKTOP_WEBVIEW_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

pub(super) fn lerr(msg: impl Into<String>) -> (i32, String) {
    biz_err(msg.into())
}

pub(super) fn net_err(e: CoreError) -> (i32, String) {
    biz_err(e.message)
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(super) fn utf8_b64(s: &str) -> String {
    B64.encode(s.as_bytes())
}

/// Dart `String.substring(0, n)` 的防御版本（长度不足时取全部，对齐 JS substring）。
pub(super) fn prefix_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

pub(super) fn prefix12(s: &str) -> String {
    prefix_chars(s, 12)
}

/// JS `encodeURIComponent` 语义：保留 `A-Za-z0-9-_.!~*'()`，空格 `%20`，
/// 其余 UTF-8 字节大写 `%XX`。
pub(super) fn js_encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Dart/JS `x?.toString()`：null → None；标量 → Some(字符串)。
pub(super) fn js_to_string(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        other => Some(other.to_string()),
    }
}

/// Dart `(x ?? fallback).toString()`（仅 null/missing 走 fallback，空串保留）。
pub(super) fn nullish_default(v: Option<&Value>, fallback: &str) -> String {
    match v.filter(|x| !x.is_null()) {
        Some(x) => js_to_string(x).unwrap_or_default(),
        None => fallback.to_string(),
    }
}

/// Dart `(a ?? b ?? fallback).toString()`。
pub(super) fn nullish_chain(a: Option<&Value>, b: Option<&Value>, fallback: &str) -> String {
    match a
        .filter(|x| !x.is_null())
        .or_else(|| b.filter(|x| !x.is_null()))
    {
        Some(x) => js_to_string(x).unwrap_or_default(),
        None => fallback.to_string(),
    }
}

/// Dart `jsonInt(value, fallback)`：数字截断、字符串 `int.tryParse`。
pub(super) fn json_int_or(v: Option<&Value>, fallback: i64) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(fallback),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(fallback),
        _ => fallback,
    }
}

pub(super) fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

pub(super) fn form_pairs(items: Vec<(&str, String)>) -> Vec<(String, String)> {
    items.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

pub(super) fn as_obj(v: Option<&Value>) -> Option<&Map<String, Value>> {
    v.and_then(Value::as_object)
}

pub(super) fn jar_upsert(jar: &mut CookieJar, key: String, value: String) {
    if let Some(pos) = jar.iter().position(|(k, _)| *k == key) {
        jar[pos].1 = value;
    } else {
        jar.push((key, value));
    }
}

pub(super) fn jar_merge(jar: &mut CookieJar, resp: &Outbound) {
    for (k, v) in resp.set_cookie_pairs() {
        jar_upsert(jar, k, v);
    }
}

pub(super) fn jar_header(jar: &[(String, String)]) -> String {
    http::cookie_header(jar)
}

pub(super) fn map_to_pairs(map: &Map<String, Value>) -> CookieJar {
    map.iter()
        .map(|(k, v)| (k.clone(), js_to_string(v).unwrap_or_default()))
        .collect()
}

pub(super) fn cookies_from_value(v: Option<&Value>) -> CookieJar {
    as_obj(v).map(map_to_pairs).unwrap_or_default()
}

pub(super) fn cred_from_pairs(pairs: Vec<(&str, String)>) -> Value {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert(k.to_string(), Value::String(v));
    }
    Value::Object(map)
}

pub(super) fn account_value(
    provider: &str,
    account_id: &str,
    nickname: &str,
    cred: Value,
    bound_at: i64,
) -> Value {
    json!({
        "provider": provider,
        "accountId": account_id,
        "nickname": nickname,
        "cred": cred,
        "boundAt": bound_at,
    })
}

pub(super) fn account_with_pairs(
    provider: &str,
    account_id: &str,
    nickname: &str,
    pairs: Vec<(&str, String)>,
) -> Value {
    account_value(
        provider,
        account_id,
        nickname,
        cred_from_pairs(pairs),
        now_ms(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginReply {
    Account(Value),
    SmsRequired {
        username: String,
        hint: Option<String>,
    },
    Done,
}

pub(super) fn login_reply_json(reply: LoginReply) -> Value {
    match reply {
        LoginReply::Account(account) => json!({
            "status": "account",
            "account": account,
        }),
        LoginReply::SmsRequired { username, hint } => {
            let mut v = json!({
                "status": "smsRequired",
                "username": username,
            });
            if let Some(h) = hint {
                v["hint"] = Value::String(h);
            }
            v
        }
        LoginReply::Done => json!({ "status": "ok" }),
    }
}

// ── 登录入参读取 ─────────────────────────────────────────

pub(super) fn fields_from_req(req: &CloudReq) -> BTreeMap<String, String> {
    let source = req
        .params
        .get("fields")
        .filter(|v| v.is_object())
        .unwrap_or(&req.params);
    let mut out = BTreeMap::new();
    if let Some(map) = source.as_object() {
        for (k, v) in map {
            out.insert(k.clone(), js_to_string(v).unwrap_or_default());
        }
    }
    out
}

pub(super) fn field_of<'a>(fields: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    fields.get(key).map(String::as_str).unwrap_or("")
}

pub(super) fn captured_from_req(req: &CloudReq) -> (String, CookieJar) {
    let source = req
        .params
        .get("captured")
        .filter(|v| v.is_object())
        .unwrap_or(&req.params);
    let token = source
        .get("token")
        .filter(|v| !v.is_null())
        .and_then(js_to_string)
        .unwrap_or_default();
    let cookies = cookies_from_value(source.get("cookies"));
    (token, cookies)
}

pub(super) fn param_stringish(req: &CloudReq, key: &str) -> String {
    req.params
        .get(key)
        .and_then(js_to_string)
        .unwrap_or_default()
}

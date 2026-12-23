//! 网盘登录状态机（Core 单点）：从桌面 TS providers 下沉的登录/凭据组装逻辑。
//!
//! 所有登录类 op 仍经 `cloud_proxy` 分发，请求/响应契约不变：
//! `{ provider, op, cred: {}, params }` → `{ result: {...} }`。
//!
//! 登录结果载荷（`result`）：
//! - `{ "status": "account", "account": CloudAccount }`：登录完成；
//! - `{ "status": "smsRequired", "username": "...", "hint": "..."? }`：需要短信二次校验；
//! - `{ "status": "ok" }`：无需返回账号的登录子步骤（如重发验证码）。
//!
//! 语义对齐 Mobile 全量版 `packages/xianyu_client_shared/lib/cloud_providers/*.dart`；
//! 日志脱敏沿用 cloud 模块约定：不输出 cred / cookie / token。

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use regex::Regex;
use serde_json::{json, Map, Value};
use url::Url;

use crate::error::CoreError;

use super::auth_crypto;
use super::biz_err;
use super::http::{self, Body, Outbound};
use super::types::{CloudOut, CloudReq};

/// 登录类 op（与业务 op 共用 cloud_proxy 入口，CloudReq::parse 白名单）。
pub const LOGIN_OPS: &[&str] = &[
    "login_with_fields",
    "complete_login",
    "submit_sms_code",
    "resend_device_sms",
    "send_login_sms",
];

pub fn is_login_op(op: &str) -> bool {
    LOGIN_OPS.contains(&op)
}

type LResult<T> = Result<T, (i32, String)>;
type CookieJar = Vec<(String, String)>;

const DESKTOP_WEBVIEW_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const ECLOUD_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const LANZOU_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 16_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/16.6 Mobile/15E148 Safari/604.1";
const PIKPAK_UA: &str = "ANDROID-com.pikcloud.pikpak/1.47.1";
const PIKPAK_CLIENT_ID: &str = "YNxT9w7GMdWvEOKa";
const PAN123_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const BAIDU_MOBILE_UA: &str = "Mozilla/5.0 (Linux; Android 13; M2102K1C) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36";

// ── 通用小工具 ───────────────────────────────────────────

fn lerr(msg: impl Into<String>) -> (i32, String) {
    biz_err(msg.into())
}

fn net_err(e: CoreError) -> (i32, String) {
    biz_err(e.message)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn md5_hex(input: &str) -> String {
    format!("{:x}", md5::compute(input.as_bytes()))
}

fn sha1_hex(input: &str) -> String {
    use sha1::{Digest, Sha1};
    let mut hasher = Sha1::new();
    hasher.update(input.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn utf8_b64(s: &str) -> String {
    B64.encode(s.as_bytes())
}

/// Dart `String.substring(0, n)` 的防御版本（长度不足时取全部，对齐 JS substring）。
fn prefix12(s: &str) -> String {
    s.chars().take(12).collect()
}

/// JS `encodeURIComponent` 语义：保留 `A-Za-z0-9-_.!~*'()`，空格 `%20`，
/// 其余 UTF-8 字节大写 `%XX`。
fn js_encode_uri_component(s: &str) -> String {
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
fn js_to_string(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        other => Some(other.to_string()),
    }
}

/// Dart `(x ?? fallback).toString()`（仅 null/missing 走 fallback，空串保留）。
fn nullish_default(v: Option<&Value>, fallback: &str) -> String {
    match v.filter(|x| !x.is_null()) {
        Some(x) => js_to_string(x).unwrap_or_default(),
        None => fallback.to_string(),
    }
}

/// Dart `(a ?? b ?? fallback).toString()`。
fn nullish_chain(a: Option<&Value>, b: Option<&Value>, fallback: &str) -> String {
    match a
        .filter(|x| !x.is_null())
        .or_else(|| b.filter(|x| !x.is_null()))
    {
        Some(x) => js_to_string(x).unwrap_or_default(),
        None => fallback.to_string(),
    }
}

/// Dart `jsonInt(value, fallback)`：数字截断、字符串 `int.tryParse`。
fn json_int_or(v: Option<&Value>, fallback: i64) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(fallback),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(fallback),
        _ => fallback,
    }
}

fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn form_pairs(items: Vec<(&str, String)>) -> Vec<(String, String)> {
    items.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn as_obj(v: Option<&Value>) -> Option<&Map<String, Value>> {
    v.and_then(Value::as_object)
}

fn jar_upsert(jar: &mut CookieJar, key: String, value: String) {
    if let Some(pos) = jar.iter().position(|(k, _)| *k == key) {
        jar[pos].1 = value;
    } else {
        jar.push((key, value));
    }
}

fn jar_merge(jar: &mut CookieJar, resp: &Outbound) {
    for (k, v) in resp.set_cookie_pairs() {
        jar_upsert(jar, k, v);
    }
}

fn jar_header(jar: &[(String, String)]) -> String {
    http::cookie_header(jar)
}

fn map_to_pairs(map: &Map<String, Value>) -> CookieJar {
    map.iter()
        .map(|(k, v)| (k.clone(), js_to_string(v).unwrap_or_default()))
        .collect()
}

fn cookies_from_value(v: Option<&Value>) -> CookieJar {
    as_obj(v).map(map_to_pairs).unwrap_or_default()
}

fn cred_from_pairs(pairs: Vec<(&str, String)>) -> Value {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert(k.to_string(), Value::String(v));
    }
    Value::Object(map)
}

fn account_value(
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

fn account_with_pairs(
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

fn login_reply_json(reply: LoginReply) -> Value {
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

// ── 登录限频（对齐 Mobile HttpLoginGate）────────────────

const MIN_INTERVAL_MS: i64 = 30 * 1000;
const MAX_BACKOFF_MS: i64 = 10 * 60 * 1000;

fn wait_ms_from(failures: u32, elapsed_ms: i64) -> i64 {
    // 首次失败不退避（手滑输错只等最小间隔）；从第二次失败开始翻倍，封顶 10 分钟。
    let shift = if failures <= 1 {
        0
    } else {
        (failures - 1).min(4)
    };
    let backoff = MIN_INTERVAL_MS
        .saturating_mul(1i64 << shift)
        .min(MAX_BACKOFF_MS);
    let remain = backoff - elapsed_ms;
    if remain > 0 {
        remain
    } else {
        0
    }
}

#[derive(Default)]
struct GateState {
    last_attempt: Option<Instant>,
    failures: u32,
}

fn gate_map() -> &'static Mutex<HashMap<String, GateState>> {
    static GATE: OnceLock<Mutex<HashMap<String, GateState>>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn gate_lock() -> MutexGuard<'static, HashMap<String, GateState>> {
    gate_map()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn gate_ensure_allowed(provider: &str) -> LResult<()> {
    let guard = gate_lock();
    if let Some(state) = guard.get(provider) {
        if let Some(last) = state.last_attempt {
            let elapsed = i64::try_from(last.elapsed().as_millis()).unwrap_or(i64::MAX);
            let wait = wait_ms_from(state.failures, elapsed);
            if wait > 0 {
                return Err(lerr(format!(
                    "操作过于频繁，请 {} 秒后再试",
                    wait / 1000 + 1
                )));
            }
        }
    }
    Ok(())
}

fn gate_record_attempt(provider: &str) {
    gate_lock()
        .entry(provider.to_string())
        .or_default()
        .last_attempt = Some(Instant::now());
}

fn gate_record_failure(provider: &str) {
    gate_lock()
        .entry(provider.to_string())
        .or_default()
        .failures += 1;
}

fn gate_record_success(provider: &str) {
    gate_lock().remove(provider);
}

// ── 登录 HTTP（对齐 Dart cloud_http / app_http 手动重定向）──

fn same_origin(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (Url::parse(a), Url::parse(b)) else {
        return false;
    };
    ua.scheme().eq_ignore_ascii_case(ub.scheme())
        && ua
            .host_str()
            .map(str::to_ascii_lowercase)
            .eq(&ub.host_str().map(str::to_ascii_lowercase))
        && ua.port_or_known_default() == ub.port_or_known_default()
}

fn safe_redirect_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(k, _)| {
            matches!(
                k.to_ascii_lowercase().as_str(),
                "user-agent" | "accept" | "accept-language"
            )
        })
        .cloned()
        .collect()
}

async fn request_follow(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<Body>,
) -> LResult<Outbound> {
    const MAX_REDIRECTS: usize = 5;
    let mut current = url.to_string();
    let mut method = method.to_ascii_uppercase();
    let mut body = body;
    let mut hop_headers = headers.to_vec();
    let mut redirect_cookies: Vec<String> = Vec::new();

    for hop in 0..=MAX_REDIRECTS {
        let resp = http::request(&method, &current, &hop_headers, body.as_ref())
            .await
            .map_err(net_err)?;
        if !(300..400).contains(&resp.status) {
            let mut out = resp;
            let mut all = redirect_cookies;
            all.append(&mut out.set_cookies);
            out.set_cookies = all;
            return Ok(out);
        }
        redirect_cookies.extend(resp.set_cookies.iter().cloned());
        let Some(loc) = resp.location().filter(|l| !l.is_empty()) else {
            return Err(lerr(format!(
                "网络请求失败: 重定向缺少 Location: {current}"
            )));
        };
        if hop == MAX_REDIRECTS {
            return Err(lerr(format!("网络请求失败: 重定向次数超限: {current}")));
        }
        if resp.status == 303 || (resp.status == 302 && method.as_str() != "GET") {
            method = "GET".to_string();
            body = None;
        }
        let next = Url::parse(&current)
            .and_then(|base| base.join(&loc))
            .map(|u| u.to_string())
            .map_err(|_| lerr(format!("网络请求失败: 重定向地址无效: {loc}")))?;
        let changed = !same_origin(&current, &next);
        let downgrade = Url::parse(&current)
            .map(|u| u.scheme().eq_ignore_ascii_case("https"))
            .unwrap_or(false)
            && Url::parse(&next)
                .map(|u| !u.scheme().eq_ignore_ascii_case("https"))
                .unwrap_or(true);
        if changed && body.is_some() && method.as_str() != "GET" && method.as_str() != "HEAD" {
            return Err(lerr(format!(
                "网络请求失败: 拒绝跨源重定向携带请求体: {next}"
            )));
        }
        if changed || downgrade {
            hop_headers = safe_redirect_headers(&hop_headers);
        }
        current = next;
    }
    Err(lerr(format!("网络请求失败: 请求未完成: {url}")))
}

async fn get_follow(url: &str, headers: &[(String, String)]) -> LResult<Outbound> {
    request_follow("GET", url, headers, None).await
}

async fn post_form(
    url: &str,
    headers: &[(String, String)],
    form: Vec<(String, String)>,
) -> LResult<Outbound> {
    request_follow("POST", url, headers, Some(Body::Form(form))).await
}

async fn post_json(url: &str, headers: &[(String, String)], body: Value) -> LResult<Outbound> {
    request_follow("POST", url, headers, Some(Body::Json(body))).await
}

async fn post_raw(url: &str, headers: &[(String, String)], body: String) -> LResult<Outbound> {
    request_follow("POST", url, headers, Some(Body::Raw(body))).await
}

fn resp_json_map(resp: &Outbound) -> LResult<Map<String, Value>> {
    let v: Value = serde_json::from_str(&resp.body).map_err(|_| lerr("接口返回格式异常"))?;
    match v {
        Value::Object(m) => Ok(m),
        _ => Err(lerr("接口返回格式异常")),
    }
}

fn resolve_url(base: &str, location: &str) -> LResult<String> {
    Url::parse(base)
        .and_then(|u| u.join(location))
        .map(|u| u.to_string())
        .map_err(|_| lerr(format!("网络请求失败: 重定向地址无效: {location}")))
}

// ── 登录入参读取 ─────────────────────────────────────────

fn fields_from_req(req: &CloudReq) -> BTreeMap<String, String> {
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

fn field_of<'a>(fields: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    fields.get(key).map(String::as_str).unwrap_or("")
}

fn captured_from_req(req: &CloudReq) -> (String, CookieJar) {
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

fn param_stringish(req: &CloudReq, key: &str) -> String {
    req.params
        .get(key)
        .and_then(js_to_string)
        .unwrap_or_default()
}

// ── 天翼 189 ─────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
struct EcloudAppConf {
    app_key: String,
    page_key: String,
    account_type: String,
    return_url: String,
    mail_suffix: String,
    client_type: String,
    is_oauth2: String,
    state: String,
    param_id: String,
}

#[derive(Clone)]
struct EcloudSmsSession {
    jar: CookieJar,
    login_url: String,
    lt: String,
    req_id: String,
    mobile_enc: String,
    conf: EcloudAppConf,
    pre: String,
    mod_hex: String,
    exp_hex: String,
    username: String,
}

struct EcloudLoginEntry {
    jar: CookieJar,
    login_url: String,
    lt: String,
    req_id: String,
    app_id: String,
}

fn ecloud_pending() -> &'static Mutex<HashMap<String, EcloudSmsSession>> {
    static PENDING: OnceLock<Mutex<HashMap<String, EcloudSmsSession>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ecloud_pending_lock() -> MutexGuard<'static, HashMap<String, EcloudSmsSession>> {
    ecloud_pending()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn ecloud_read_conf(data: &Map<String, Value>, app_id: &str) -> EcloudAppConf {
    EcloudAppConf {
        app_key: nullish_default(data.get("appKey"), app_id),
        page_key: nullish_default(data.get("pageKey"), ""),
        account_type: nullish_default(data.get("accountType"), "01"),
        return_url: nullish_default(data.get("returnUrl"), ""),
        mail_suffix: nullish_default(data.get("mailSuffix"), "@189.cn"),
        client_type: nullish_default(data.get("clientType"), "100"),
        is_oauth2: nullish_default(data.get("isOauth2"), "true").to_lowercase(),
        state: nullish_default(data.get("state"), ""),
        param_id: nullish_default(data.get("paramId"), ""),
    }
}

fn ecloud_entry_from_url(last: &str) -> LResult<(String, String, String)> {
    let uri = Url::parse(last).map_err(|_| lerr("登录服务不可用"))?;
    let mut lt = String::new();
    let mut req_id = String::new();
    let mut app_id = String::new();
    for (k, v) in uri.query_pairs() {
        match k.as_ref() {
            "lt" => lt = v.into_owned(),
            "reqId" => req_id = v.into_owned(),
            "appId" => app_id = v.into_owned(),
            _ => {}
        }
    }
    if lt.is_empty() || req_id.is_empty() {
        return Err(lerr("登录服务不可用"));
    }
    Ok((lt, req_id, app_id))
}

fn ecloud_session_headers(login_url: &str, lt: &str, req_id: &str) -> Vec<(String, String)> {
    headers(&[
        ("User-Agent", ECLOUD_UA),
        ("lt", lt),
        ("reqid", req_id),
        ("Referer", login_url),
        ("Origin", "https://open.e.189.cn"),
    ])
}

fn ecloud_headers_with_cookie(
    login_url: &str,
    lt: &str,
    req_id: &str,
    jar: &CookieJar,
) -> Vec<(String, String)> {
    let mut h = ecloud_session_headers(login_url, lt, req_id);
    h.push(("Cookie".to_string(), jar_header(jar)));
    h
}

async fn ecloud_hop_get(url: &str, jar: &mut CookieJar, referer: &str) -> LResult<Option<String>> {
    let mut h = headers(&[("User-Agent", ECLOUD_UA), ("Referer", referer)]);
    let host_allowed = Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .map(|h| h == "189.cn" || h.ends_with(".189.cn"))
        .unwrap_or(false);
    if host_allowed {
        let cookie = jar_header(jar);
        if !cookie.is_empty() {
            h.push(("Cookie".to_string(), cookie));
        }
    }
    let resp = http::request("GET", url, &h, None).await.map_err(net_err)?;
    jar_merge(jar, &resp);
    Ok(resp.location().filter(|s| !s.is_empty()))
}

async fn ecloud_open_login_page() -> LResult<EcloudLoginEntry> {
    let mut url = "https://cloud.189.cn/api/portal/loginUrl.action?redirectURL=https%3A%2F%2Fcloud.189.cn%2Fmain.action".to_string();
    let mut jar: CookieJar = Vec::new();
    let mut last = url.clone();
    for _ in 0..8 {
        last = url.clone();
        let loc = ecloud_hop_get(&url, &mut jar, "https://cloud.189.cn/").await?;
        match loc {
            Some(l) if !l.is_empty() => url = resolve_url(&url, &l)?,
            _ => break,
        }
    }
    let (lt, req_id, app_id) = ecloud_entry_from_url(&last)?;
    Ok(EcloudLoginEntry {
        jar,
        login_url: last,
        lt,
        req_id,
        app_id,
    })
}

async fn ecloud_exchange_portal_session(jar: &mut CookieJar, return_url: &str) -> LResult<String> {
    if return_url.is_empty() {
        return Ok(jar_header(jar));
    }
    let mut url = return_url.to_string();
    for _ in 0..8 {
        let loc = ecloud_hop_get(&url, jar, "https://cloud.189.cn/").await?;
        match loc {
            Some(l) if !l.is_empty() => url = resolve_url(&url, &l)?,
            _ => break,
        }
    }
    Ok(jar_header(jar))
}

fn ecloud_account(username: &str, cookie: String) -> Value {
    // accountId 固定取手机号：userId 仅部分响应携带，会导致同号重复建账。
    account_with_pairs("ecloud189", username, username, vec![("cookie", cookie)])
}

async fn ecloud_send_device_sms(session: &EcloudSmsSession) -> LResult<()> {
    let h = ecloud_headers_with_cookie(
        &session.login_url,
        &session.lt,
        &session.req_id,
        &session.jar,
    );
    let resp = post_form(
        "https://open.e.189.cn/api/logbox/oauth2/sendSmsCodeForSecondAuth.do",
        &h,
        form_pairs(vec![
            ("mobile", session.mobile_enc.clone()),
            ("appKey", session.conf.app_key.clone()),
        ]),
    )
    .await?;
    if !resp.is_ok() {
        return Err(lerr("验证码发送失败"));
    }
    let body = resp_json_map(&resp)?;
    let result = json_int_or(body.get("result"), -1);
    if result != 0 {
        return Err(lerr(nullish_default(body.get("msg"), "验证码发送失败")));
    }
    Ok(())
}

async fn ecloud_submit_device_auth(
    session: &EcloudSmsSession,
    sms_code: &str,
) -> LResult<LoginReply> {
    let rsa_user =
        auth_crypto::rsa_pkcs1_encrypt_hex(&session.username, &session.mod_hex, &session.exp_hex)
            .map_err(|_| lerr("登录服务不可用"))?;
    let rsa_code = auth_crypto::rsa_pkcs1_encrypt_hex(sms_code, &session.mod_hex, &session.exp_hex)
        .map_err(|_| lerr("登录服务不可用"))?;
    let h = ecloud_headers_with_cookie(
        &session.login_url,
        &session.lt,
        &session.req_id,
        &session.jar,
    );
    let resp = post_form(
        "https://open.e.189.cn/api/logbox/oauth2/submitForSecondAuth.do",
        &h,
        form_pairs(vec![
            ("mobile", session.mobile_enc.clone()),
            ("appKey", session.conf.app_key.clone()),
            ("userName", format!("{}{}", session.pre, rsa_user)),
            ("epd", format!("{}{}", session.pre, rsa_code)),
            ("accountType", session.conf.account_type.clone()),
            (
                "returnUrl",
                js_encode_uri_component(&session.conf.return_url),
            ),
            ("isOauth2", session.conf.is_oauth2.clone()),
            ("cb_SaveName", "3".to_string()),
            ("state", session.conf.state.clone()),
            ("paramId", session.conf.param_id.clone()),
        ]),
    )
    .await?;
    if !resp.is_ok() {
        return Err(lerr("验证码校验失败"));
    }
    let body = resp_json_map(&resp)?;
    let result = json_int_or(body.get("result"), -1);
    if result != 0 {
        return Err(lerr(nullish_default(body.get("msg"), "验证码错误")));
    }
    let to_url = nullish_default(body.get("toUrl"), "");
    let mut jar = session.jar.clone();
    let cookie = ecloud_exchange_portal_session(&mut jar, &to_url).await?;
    Ok(LoginReply::Account(ecloud_account(
        &session.username,
        cookie,
    )))
}

async fn ecloud_password_login(username: &str, password: &str) -> LResult<LoginReply> {
    // 1. loginUrl.action → 302 跳链逐跳收 Cookie，落点取 lt/reqId/appId。
    let entry = ecloud_open_login_page().await?;
    let mut jar = entry.jar.clone();
    let base = ecloud_session_headers(&entry.login_url, &entry.lt, &entry.req_id);

    // 2. appConf → 页面参数（initData，登录全程复用）。
    let mut h = base.clone();
    h.push(("Cookie".to_string(), jar_header(&jar)));
    let conf_resp = post_form(
        "https://open.e.189.cn/api/logbox/oauth2/appConf.do",
        &h,
        form_pairs(vec![
            ("version", "2.0".to_string()),
            ("appKey", entry.app_id.clone()),
        ]),
    )
    .await?;
    if !conf_resp.is_ok() {
        return Err(lerr("登录服务不可用"));
    }
    let conf_json = resp_json_map(&conf_resp)?;
    let acd = match as_obj(conf_json.get("data")) {
        Some(map) if !map.is_empty() => map.clone(),
        _ => return Err(lerr("登录服务不可用")),
    };
    jar_merge(&mut jar, &conf_resp);
    let conf = ecloud_read_conf(&acd, &entry.app_id);

    // 3. encryptConf → pre 前缀 + pubKey（base64 SPKI）。
    let mut h = base.clone();
    h.push(("Cookie".to_string(), jar_header(&jar)));
    let ec_resp = post_form(
        "https://open.e.189.cn/api/logbox/config/encryptConf.do",
        &h,
        form_pairs(vec![("appId", entry.app_id.clone())]),
    )
    .await?;
    if !ec_resp.is_ok() {
        return Err(lerr("登录服务不可用"));
    }
    let ec_json = resp_json_map(&ec_resp)?;
    let ecd = as_obj(ec_json.get("data"));
    let pre = nullish_default(ecd.and_then(|m| m.get("pre")), "{RSA}");
    let pub_key = nullish_default(ecd.and_then(|m| m.get("pubKey")), "");
    if pub_key.is_empty() {
        return Err(lerr("登录服务不可用"));
    }
    jar_merge(&mut jar, &ec_resp);
    let (mod_hex, exp_hex) =
        auth_crypto::parse_spki_public_key(&pub_key).ok_or_else(|| lerr("登录服务不可用"))?;

    // 4. loginSubmit（密码字段为 epd，RSA hex + pre，returnUrl 编码）。
    let rsa_user = auth_crypto::rsa_pkcs1_encrypt_hex(username, &mod_hex, &exp_hex)
        .map_err(|_| lerr("登录服务不可用"))?;
    let rsa_pass = auth_crypto::rsa_pkcs1_encrypt_hex(password, &mod_hex, &exp_hex)
        .map_err(|_| lerr("登录服务不可用"))?;
    let mut h = base.clone();
    h.push(("Cookie".to_string(), jar_header(&jar)));
    let resp = post_form(
        "https://open.e.189.cn/api/logbox/oauth2/loginSubmit.do",
        &h,
        form_pairs(vec![
            ("version", "v2.0".to_string()),
            ("apToken", String::new()),
            ("appKey", conf.app_key.clone()),
            ("pageKey", conf.page_key.clone()),
            ("accountType", conf.account_type.clone()),
            ("userName", format!("{pre}{rsa_user}")),
            ("epd", format!("{pre}{rsa_pass}")),
            ("captchaType", String::new()),
            ("validateCode", String::new()),
            ("smsValidateCode", String::new()),
            ("captchaToken", String::new()),
            ("returnUrl", js_encode_uri_component(&conf.return_url)),
            ("mailSuffix", conf.mail_suffix.clone()),
            ("dynamicCheck", "FALSE".to_string()),
            ("clientType", conf.client_type.clone()),
            ("cb_SaveName", "3".to_string()),
            ("isOauth2", conf.is_oauth2.clone()),
            ("state", conf.state.clone()),
            ("paramId", conf.param_id.clone()),
        ]),
    )
    .await?;
    jar_merge(&mut jar, &resp);
    if !resp.is_ok() {
        return Err(lerr("登录失败"));
    }
    let body = resp_json_map(&resp)?;
    let result = json_int_or(body.get("result"), -1);
    let to_url = nullish_default(body.get("toUrl"), "");

    // 新客户端强制设备短信二次校验：暂存会话，发码由 UI 弹窗手动触发。
    if result == -133 {
        let mobile_enc = nullish_default(body.get("mobile"), "");
        if mobile_enc.is_empty() {
            return Err(lerr(nullish_default(body.get("msg"), "需要设备验证")));
        }
        let session = EcloudSmsSession {
            jar,
            login_url: entry.login_url,
            lt: entry.lt,
            req_id: entry.req_id,
            mobile_enc,
            conf,
            pre,
            mod_hex,
            exp_hex,
            username: username.to_string(),
        };
        ecloud_pending_lock().insert(username.to_string(), session);
        return Ok(LoginReply::SmsRequired {
            username: username.to_string(),
            hint: None,
        });
    }
    if result != 0 {
        return Err(lerr(nullish_default(body.get("msg"), "账号或密码错误")));
    }

    // 5. toUrl → PC 会话（302 跳转链逐跳收 Cookie）。
    let cookie = ecloud_exchange_portal_session(&mut jar, &to_url).await?;
    Ok(LoginReply::Account(ecloud_account(username, cookie)))
}

async fn ecloud_login_with_fields(fields: &BTreeMap<String, String>) -> LResult<LoginReply> {
    let username = field_of(fields, "username").trim().to_string();
    let password = field_of(fields, "password");
    if username.is_empty() || password.is_empty() {
        return Err(lerr("请填写手机号和密码"));
    }
    gate_ensure_allowed("ecloud189")?;
    gate_record_attempt("ecloud189");
    match ecloud_password_login(&username, password).await {
        Ok(reply @ LoginReply::Account(_)) => {
            gate_record_success("ecloud189");
            Ok(reply)
        }
        Ok(reply) => Ok(reply),
        Err(e) => {
            gate_record_failure("ecloud189");
            Err(e)
        }
    }
}

async fn ecloud_submit_sms_code(req: &CloudReq) -> LResult<LoginReply> {
    let username = param_stringish(req, "username");
    let mut sms_code = param_stringish(req, "smsCode");
    if sms_code.is_empty() {
        sms_code = param_stringish(req, "code");
    }
    let pending = ecloud_pending_lock().get(&username).cloned();
    let Some(session) = pending else {
        return Err(lerr("登录会话已失效，请重新登录"));
    };
    match ecloud_submit_device_auth(&session, &sms_code).await {
        Ok(reply) => {
            ecloud_pending_lock().remove(&username);
            gate_record_success("ecloud189");
            Ok(reply)
        }
        Err(e) => {
            gate_record_failure("ecloud189");
            Err(e)
        }
    }
}

async fn ecloud_resend_device_sms(req: &CloudReq) -> LResult<LoginReply> {
    let username = param_stringish(req, "username");
    let pending = ecloud_pending_lock().get(&username).cloned();
    let Some(session) = pending else {
        return Err(lerr("登录会话已失效，请重新登录"));
    };
    ecloud_send_device_sms(&session).await?;
    Ok(LoginReply::Done)
}

// ── 移动云盘 139 ─────────────────────────────────────────

const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

#[derive(Clone)]
struct Mobile139SmsSession {
    aes_key: String,
    skey: String,
    random: Option<String>,
    phone: Option<String>,
}

fn mobile139_pending() -> &'static Mutex<Option<Mobile139SmsSession>> {
    static PENDING: OnceLock<Mutex<Option<Mobile139SmsSession>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(None))
}

fn rand_alnum(n: usize) -> LResult<String> {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).map_err(|_| lerr("随机源不可用"))?;
    Ok(buf
        .iter()
        .map(|b| ALNUM[(*b as usize) % ALNUM.len()] as char)
        .collect())
}

/// mcloud-sign：MD5(MD5(b64(encodeURIComponent(body) 字符排序)) + MD5("ts:msgId")) 大写。
fn mcloud_sign(body: &str, ts: &str, msg_id: &str) -> String {
    let encoded = js_encode_uri_component(body);
    let mut chars: Vec<char> = encoded.chars().collect();
    chars.sort_unstable();
    let sorted: String = chars.into_iter().collect();
    let r = md5_hex(&utf8_b64(&sorted));
    let l = md5_hex(&format!("{ts}:{msg_id}"));
    md5_hex(&format!("{r}{l}")).to_ascii_uppercase()
}

fn mobile139_parse_auth_json(raw: &str) -> Option<Map<String, Value>> {
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) {
        return Some(map);
    }
    if raw.contains("\\\"") {
        let wrapped = format!("\"{raw}\"");
        if let Ok(Value::String(decoded)) = serde_json::from_str::<Value>(&wrapped) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&decoded) {
                return Some(map);
            }
        }
    }
    None
}

fn mobile139_valid_basic(v: &str) -> bool {
    let Some(b64) = v.strip_prefix("Basic ") else {
        return false;
    };
    let Some(bytes) = B64.decode(b64).ok() else {
        return false;
    };
    let Ok(decoded) = String::from_utf8(bytes) else {
        return false;
    };
    if !decoded.starts_with("pc:") {
        return false;
    }
    let segs: Vec<&str> = decoded.split(':').collect();
    segs.len() >= 3 && segs[2].split('|').count() >= 4
}

fn mobile139_account_from_authorization(authorization: &str) -> Value {
    let mut nickname = "移动云盘".to_string();
    if let Some(bytes) = B64.decode(authorization).ok() {
        if let Ok(decoded) = String::from_utf8(bytes) {
            let segs: Vec<&str> = decoded.split(':').collect();
            if segs.len() >= 2 {
                let phone = segs[1];
                let count = phone.chars().count();
                if count >= 7 {
                    let first: String = phone.chars().take(3).collect();
                    let last: String = phone.chars().skip(count - 4).collect();
                    nickname = format!("{first}****{last}");
                }
            }
        }
    }
    let account_id = prefix12(&md5_hex(authorization));
    account_with_pairs(
        "mobile139",
        &account_id,
        &nickname,
        vec![("authorization", authorization.to_string())],
    )
}

fn mobile139_account_from_auth(auth: &str) -> LResult<Value> {
    let authorization = auth
        .strip_prefix("Basic ")
        .ok_or_else(|| lerr("未捕获到登录凭据，请重新登录"))?;
    Ok(mobile139_account_from_authorization(authorization))
}

async fn mobile139_post_auth(
    session: Option<&Mobile139SmsSession>,
    url: &str,
    payload: &str,
) -> LResult<Map<String, Value>> {
    let body = match session {
        None => payload.to_string(),
        Some(s) => {
            let encrypted = auth_crypto::aes_ecb_pkcs7_encrypt_b64(payload, &s.aes_key)
                .map_err(|_| lerr("登录服务不可用"))?;
            format!("{{\"encryptMsg\":\"{encrypted}\"}}")
        }
    };
    let ts = now_ms().to_string();
    let msg_id = rand_alnum(16)?;
    let sign = mcloud_sign(&body, &ts, &msg_id);
    let mut h = headers(&[
        ("Content-Type", "application/json;charset=UTF-8"),
        ("CMS-DEVICE", "default"),
        ("x-yun-channel-source", "10000034"),
        ("x-huawei-channelSrc", "10000034"),
        ("x-m4c-caller", "PC"),
        ("x-m4c-src", "10002"),
        ("x-inner-ntwk", "2"),
        ("mcloud-route", "001"),
        ("mcloud-version", "7.18.1"),
        ("mcloud-channel", "1000101"),
        ("mcloud-client", "10701"),
        ("Referer", "https://yun.139.com/w/"),
        ("Origin", "https://yun.139.com"),
    ]);
    h.push(("mcloud-sign".to_string(), format!("{ts},{msg_id},{sign}")));
    if let Some(s) = session {
        h.push(("mcloud-skey".to_string(), s.skey.clone()));
    }
    let resp = post_raw(url, &h, body).await?;
    let map = resp_json_map(&resp)?;
    if map.get("success") != Some(&Value::Bool(true)) {
        let msg = nullish_default(map.get("message"), "");
        return Err(lerr(if msg.is_empty() {
            "登录服务不可用"
        } else {
            &msg
        }));
    }
    Ok(map)
}

async fn mobile139_open_session() -> LResult<Mobile139SmsSession> {
    let resp = mobile139_post_auth(
        None,
        "https://yun.139.com/orchestration/auth-rebuild/key/v1.0/getRsaPublicKey",
        "{}",
    )
    .await?;
    let data = as_obj(resp.get("data"));
    let pub_key = match data.and_then(|m| m.get("publicKey")) {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        _ => return Err(lerr("登录服务不可用")),
    };
    let (mod_hex, exp_hex) =
        auth_crypto::parse_spki_public_key(&pub_key).ok_or_else(|| lerr("登录服务不可用"))?;
    let aes_key = rand_alnum(16)?;
    let skey = auth_crypto::rsa_pkcs1_encrypt_b64(&aes_key, &mod_hex, &exp_hex)
        .map_err(|_| lerr("登录服务不可用"))?;
    Ok(Mobile139SmsSession {
        aes_key,
        skey,
        random: None,
        phone: None,
    })
}

fn mobile139_token_from_response(resp: &Map<String, Value>) -> String {
    let data = as_obj(resp.get("data"));
    nullish_chain(
        data.and_then(|m| m.get("token")),
        data.and_then(|m| m.get("authToken")),
        "",
    )
}

async fn mobile139_login_by_password(phone: &str, password: &str) -> LResult<LoginReply> {
    let session = mobile139_open_session().await?;
    let dyc_pwd = sha1_hex(password).to_ascii_uppercase();
    let payload = format!(
        "{{\"dycPwd\":\"{dyc_pwd}\",\"loginStyle\":\"passPwd\",\"ifOpenAccount\":1,\"verType\":1,\"clientEnv\":\"3\",\"setCookie\":0,\"account\":\"{phone}\"}}"
    );
    let resp = mobile139_post_auth(
        Some(&session),
        "https://yun.139.com/orchestration/auth-rebuild/permission/v1.0/login",
        &payload,
    )
    .await?;
    let token = mobile139_token_from_response(&resp);
    if token.is_empty() {
        return Err(lerr("登录未返回凭据，请重试"));
    }
    let auth = format!("Basic {}", utf8_b64(&format!("pc:{phone}:{token}")));
    Ok(LoginReply::Account(mobile139_account_from_auth(&auth)?))
}

async fn mobile139_login_with_fields(fields: &BTreeMap<String, String>) -> LResult<LoginReply> {
    let phone = field_of(fields, "phone").trim().to_string();
    if phone.chars().count() != 11 {
        return Err(lerr("请输入11位手机号"));
    }
    let password = field_of(fields, "password").trim().to_string();
    if !password.is_empty() {
        gate_ensure_allowed("mobile139")?;
        gate_record_attempt("mobile139");
        return match mobile139_login_by_password(&phone, &password).await {
            Ok(reply @ LoginReply::Account(_)) => {
                gate_record_success("mobile139");
                Ok(reply)
            }
            Ok(reply) => Ok(reply),
            Err(e) => {
                gate_record_failure("mobile139");
                Err(e)
            }
        };
    }
    gate_ensure_allowed("mobile139")?;
    let mut session = mobile139_open_session().await?;
    session.phone = Some(phone.clone());
    *mobile139_pending()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(session);
    // 会话先行（加密握手可复用），发码推迟到弹窗“发送验证码”。
    Ok(LoginReply::SmsRequired {
        username: phone.clone(),
        hint: Some(format!("验证码将发送至 {phone}")),
    })
}

async fn mobile139_send_sms(phone: &str) -> LResult<String> {
    let session = {
        let guard = mobile139_pending()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(s) = guard.clone() else {
            return Err(lerr("登录会话已失效，请重新登录"));
        };
        if s.phone.as_deref() != Some(phone) {
            return Err(lerr("登录会话已失效，请重新登录"));
        }
        s
    };
    let payload = format!("{{\"account\":\"{phone}\",\"reqType\":\"1\",\"mode\":0}}");
    let resp = mobile139_post_auth(
        Some(&session),
        "https://yun.139.com/orchestration/auth-rebuild/sms/v1.0/getSmsVerifyCode",
        &payload,
    )
    .await?;
    let mode = nullish_default(resp.get("mode"), "0");
    if mode != "0" {
        return Err(lerr("验证码获取过于频繁，请稍后再试或改用网页登录"));
    }
    Ok(nullish_default(resp.get("random"), ""))
}

async fn mobile139_submit_sms_code(req: &CloudReq) -> LResult<LoginReply> {
    let username = param_stringish(req, "username");
    let code = param_stringish(req, "smsCode").trim().to_string();
    let session = {
        let guard = mobile139_pending()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.clone() {
            Some(s) if s.phone.as_deref() == Some(username.as_str()) => s,
            _ => return Err(lerr("登录会话已失效，请重新登录")),
        }
    };
    if session.random.as_deref().unwrap_or("").is_empty() {
        return Err(lerr("登录会话已失效，请重新登录"));
    }
    if code.is_empty() {
        return Err(lerr("请输入短信验证码"));
    }
    let random = session.random.clone().unwrap_or_default();
    let payload = format!(
        "{{\"account\":\"{username}\",\"random\":\"{random}\",\"verifyCode\":\"{code}\",\"recordID\":\"\",\"reqType\":\"1\",\"setCookie\":0}}"
    );
    let result = mobile139_post_auth(
        Some(&session),
        "https://yun.139.com/orchestration/auth-rebuild/sms/v1.0/verifySmsCode",
        &payload,
    )
    .await;
    let resp = match result {
        Ok(r) => r,
        Err(e) => {
            gate_record_failure("mobile139");
            return Err(e);
        }
    };
    let token = mobile139_token_from_response(&resp);
    if token.is_empty() {
        gate_record_failure("mobile139");
        return Err(lerr("登录未返回凭据，请重试"));
    }
    {
        let mut guard = mobile139_pending()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = None;
    }
    gate_record_success("mobile139");
    let auth = format!("Basic {}", utf8_b64(&format!("pc:{username}:{token}")));
    Ok(LoginReply::Account(mobile139_account_from_auth(&auth)?))
}

async fn mobile139_resend_device_sms(req: &CloudReq) -> LResult<LoginReply> {
    let username = param_stringish(req, "username");
    let session_exists = {
        let guard = mobile139_pending()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .as_ref()
            .map(|s| s.phone.as_deref() == Some(username.as_str()))
            .unwrap_or(false)
    };
    if !session_exists {
        return Err(lerr("登录会话已失效，请重新登录"));
    }
    gate_ensure_allowed("mobile139")?;
    match mobile139_send_sms(&username).await {
        Ok(random) => {
            {
                let mut guard = mobile139_pending()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(s) = guard.as_mut() {
                    if s.phone.as_deref() == Some(username.as_str()) {
                        s.random = Some(random);
                    }
                }
            }
            gate_record_attempt("mobile139");
            Ok(LoginReply::Done)
        }
        Err(e) => {
            gate_record_failure("mobile139");
            Err(e)
        }
    }
}

fn safe_decode_cookie(v: &str) -> String {
    urlencoding::decode(v)
        .map(|decoded| decoded.into_owned())
        .unwrap_or_else(|_| v.to_string())
}

fn mobile139_complete_login(req: &CloudReq) -> LResult<LoginReply> {
    let (token, cookies) = captured_from_req(req);
    let mut auth = String::new();
    if !token.is_empty() {
        if let Some(parsed) = mobile139_parse_auth_json(&token) {
            auth = nullish_default(parsed.get("auth"), "");
        }
    }
    if !mobile139_valid_basic(&auth) {
        let c = cookies
            .iter()
            .find(|(k, _)| k == "authorization")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let dec = if c.is_empty() {
            String::new()
        } else {
            safe_decode_cookie(&c)
        };
        auth = if mobile139_valid_basic(&c) {
            c
        } else if mobile139_valid_basic(&dec) {
            dec
        } else {
            String::new()
        };
    }
    if !mobile139_valid_basic(&auth) {
        return Err(lerr("未捕获到登录凭据，请重新登录"));
    }
    let authorization = auth
        .strip_prefix("Basic ")
        .ok_or_else(|| lerr("未捕获到登录凭据，请重新登录"))?;
    let cookie = jar_header(&cookies);
    let account = mobile139_account_from_authorization(authorization);
    let account_id = account["accountId"].as_str().unwrap_or("").to_string();
    let nickname = account["nickname"].as_str().unwrap_or("").to_string();
    let mut cred = Map::new();
    cred.insert(
        "authorization".to_string(),
        Value::String(authorization.to_string()),
    );
    if !cookie.is_empty() {
        cred.insert("cookie".to_string(), Value::String(cookie));
    }
    Ok(LoginReply::Account(account_value(
        "mobile139",
        &account_id,
        &nickname,
        Value::Object(cred),
        now_ms(),
    )))
}

// ── PikPak / 123 / 蓝奏（HTTP 账密）───────────────────────

async fn pikpak_login_with_fields(fields: &BTreeMap<String, String>) -> LResult<LoginReply> {
    let email = field_of(fields, "username").trim().to_string();
    let password = field_of(fields, "password");
    if email.is_empty() || password.is_empty() {
        return Err(lerr("请填写邮箱和密码"));
    }
    gate_ensure_allowed("pikpak")?;
    gate_record_attempt("pikpak");
    let result = async {
        let resp = post_json(
            &format!("https://user.mypikpak.com/v1/auth/signin?client_id={PIKPAK_CLIENT_ID}"),
            &headers(&[
                ("User-Agent", PIKPAK_UA),
                ("Content-Type", "application/json"),
                ("x-device-id", &uuid::Uuid::new_v4().to_string()),
            ]),
            json!({
                "username": email,
                "password": md5_hex(password),
                "client_id": PIKPAK_CLIENT_ID,
            }),
        )
        .await?;
        if !resp.is_ok() {
            return Err(lerr("登录失败"));
        }
        let body = resp_json_map(&resp)?;
        let access_token = nullish_default(body.get("access_token"), "");
        let refresh_token = nullish_default(body.get("refresh_token"), "");
        if access_token.is_empty() {
            let msg = nullish_chain(
                body.get("error_description"),
                body.get("error"),
                "账号或密码错误",
            );
            return Err(lerr(msg));
        }
        let user_id = nullish_default(body.get("sub"), "");
        let account_id = if user_id.is_empty() {
            prefix12(&md5_hex(&email))
        } else {
            user_id.clone()
        };
        Ok(LoginReply::Account(account_with_pairs(
            "pikpak",
            &account_id,
            &email,
            vec![
                ("accessToken", access_token),
                ("refreshToken", refresh_token),
                ("userId", user_id),
            ],
        )))
    }
    .await;
    match result {
        Ok(reply) => {
            gate_record_success("pikpak");
            Ok(reply)
        }
        Err(e) => {
            gate_record_failure("pikpak");
            Err(e)
        }
    }
}

async fn pan123_login_with_fields(fields: &BTreeMap<String, String>) -> LResult<LoginReply> {
    let passport = field_of(fields, "passport").trim().to_string();
    let password = field_of(fields, "password");
    if passport.is_empty() || password.is_empty() {
        return Err(lerr("请填写账号和密码"));
    }
    gate_ensure_allowed("pan123")?;
    gate_record_attempt("pan123");
    let result = async {
        let resp = post_json(
            "https://user.123pan.cn/api/user/sign_in",
            &headers(&[
                ("User-Agent", PAN123_UA),
                ("Content-Type", "application/json"),
            ]),
            json!({
                "passport": passport,
                "password": password,
                "remember": true,
            }),
        )
        .await?;
        let body = resp_json_map(&resp)?;
        let code = json_int_or(body.get("code"), -1);
        if code != 200 {
            let msg = nullish_default(body.get("message"), "账号或密码错误");
            return Err(lerr(msg));
        }
        let token = nullish_default(as_obj(body.get("data")).and_then(|m| m.get("token")), "");
        if token.is_empty() {
            return Err(lerr("登录失败"));
        }
        let account_id = prefix12(&md5_hex(&token));
        Ok(LoginReply::Account(account_with_pairs(
            "pan123",
            &account_id,
            &passport,
            vec![("token", token)],
        )))
    }
    .await;
    match result {
        Ok(reply) => {
            gate_record_success("pan123");
            Ok(reply)
        }
        Err(e) => {
            gate_record_failure("pan123");
            Err(e)
        }
    }
}

const LANZOU_ACW_KEY: &str = "3000176000856006061501533003690027800375";
const LANZOU_ACW_ORDER: [u8; 40] = [
    0x0f, 0x23, 0x1d, 0x18, 0x21, 0x10, 0x01, 0x26, 0x0a, 0x09, 0x13, 0x1f, 0x28, 0x1b, 0x16, 0x17,
    0x19, 0x0d, 0x06, 0x0b, 0x27, 0x12, 0x14, 0x08, 0x0e, 0x15, 0x20, 0x1a, 0x02, 0x1e, 0x07, 0x04,
    0x11, 0x05, 0x03, 0x1c, 0x22, 0x25, 0x0c, 0x24,
];

fn lanzou_acw_arg(body: &str) -> Option<String> {
    let re = Regex::new(r"arg1='([0-9A-Fa-f]{30,60})'").ok()?;
    re.captures(body).map(|c| c[1].to_string())
}

fn lanzou_acw_solve(arg1: &str) -> String {
    let bytes = arg1.as_bytes();
    let mut q = vec![String::new(); LANZOU_ACW_ORDER.len()];
    for (x, ch) in bytes.iter().enumerate() {
        for (z, &ord) in LANZOU_ACW_ORDER.iter().enumerate() {
            if ord as usize == x + 1 {
                q[z] = (*ch as char).to_string();
            }
        }
    }
    let u = q.join("");
    let mut out = String::new();
    let key = LANZOU_ACW_KEY.as_bytes();
    let mut i = 0usize;
    while i < u.len() && i < key.len() {
        let end = (i + 2).min(u.len());
        let a = u8::from_str_radix(&u[i..end], 16).unwrap_or(0);
        let b =
            u8::from_str_radix(std::str::from_utf8(&key[i..end]).unwrap_or("00"), 16).unwrap_or(0);
        out.push_str(&format!("{:02x}", a ^ b));
        i += 2;
    }
    out
}

fn lanzou_zt_is_one(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Number(n)) => n.as_f64() == Some(1.0),
        _ => false,
    }
}

fn lanzou_parse_login(body: &str) -> (String, Option<String>) {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let Some(Value::Object(map)) = parsed else {
        return (String::new(), None);
    };
    let uid = nullish_default(map.get("id"), "");
    let fail = if !lanzou_zt_is_one(map.get("zt")) {
        let info = nullish_default(map.get("info"), "");
        Some(if info.is_empty() {
            "登录失败".to_string()
        } else {
            info
        })
    } else {
        None
    };
    (uid, fail)
}

fn collect_set_cookie_pairs(resp: &Outbound) -> CookieJar {
    let mut pairs: CookieJar = Vec::new();
    for (k, v) in resp.set_cookie_pairs() {
        jar_upsert(&mut pairs, k, v);
    }
    pairs
}

async fn lanzou_login_with_fields(fields: &BTreeMap<String, String>) -> LResult<LoginReply> {
    let username = field_of(fields, "username").trim().to_string();
    let password = field_of(fields, "password");
    if username.is_empty() || password.is_empty() {
        return Err(lerr("请填写账号和密码"));
    }
    gate_ensure_allowed("lanzou")?;
    gate_record_attempt("lanzou");
    let result = async {
        let form = || {
            form_pairs(vec![
                ("task", "3".to_string()),
                ("uid", username.clone()),
                ("pwd", password.to_string()),
                ("authcode", String::new()),
            ])
        };
        let base_headers = headers(&[
            ("User-Agent", LANZOU_UA),
            ("Referer", "https://up.woozooo.com/"),
        ]);
        let mut resp =
            post_form("https://up.woozooo.com/mlogin.php", &base_headers, form()).await?;
        // WAF 挑战页：算出 acw_sc__v2 后带 Cookie 重放一次。
        let arg1 = if resp.is_ok() {
            lanzou_acw_arg(&resp.body)
        } else {
            None
        };
        if let Some(arg1) = arg1 {
            let mut h = base_headers.clone();
            h.push((
                "Cookie".to_string(),
                format!("acw_sc__v2={}", lanzou_acw_solve(&arg1)),
            ));
            resp = post_form("https://up.woozooo.com/mlogin.php", &h, form()).await?;
        }
        let (uid, fail_msg) = lanzou_parse_login(&resp.body);
        if !resp.is_ok() || fail_msg.is_some() {
            return Err(lerr(
                fail_msg.unwrap_or_else(|| "登录失败，请稍后再试".to_string()),
            ));
        }
        let pairs = collect_set_cookie_pairs(&resp);
        let session = pairs
            .iter()
            .find(|(k, _)| k == "phpdisk_info")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        if session.is_empty() {
            return Err(lerr("登录失败"));
        }
        let account_id = if uid.is_empty() {
            prefix12(&md5_hex(&session))
        } else {
            uid
        };
        Ok(LoginReply::Account(account_with_pairs(
            "lanzou",
            &account_id,
            &username,
            vec![("cookie", format!("phpdisk_info={session}"))],
        )))
    }
    .await;
    match result {
        Ok(reply) => {
            gate_record_success("lanzou");
            Ok(reply)
        }
        Err(e) => {
            gate_record_failure("lanzou");
            Err(e)
        }
    }
}

// ── 迅雷 ─────────────────────────────────────────────────

fn prefix_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn thunder_complete_login(req: &CloudReq) -> LResult<LoginReply> {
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

fn aliyun_complete_login(req: &CloudReq) -> LResult<LoginReply> {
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

// ── 微云 ─────────────────────────────────────────────────

fn weiyun_complete_login(req: &CloudReq) -> LResult<LoginReply> {
    let (token, cookies) = captured_from_req(req);
    let mut openid = String::new();
    if !token.is_empty() {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&token) {
            openid = nullish_chain(map.get("qq"), map.get("wx"), "");
        }
    }
    let cookie = jar_header(&cookies);
    if openid.is_empty() && cookie.is_empty() {
        return Err(lerr("未捕获到登录凭据，请重新登录"));
    }
    let seed = if openid.is_empty() {
        cookie.clone()
    } else {
        openid.clone()
    };
    let account_id = prefix12(&md5_hex(&seed));
    Ok(LoginReply::Account(account_with_pairs(
        "weiyun",
        &account_id,
        "腾讯微云",
        vec![("cookie", cookie), ("openid", openid)],
    )))
}

// ── 夸克 / UC ────────────────────────────────────────────

struct QuarkBrand {
    api_host: &'static str,
    web_host: &'static str,
    pr: &'static str,
    ua_brand: &'static str,
    display_name: &'static str,
}

const QUARK_BRAND: QuarkBrand = QuarkBrand {
    api_host: "drive-pc.quark.cn",
    web_host: "pan.quark.cn",
    pr: "ucpro",
    ua_brand: "quark-cloud-drive",
    display_name: "夸克网盘",
};

const UC_BRAND: QuarkBrand = QuarkBrand {
    api_host: "pc-api.uc.cn",
    web_host: "drive.uc.cn",
    pr: "UCBrowser",
    ua_brand: "uc-cloud-drive",
    display_name: "UC网盘",
};

fn quark_brand(provider: &str) -> &'static QuarkBrand {
    if provider == "uc" {
        &UC_BRAND
    } else {
        &QUARK_BRAND
    }
}

fn quark_common_query(brand: &QuarkBrand) -> String {
    format!("pr={}&fr=pc&sys=win32&ve=3.23.2", brand.pr)
}

fn quark_client_ua(brand: &QuarkBrand) -> String {
    format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) {}/2.5.20 Chrome/100.0.4896.160 Electron/18.3.5.12-a038f7b798 Safari/537.36 Channel/pckk_other_ch",
        brand.ua_brand
    )
}

fn quark_cookie_valid(cookies: &[(String, String)]) -> bool {
    let picked = ["__kps", "__pus", "__puus"].iter().find_map(|key| {
        cookies
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    });
    picked.map(|v| !v.is_empty()).unwrap_or(false)
}

struct QuarkProbeState {
    session_ok: bool,
    account_id: String,
    nickname: String,
}

fn quark_code_is_zero(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::String(s) => s.trim().parse::<i64>() == Ok(0),
        _ => false,
    }
}

fn apply_quark_probe_response(
    brand: &QuarkBrand,
    state: &mut QuarkProbeState,
    status: u16,
    body: &str,
) -> LResult<()> {
    if !(200..300).contains(&status) {
        return Ok(());
    }
    let parsed: Value = serde_json::from_str(body).map_err(|_| lerr("接口返回格式异常"))?;
    let map = parsed.as_object().ok_or_else(|| lerr("接口返回格式异常"))?;
    let code = map.get("code");
    let code_ok = match code {
        None | Some(Value::Null) => true,
        Some(v) => quark_code_is_zero(v),
    };
    let ok = code_ok || map.get("success") == Some(&Value::Bool(true));
    if ok {
        state.session_ok = true;
    }
    let Some(data) = as_obj(map.get("data")) else {
        return Ok(());
    };
    if let Some(member) = as_obj(data.get("member")) {
        let uid = member
            .get("user_id")
            .filter(|v| !v.is_null())
            .or_else(|| data.get("user_id").filter(|v| !v.is_null()))
            .and_then(js_to_string);
        if let Some(uid) = uid {
            if !uid.is_empty() {
                state.account_id = uid;
            }
        }
        if let Some(nick) = member
            .get("nickname")
            .filter(|v| !v.is_null())
            .and_then(js_to_string)
        {
            if !nick.is_empty() {
                state.nickname = nick;
            }
        }
    }
    if let Some(uid) = data
        .get("user_id")
        .filter(|v| !v.is_null())
        .and_then(js_to_string)
    {
        if !uid.is_empty() {
            state.account_id = uid;
        }
    }
    let local_nick = data
        .get("nick_name")
        .filter(|v| !v.is_null())
        .or_else(|| data.get("nickname").filter(|v| !v.is_null()))
        .or_else(|| data.get("user_name").filter(|v| !v.is_null()))
        .and_then(js_to_string);
    if let Some(nick) = local_nick {
        if !nick.is_empty() {
            state.nickname = nick;
        }
    }
    let _ = brand;
    Ok(())
}

async fn quark_probe_request(
    brand: &QuarkBrand,
    state: &mut QuarkProbeState,
    url: &str,
    headers: &[(String, String)],
) -> LResult<()> {
    let resp = get_follow(url, headers).await?;
    let body = resp.body.clone();
    apply_quark_probe_response(brand, state, resp.status, &body)
}

async fn quark_complete_login(req: &CloudReq) -> LResult<LoginReply> {
    let provider = req.provider.as_str();
    let brand = quark_brand(provider);
    let (_, cookies) = captured_from_req(req);
    if !quark_cookie_valid(&cookies) {
        return Err(lerr("登录凭据获取失败，请重试"));
    }
    let cookie_str = jar_header(&cookies);
    let mut state = QuarkProbeState {
        session_ok: false,
        account_id: String::new(),
        nickname: brand.display_name.to_string(),
    };
    let member_web_headers = headers(&[
        ("User-Agent", DESKTOP_WEBVIEW_UA),
        ("Referer", &format!("https://{}/", brand.web_host)),
        ("Cookie", &cookie_str),
    ]);
    let member_web_url = format!("https://{}/1/clouddrive/member", brand.web_host);
    // 防御式探测：单个探测失败不阻断其余通道；最终由 sessionOk 闸门决定成败。
    if let Err(e) =
        quark_probe_request(brand, &mut state, &member_web_url, &member_web_headers).await
    {
        let _ = e;
    }
    if state.nickname == brand.display_name {
        let api_headers = headers(&[
            ("User-Agent", &quark_client_ua(brand)),
            ("Referer", &format!("https://{}/", brand.web_host)),
            ("Cookie", &cookie_str),
        ]);
        let api_url = format!(
            "https://{}/1/clouddrive/member?{}&fetch_subscribe=true&fetch_identity=true",
            brand.api_host,
            quark_common_query(brand)
        );
        if let Err(e) = quark_probe_request(brand, &mut state, &api_url, &api_headers).await {
            let _ = e;
        }
    }
    if state.nickname == brand.display_name {
        let account_info_url = format!("https://{}/account/info?fr=pc&platform=pc", brand.web_host);
        if let Err(e) =
            quark_probe_request(brand, &mut state, &account_info_url, &member_web_headers).await
        {
            let _ = e;
        }
    }
    if !state.session_ok {
        return Err(lerr("登录会话未完成，请重新登录"));
    }
    let account_id = if !state.account_id.is_empty() {
        state.account_id
    } else if state.nickname != brand.display_name {
        format!("u_{}", prefix12(&md5_hex(&state.nickname)))
    } else {
        prefix12(&md5_hex(&cookie_str))
    };
    let cred: Map<String, Value> = cookies
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    Ok(LoginReply::Account(account_value(
        provider,
        &account_id,
        &state.nickname,
        Value::Object(cred),
        now_ms(),
    )))
}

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

async fn baidu_complete_login(req: &CloudReq) -> LResult<LoginReply> {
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

// ── 分发 ─────────────────────────────────────────────────

fn unsupported_webview() -> (i32, String) {
    lerr("该盘不支持 WebView 登录")
}

fn unsupported_password() -> (i32, String) {
    lerr("该盘不支持账密登录")
}

fn unsupported_sms() -> (i32, String) {
    lerr("该盘不支持短信验证码")
}

fn unknown_op() -> (i32, String) {
    (400, "未知操作".to_string())
}

async fn dispatch_reply(req: &CloudReq) -> LResult<LoginReply> {
    match req.provider.as_str() {
        "ecloud189" => match req.op.as_str() {
            "login_with_fields" => {
                let fields = fields_from_req(req);
                ecloud_login_with_fields(&fields).await
            }
            "submit_sms_code" => ecloud_submit_sms_code(req).await,
            "resend_device_sms" => ecloud_resend_device_sms(req).await,
            "complete_login" => Err(unsupported_webview()),
            "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "mobile139" => match req.op.as_str() {
            "login_with_fields" => {
                let fields = fields_from_req(req);
                mobile139_login_with_fields(&fields).await
            }
            "submit_sms_code" => mobile139_submit_sms_code(req).await,
            "resend_device_sms" => mobile139_resend_device_sms(req).await,
            "complete_login" => mobile139_complete_login(req),
            "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "pikpak" | "pan123" | "lanzou" => match req.op.as_str() {
            "login_with_fields" => {
                let fields = fields_from_req(req);
                match req.provider.as_str() {
                    "pikpak" => pikpak_login_with_fields(&fields).await,
                    "pan123" => pan123_login_with_fields(&fields).await,
                    _ => lanzou_login_with_fields(&fields).await,
                }
            }
            "complete_login" => Err(unsupported_webview()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "thunder" => match req.op.as_str() {
            "complete_login" => thunder_complete_login(req),
            "login_with_fields" => Err(unsupported_password()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "aliyun" => match req.op.as_str() {
            "complete_login" => aliyun_complete_login(req),
            "login_with_fields" => Err(unsupported_password()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "quark" | "uc" => match req.op.as_str() {
            "complete_login" => quark_complete_login(req).await,
            "login_with_fields" => Err(unsupported_password()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "weiyun" => match req.op.as_str() {
            "complete_login" => weiyun_complete_login(req),
            "login_with_fields" => Err(unsupported_password()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "baidu" => match req.op.as_str() {
            "complete_login" => baidu_complete_login(req).await,
            "login_with_fields" => Err(unsupported_password()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        other => Err((404, format!("未知网盘: {other}"))),
    }
}

/// 登录类 op 统一入口：成功时 `CloudOut.result` 为 `LoginReply` 载荷。
pub async fn dispatch(req: &CloudReq) -> LResult<CloudOut> {
    let reply = dispatch_reply(req).await?;
    Ok(CloudOut::plain(login_reply_json(reply)))
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;

//! 天翼 189 登录状态机（账密 + 新客户端设备短信二次校验）。

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde_json::{Map, Value};

use url::Url;

use crate::cloud::auth_crypto;
use crate::cloud::http;

use super::common::*;
use super::gate::*;
use super::request::*;

const ECLOUD_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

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

pub(super) async fn ecloud_login_with_fields(
    fields: &BTreeMap<String, String>,
) -> LResult<LoginReply> {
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

pub(super) async fn ecloud_submit_sms_code(req: &CloudReq) -> LResult<LoginReply> {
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

pub(super) async fn ecloud_resend_device_sms(req: &CloudReq) -> LResult<LoginReply> {
    let username = param_stringish(req, "username");
    let pending = ecloud_pending_lock().get(&username).cloned();
    let Some(session) = pending else {
        return Err(lerr("登录会话已失效，请重新登录"));
    };
    ecloud_send_device_sms(&session).await?;
    Ok(LoginReply::Done)
}

#[cfg(test)]
#[path = "ecloud189_tests.rs"]
mod tests;

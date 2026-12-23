//! 移动云盘 139 登录状态机（账密 / 短信验证码，mcloud-sign 对齐移动端）。

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{Map, Value};

use crate::cloud::auth_crypto;
use crate::cloud::{md5_hex, sha1_hex};

use super::common::*;
use super::gate::*;
use super::request::*;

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
    if let Ok(bytes) = B64.decode(authorization) {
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

pub(super) async fn mobile139_login_with_fields(
    fields: &BTreeMap<String, String>,
) -> LResult<LoginReply> {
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

pub(super) async fn mobile139_submit_sms_code(req: &CloudReq) -> LResult<LoginReply> {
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

pub(super) async fn mobile139_resend_device_sms(req: &CloudReq) -> LResult<LoginReply> {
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

pub(super) fn mobile139_complete_login(req: &CloudReq) -> LResult<LoginReply> {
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

#[cfg(test)]
#[path = "mobile139_tests.rs"]
mod tests;

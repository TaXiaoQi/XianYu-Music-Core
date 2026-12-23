//! 蓝奏云登录状态机（HTTP 账密 + WAF acw_sc__v2 挑战）。

use std::collections::BTreeMap;

use regex::Regex;
use serde_json::Value;

use crate::cloud::http::Outbound;
use crate::cloud::md5_hex;

use super::common::*;
use super::gate::*;
use super::request::*;

const LANZOU_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 16_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/16.6 Mobile/15E148 Safari/604.1";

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

pub(super) async fn lanzou_login_with_fields(
    fields: &BTreeMap<String, String>,
) -> LResult<LoginReply> {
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

#[cfg(test)]
#[path = "lanzou_tests.rs"]
mod tests;

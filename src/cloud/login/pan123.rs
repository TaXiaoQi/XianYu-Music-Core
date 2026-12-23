//! 123 云盘登录状态机（HTTP 账密登录）。

use std::collections::BTreeMap;

use serde_json::json;

use crate::cloud::md5_hex;

use super::common::*;
use super::gate::*;
use super::request::*;

const PAN123_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

pub(super) async fn pan123_login_with_fields(
    fields: &BTreeMap<String, String>,
) -> LResult<LoginReply> {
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

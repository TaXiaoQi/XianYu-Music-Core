//! PikPak 登录状态机（HTTP 账密登录）。

use std::collections::BTreeMap;

use serde_json::json;

use crate::cloud::{md5_hex, uuid_v4};

use super::common::*;
use super::gate::*;
use super::request::*;

const PIKPAK_UA: &str = "ANDROID-com.pikcloud.pikpak/1.47.1";
const PIKPAK_CLIENT_ID: &str = "YNxT9w7GMdWvEOKa";

pub(super) async fn pikpak_login_with_fields(
    fields: &BTreeMap<String, String>,
) -> LResult<LoginReply> {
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
                ("x-device-id", &uuid_v4()),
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

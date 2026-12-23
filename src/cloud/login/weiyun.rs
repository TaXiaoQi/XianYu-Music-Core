//! 微云登录状态机（WebView Cookie / openid 凭据补全）。

use serde_json::Value;

use crate::cloud::md5_hex;

use super::common::*;

// ── 微云 ─────────────────────────────────────────────────

pub(super) fn weiyun_complete_login(req: &CloudReq) -> LResult<LoginReply> {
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

#[cfg(test)]
#[path = "weiyun_tests.rs"]
mod tests;

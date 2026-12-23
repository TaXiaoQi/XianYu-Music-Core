//! 夸克 / UC 网盘登录状态机（WebView Cookie 多通道探测）。

use serde_json::{Map, Value};

use crate::cloud::md5_hex;

use super::common::*;
use super::request::get_follow;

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

pub(super) async fn quark_complete_login(req: &CloudReq) -> LResult<LoginReply> {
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

#[cfg(test)]
#[path = "quark_uc_tests.rs"]
mod tests;

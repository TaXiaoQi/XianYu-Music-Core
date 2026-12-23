//! 登录状态机公共契约与跨盘 dispatch 单测（各盘专属用例在对应子模块测试文件）。

use super::common::*;
use super::gate::*;
use super::request::*;
use super::test_support::*;
use super::*;

use serde_json::json;

#[test]
fn account_and_reply_contract() {
    let account = account_with_pairs(
        "ecloud189",
        "16608240512",
        "16608240512",
        vec![("cookie", "a=1".to_string())],
    );
    assert_eq!(account["provider"], "ecloud189");
    assert_eq!(account["accountId"], "16608240512");
    assert_eq!(account["nickname"], "16608240512");
    assert_eq!(account["cred"]["cookie"], "a=1");
    assert!(account["boundAt"].is_i64());

    let account_reply = login_reply_json(LoginReply::Account(account.clone()));
    assert_eq!(account_reply["status"], "account");
    assert_eq!(account_reply["account"], account);

    let sms_reply = login_reply_json(LoginReply::SmsRequired {
        username: "16608240512".into(),
        hint: Some("验证码将发送至 16608240512".into()),
    });
    assert_eq!(sms_reply["status"], "smsRequired");
    assert_eq!(sms_reply["username"], "16608240512");
    assert_eq!(sms_reply["hint"], "验证码将发送至 16608240512");

    let no_hint = login_reply_json(LoginReply::SmsRequired {
        username: "u".into(),
        hint: None,
    });
    assert!(no_hint.get("hint").is_none());
    assert_eq!(login_reply_json(LoginReply::Done)["status"], "ok");
}

#[test]
fn login_gate_backoff_and_seconds() {
    assert_eq!(wait_ms_from(0, 0), 30_000);
    assert_eq!(wait_ms_from(1, 0), 30_000);
    assert_eq!(wait_ms_from(2, 0), 60_000);
    assert_eq!(wait_ms_from(3, 0), 120_000);
    assert_eq!(wait_ms_from(5, 0), 480_000);
    assert_eq!(wait_ms_from(20, 0), 480_000);
    assert_eq!(wait_ms_from(2, 60_000), 0);
    assert_eq!(wait_ms_from(2, 10_000), 50_000);

    let provider = "gate-unit-test-provider";
    gate_ensure_allowed(provider).unwrap();
    gate_record_attempt(provider);
    let err = gate_ensure_allowed(provider).unwrap_err().1;
    assert!(err.starts_with("操作过于频繁，请 "), "err={err}");
    gate_record_success(provider);
    gate_ensure_allowed(provider).unwrap();
}

#[test]
fn encode_uri_component_semantics() {
    assert_eq!(
        js_encode_uri_component("a b!c*d'e(f)g~h-i_j.k"),
        "a%20b!c*d'e(f)g~h-i_j.k"
    );
    assert_eq!(js_encode_uri_component("周深"), "%E5%91%A8%E6%B7%B1");
}

#[test]
fn cloud_req_parse_accepts_login_ops() {
    for op in LOGIN_OPS {
        let body = json!({
            "provider": "mobile139",
            "op": op,
            "cred": {},
            "params": {},
        })
        .to_string();
        let parsed = CloudReq::parse(&body).unwrap();
        assert_eq!(parsed.op, *op);
    }
}

#[test]
fn login_ops_unsupported_errors() {
    let cases = [
        ("thunder", "login_with_fields", "该盘不支持账密登录"),
        ("ecloud189", "complete_login", "该盘不支持 WebView 登录"),
        ("pikpak", "submit_sms_code", "该盘不支持短信验证码"),
        ("quark", "send_login_sms", "该盘不支持短信验证码"),
    ];
    for (provider, op, expected) in cases {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let err = rt.block_on(reply(provider, op, json!({}))).unwrap_err().1;
        assert_eq!(err, expected, "{provider}/{op}");
    }
    let err = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(reply("unknown", "complete_login", json!({})))
        .unwrap_err();
    assert_eq!(err.0, 404);
}

// ── PikPak / 123 / 蓝奏 ──────────────────────────────────

#[tokio::test]
async fn password_login_field_validation() {
    let cases = [
        (
            "pikpak",
            json!({"fields": {"username": "", "password": "p"}}),
            "请填写邮箱和密码",
        ),
        (
            "pan123",
            json!({"fields": {"passport": "acc", "password": ""}}),
            "请填写账号和密码",
        ),
        (
            "lanzou",
            json!({"fields": {"username": "u", "password": " "}}),
            // password 不 trim，空白即非空，因此此用例传空串
            "",
        ),
    ];
    for (provider, params, expected) in cases {
        if provider == "lanzou" {
            continue;
        }
        let err = reply(provider, "login_with_fields", params)
            .await
            .unwrap_err()
            .1;
        assert_eq!(err, expected, "{provider}");
    }
    let err = reply(
        "lanzou",
        "login_with_fields",
        json!({"fields": {"username": " ", "password": "p"}}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "请填写账号和密码");
}

// ── 请求重定向辅助 ───────────────────────────────────────

#[test]
fn redirect_helpers_shape() {
    assert!(same_origin(
        "https://up.woozooo.com/a",
        "https://up.woozooo.com:443/b"
    ));
    assert!(!same_origin(
        "https://up.woozooo.com/a",
        "http://up.woozooo.com/b"
    ));
    let headers = vec![
        ("User-Agent".to_string(), "UA".to_string()),
        ("Cookie".to_string(), "x=1".to_string()),
        ("Accept".to_string(), "*/*".to_string()),
        ("Referer".to_string(), "r".to_string()),
    ];
    let safe = safe_redirect_headers(&headers);
    assert_eq!(
        safe,
        vec![
            ("User-Agent".to_string(), "UA".to_string()),
            ("Accept".to_string(), "*/*".to_string()),
        ]
    );
}

// ── 参数读取 ─────────────────────────────────────────────

#[test]
fn fields_and_captured_params_are_flexible() {
    let nested = req(
        "x",
        "login_with_fields",
        json!({"fields": {"username": " u ", "password": "p"}}),
    );
    let fields = fields_from_req(&nested);
    assert_eq!(field_of(&fields, "username"), " u ");
    assert_eq!(field_of(&fields, "password"), "p");

    let flat = req(
        "x",
        "login_with_fields",
        json!({"phone": "123", "password": "p"}),
    );
    let fields = fields_from_req(&flat);
    assert_eq!(field_of(&fields, "phone"), "123");

    let captured = req(
        "x",
        "complete_login",
        json!({"captured": {"token": "T", "cookies": {"a": "1"}}}),
    );
    let (token, cookies) = captured_from_req(&captured);
    assert_eq!(token, "T");
    assert_eq!(cookies, vec![("a".to_string(), "1".to_string())]);

    let flat = req(
        "x",
        "complete_login",
        json!({"token": "T2", "cookies": {"b": "2"}}),
    );
    let (token, cookies) = captured_from_req(&flat);
    assert_eq!(token, "T2");
    assert_eq!(cookies, vec![("b".to_string(), "2".to_string())]);
}

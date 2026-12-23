use super::super::test_support::*;
use super::*;
use serde_json::json;

#[test]
fn mobile139_mcloud_sign_vector() {
    assert_eq!(
        mcloud_sign(
            r#"{"a":"周深歌单123"}"#,
            "1792128233219",
            "abcdefgh12345678"
        ),
        "D6093DD9F20B51DD65ECBA49D16CA220"
    );
}

#[test]
fn mobile139_parse_auth_json_direct_and_escaped() {
    let direct = mobile139_parse_auth_json(r#"{"auth":"Basic abc"}"#).unwrap();
    assert_eq!(direct["auth"], "Basic abc");
    let escaped_raw = r#"{\"auth\":\"Basic abc\"}"#;
    let escaped = mobile139_parse_auth_json(escaped_raw).unwrap();
    assert_eq!(escaped["auth"], "Basic abc");
    assert!(mobile139_parse_auth_json("not-json").is_none());
    assert!(mobile139_parse_auth_json("[]").is_none());
}

#[test]
fn mobile139_valid_basic_and_account() {
    let auth = basic_auth("16608240512", "1|a|b|9999999999999|c");
    assert!(mobile139_valid_basic(&auth));
    assert!(!mobile139_valid_basic("Bearer x"));
    assert!(!mobile139_valid_basic("Basic %%%"));
    let no_pipes = format!("Basic {}", utf8_b64("pc:16608240512:short"));
    assert!(!mobile139_valid_basic(&no_pipes));
    let wrong_prefix = format!("Basic {}", utf8_b64("xx:16608240512:1|a|b|c"));
    assert!(!mobile139_valid_basic(&wrong_prefix));

    let authorization = auth.strip_prefix("Basic ").unwrap();
    let account = mobile139_account_from_authorization(authorization);
    assert_eq!(account["provider"], "mobile139");
    assert_eq!(account["accountId"], prefix12(&md5_hex(authorization)));
    assert_eq!(account["nickname"], "166****0512");
    assert_eq!(account["cred"]["authorization"], authorization);
    assert!(account["cred"].get("cookie").is_none());
}

#[tokio::test]
async fn mobile139_complete_login_direct_escaped_and_cookie_fallback() {
    let auth = basic_auth("16608240512", "1|a|b|9999999999999|c");
    let authorization = auth.strip_prefix("Basic ").unwrap();
    let expected_id = prefix12(&md5_hex(authorization));

    let out = reply(
        "mobile139",
        "complete_login",
        json!({"token": json!({"auth": auth}).to_string(), "cookies": {}}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "account");
    assert_eq!(out["account"]["accountId"], expected_id);
    assert_eq!(out["account"]["cred"]["authorization"], authorization);

    let escaped = format!("{{\\\"auth\\\":\\\"{auth}\\\"}}");
    let out = reply(
        "mobile139",
        "complete_login",
        json!({"token": escaped, "cookies": {}}),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "account");

    let encoded = js_encode_uri_component(&auth);
    let out = reply(
        "mobile139",
        "complete_login",
        json!({"token": "", "cookies": {"authorization": encoded, "other": "1"}}),
    )
    .await
    .unwrap();
    assert_eq!(out["account"]["accountId"], expected_id);
    assert_eq!(
        out["account"]["cred"]["cookie"],
        format!("authorization={}; other=1", encoded)
    );
    assert_eq!(out["account"]["cred"]["authorization"], authorization);

    let err = reply(
        "mobile139",
        "complete_login",
        json!({"token": "", "cookies": {"authorization": "bad"}}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "未捕获到登录凭据，请重新登录");
}

#[tokio::test]
async fn mobile139_form_validation_and_pending_session_errors() {
    let err = reply(
        "mobile139",
        "login_with_fields",
        json!({"fields": {"phone": "12345"}}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "请输入11位手机号");

    let err = reply(
        "mobile139",
        "submit_sms_code",
        json!({"username": "16600000000", "smsCode": "1234"}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "登录会话已失效，请重新登录");

    let err = reply(
        "mobile139",
        "resend_device_sms",
        json!({"username": "16600000000"}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "登录会话已失效，请重新登录");
}

#[test]
fn mobile139_rand_alnum_shape() {
    let s = rand_alnum(16).unwrap();
    assert_eq!(s.len(), 16);
    assert!(s.chars().all(|c| c.is_ascii_alphanumeric()));
}

use super::super::test_support::*;
use super::*;
use serde_json::json;

#[test]
fn baidu_cookie_parsers() {
    let arr = r#"[{"name":"BDUSS","value":"B1"},{"key":"STOKEN","value":"S1"},{"name":"X","value":"undefined"}]"#;
    let pairs = parse_baidu_cookie_input(arr).unwrap();
    assert_eq!(
        pairs,
        vec![
            ("BDUSS".into(), "B1".into()),
            ("STOKEN".into(), "S1".into())
        ]
    );

    let wrapper = r#"{"cookies":[{"name":"BDUSS","value":"B2"},{"name":"STOKEN","value":"S2"}]}"#;
    let pairs = parse_baidu_cookie_input(wrapper).unwrap();
    assert_eq!(pairs[0], ("BDUSS".into(), "B2".into()));
    assert_eq!(pairs[1], ("STOKEN".into(), "S2".into()));

    let flat = r#"{"BDUSS":"B3","STOKEN":"S3"}"#;
    let pairs = parse_baidu_cookie_input(flat).unwrap();
    assert_eq!(pairs.len(), 2);
    assert!(pairs.iter().any(|(k, v)| k == "STOKEN" && v == "S3"));

    let plain = "BDUSS=B4; STOKEN=S4; BAIDUID=abc";
    let pairs = parse_baidu_cookie_input(plain).unwrap();
    assert_eq!(pairs.len(), 3);
    assert_eq!(pairs[0], ("BDUSS".into(), "B4".into()));

    let colon = "BDUSS: B5\r\nSTOKEN: S5\nbad-line";
    let pairs = parse_baidu_cookie_input(colon).unwrap();
    assert_eq!(
        pairs,
        vec![
            ("BDUSS".into(), "B5".into()),
            ("STOKEN".into(), "S5".into())
        ]
    );

    assert!(parse_baidu_cookie_input("STOKEN=S; BAIDUID=x").is_none());
    assert!(parse_baidu_cookie_input("not a cookie").is_none());
    assert!(parse_baidu_cookie_input("{bad json").is_none());
}

#[test]
fn baidu_token_and_account_builders() {
    let (token, refresh) = baidu_parse_access_token("at:ACCESS").unwrap();
    assert_eq!(token, "ACCESS");
    assert_eq!(refresh, None);

    let (token, refresh) =
        baidu_parse_access_token(r#"{"access_token":"A","refresh_token":"R"}"#).unwrap();
    assert_eq!(token, "A");
    assert_eq!(refresh.as_deref(), Some("R"));

    let err = baidu_parse_access_token(r#"{"refresh_token":"R"}"#)
        .unwrap_err()
        .1;
    assert_eq!(err, "百度 OAuth 授权已停用，请改用 Cookie 登录");
    let err = baidu_parse_access_token(r#"{"access_token":""}"#)
        .unwrap_err()
        .1;
    assert_eq!(err, "百度 OAuth 授权已停用，请改用 Cookie 登录");
    let err = baidu_parse_access_token("code-123").unwrap_err().1;
    assert_eq!(err, "百度 OAuth 授权已停用，请改用 Cookie 登录");

    let pairs = vec![
        ("BDUSS".into(), "abc".into()),
        ("STOKEN".into(), "s".into()),
    ];
    let acc = baidu_cookie_account(&pairs, "百度昵称").unwrap();
    assert_eq!(acc["accountId"], "900150983cd2");
    assert_eq!(acc["nickname"], "百度昵称");
    assert_eq!(acc["cred"]["BDUSS"], "abc");
    assert_eq!(acc["cred"]["STOKEN"], "s");

    let fixed_now = 1_700_000_000_000i64;
    let acc = baidu_oauth_account("ACCESS", Some(&"R".to_string()), "UID", "昵称", fixed_now);
    assert_eq!(acc["accountId"], "UID");
    assert_eq!(acc["nickname"], "昵称");
    assert_eq!(acc["cred"]["accessToken"], "ACCESS");
    assert_eq!(acc["cred"]["refreshToken"], "R");
    assert_eq!(
        acc["cred"]["accessExpireMs"],
        (fixed_now + 30 * 24 * 60 * 60 * 1000).to_string()
    );

    let acc = baidu_oauth_account("ACCESS", None, "", "", fixed_now);
    assert_eq!(acc["accountId"], prefix12(&md5_hex("ACCESS")));
    assert_eq!(acc["nickname"], "百度网盘");
    assert!(acc["cred"].get("refreshToken").is_none());
}

#[tokio::test]
async fn baidu_complete_login_errors_without_network() {
    let err = reply(
        "baidu",
        "complete_login",
        json!({"token": "", "cookies": {}}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "未捕获到授权凭据，请重试");
    let err = reply(
        "baidu",
        "complete_login",
        json!({"token": "auth-code-1234567890", "cookies": {}}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "百度 OAuth 授权已停用，请改用 Cookie 登录");
}

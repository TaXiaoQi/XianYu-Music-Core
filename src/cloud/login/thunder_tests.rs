use super::super::test_support::*;
use super::*;
use serde_json::json;

#[tokio::test]
async fn thunder_complete_login_direct_escaped_and_fallbacks() {
    let dev64 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let out = reply(
        "thunder",
        "complete_login",
        json!({
            "token": json!({
                "at": "AT",
                "rt": "RT",
                "uid": "U1",
                "nick": "迅雷用户",
                "dev": format!("wdi10.{dev64}"),
            }).to_string(),
            "cookies": {},
        }),
    )
    .await
    .unwrap();
    assert_eq!(out["status"], "account");
    let acc = &out["account"];
    assert_eq!(acc["accountId"], "U1");
    assert_eq!(acc["nickname"], "迅雷用户");
    assert_eq!(acc["cred"]["accessToken"], "AT");
    assert_eq!(acc["cred"]["refreshToken"], "RT");
    assert_eq!(acc["cred"]["userId"], "U1");
    assert_eq!(acc["cred"]["deviceId"], &dev64[..32]);
    assert_eq!(acc["cred"]["ua"], DESKTOP_WEBVIEW_UA);

    let escaped = r#"{\"at\":\"A2\",\"rt\":\"RT2\",\"uid\":\"\",\"nick\":\"\",\"dev\":\"bad\"}"#;
    let out = reply(
        "thunder",
        "complete_login",
        json!({"token": escaped, "cookies": {}}),
    )
    .await
    .unwrap();
    let acc = &out["account"];
    assert_eq!(acc["accountId"], prefix12(&md5_hex("RT2")));
    assert_eq!(acc["nickname"], "迅雷云盘");
    assert_eq!(acc["cred"]["deviceId"], md5_hex("RT2"));
    assert_eq!(acc["cred"]["accessToken"], "A2");

    let out = reply(
        "thunder",
        "complete_login",
        json!({"token": r#"{"rt":"ONLY_RT","dev":"ABCDEF0123456789ABCDEF0123456789"}"#, "cookies": {}}),
    )
    .await
    .unwrap();
    // 大写/非法字符不满足 [0-9a-f]{32} → md5 回退。
    assert_eq!(out["account"]["cred"]["deviceId"], md5_hex("ONLY_RT"));
    assert_eq!(out["account"]["accountId"], prefix12(&md5_hex("ONLY_RT")));

    let err = reply(
        "thunder",
        "complete_login",
        json!({"token": "", "cookies": {}}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "未捕获到登录凭据，请重新登录");
    let err = reply(
        "thunder",
        "complete_login",
        json!({"token": "{bad", "cookies": {}}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "登录凭据解析失败，请重新登录");
    let err = reply(
        "thunder",
        "complete_login",
        json!({"token": r#"{"rt":""}"#, "cookies": {}}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "未捕获到登录凭据，请重新登录");
}

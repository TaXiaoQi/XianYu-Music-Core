use super::super::test_support::*;
use serde_json::json;

#[tokio::test]
async fn aliyun_complete_login_variants() {
    let out = reply(
        "aliyun",
        "complete_login",
        json!({
            "token": json!({"rt": "refresh-token-12345678", "uid": "U9", "nick": "昵称"}).to_string(),
            "cookies": {},
        }),
    )
    .await
    .unwrap();
    let acc = &out["account"];
    assert_eq!(acc["provider"], "aliyun");
    assert_eq!(acc["accountId"], "U9");
    assert_eq!(acc["nickname"], "昵称");
    assert_eq!(acc["cred"]["refreshToken"], "refresh-token-12345678");
    assert_eq!(acc["cred"]["userId"], "U9");
    assert_eq!(acc["cred"]["nickname"], "昵称");
    assert_eq!(acc["cred"]["accountId"], "U9");

    let out = reply(
        "aliyun",
        "complete_login",
        json!({
            "token": json!({"data": {"refresh_token": "rt-from-callback", "user_id": "U10", "nick_name": "回调昵称"}}).to_string(),
            "cookies": {},
        }),
    )
    .await
    .unwrap();
    let acc = &out["account"];
    assert_eq!(acc["accountId"], "U10");
    assert_eq!(acc["nickname"], "回调昵称");
    assert_eq!(acc["cred"]["refreshToken"], "rt-from-callback");

    let out = reply(
        "aliyun",
        "complete_login",
        json!({"token": "bareRefresh1234567890", "cookies": {}}),
    )
    .await
    .unwrap();
    assert_eq!(out["account"]["accountId"], "bareRefresh1");
    assert_eq!(out["account"]["nickname"], "阿里云盘");
    assert_eq!(
        out["account"]["cred"]["refreshToken"],
        "bareRefresh1234567890"
    );

    let escaped = r#"{\"rt\":\"escaped-rt-123456\",\"uid\":\"U11\",\"nick\":\"E\"}"#;
    let out = reply(
        "aliyun",
        "complete_login",
        json!({"token": escaped, "cookies": {}}),
    )
    .await
    .unwrap();
    assert_eq!(out["account"]["accountId"], "U11");

    // 短 token 不 panic，取实际长度。
    let out = reply(
        "aliyun",
        "complete_login",
        json!({"token": "short", "cookies": {}}),
    )
    .await
    .unwrap();
    assert_eq!(out["account"]["accountId"], "short");

    for (token, expected) in [
        ("", "未捕获到登录凭据，请重新登录"),
        ("{}", "未捕获到登录凭据，请重新登录"),
        ("{bad", "登录凭据解析失败，请重新登录"),
    ] {
        let err = reply(
            "aliyun",
            "complete_login",
            json!({"token": token, "cookies": {}}),
        )
        .await
        .unwrap_err()
        .1;
        assert_eq!(err, expected, "token={token}");
    }
}

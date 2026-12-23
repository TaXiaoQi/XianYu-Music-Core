use super::super::test_support::*;
use super::*;
use serde_json::json;

#[tokio::test]
async fn weiyun_complete_login_variants() {
    let out = reply(
        "weiyun",
        "complete_login",
        json!({"token": r#"{"qq":"openid123"}"#, "cookies": {}}),
    )
    .await
    .unwrap();
    let acc = &out["account"];
    assert_eq!(acc["provider"], "weiyun");
    assert_eq!(acc["accountId"], prefix12(&md5_hex("openid123")));
    assert_eq!(acc["nickname"], "腾讯微云");
    assert_eq!(acc["cred"]["openid"], "openid123");
    assert_eq!(acc["cred"]["cookie"], "");

    let out = reply(
        "weiyun",
        "complete_login",
        json!({"token": r#"{"wx":"wxid1"}"#, "cookies": {"a": "1", "b": "2"}}),
    )
    .await
    .unwrap();
    assert_eq!(out["account"]["accountId"], prefix12(&md5_hex("wxid1")));
    assert_eq!(out["account"]["cred"]["cookie"], "a=1; b=2");

    let out = reply(
        "weiyun",
        "complete_login",
        json!({"token": "not-json", "cookies": {"weiyun_session": "x"}}),
    )
    .await
    .unwrap();
    assert_eq!(
        out["account"]["accountId"],
        prefix12(&md5_hex("weiyun_session=x"))
    );
    assert_eq!(out["account"]["cred"]["openid"], "");

    let err = reply(
        "weiyun",
        "complete_login",
        json!({"token": "", "cookies": {}}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "未捕获到登录凭据，请重新登录");
}

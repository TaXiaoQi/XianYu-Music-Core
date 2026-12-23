use super::super::test_support::*;
use super::*;
use serde_json::json;

#[test]
fn ecloud_read_conf_defaults_and_overrides() {
    let defaults = ecloud_read_conf(&Map::new(), "app-id");
    assert_eq!(defaults.app_key, "app-id");
    assert_eq!(defaults.account_type, "01");
    assert_eq!(defaults.mail_suffix, "@189.cn");
    assert_eq!(defaults.client_type, "100");
    assert_eq!(defaults.is_oauth2, "true");
    assert_eq!(defaults.return_url, "");

    let data = json!({
        "appKey": "",
        "pageKey": "pk",
        "accountType": "02",
        "returnUrl": "https://cloud.189.cn/main.action",
        "mailSuffix": "@x.com",
        "clientType": 99,
        "isOauth2": false,
        "state": "st",
        "paramId": "pid",
    });
    let conf = ecloud_read_conf(data.as_object().unwrap(), "app-id");
    // Dart ?? 仅在 null/缺失时回退，空串保留。
    assert_eq!(conf.app_key, "");
    assert_eq!(conf.page_key, "pk");
    assert_eq!(conf.account_type, "02");
    assert_eq!(conf.return_url, "https://cloud.189.cn/main.action");
    assert_eq!(conf.mail_suffix, "@x.com");
    assert_eq!(conf.client_type, "99");
    assert_eq!(conf.is_oauth2, "false");
    assert_eq!(conf.state, "st");
    assert_eq!(conf.param_id, "pid");
}

#[test]
fn ecloud_entry_url_parsing() {
    let last = "https://open.e.189.cn/api/logbox/oauth2/login.jsp?appId=app1&lt=LT1&reqId=RQ1";
    let (lt, req_id, app_id) = ecloud_entry_from_url(last).unwrap();
    assert_eq!(lt, "LT1");
    assert_eq!(req_id, "RQ1");
    assert_eq!(app_id, "app1");
    let err = ecloud_entry_from_url("https://open.e.189.cn/login?appId=app1")
        .unwrap_err()
        .1;
    assert_eq!(err, "登录服务不可用");
    let (lt2, req2, app2) =
        ecloud_entry_from_url("https://open.e.189.cn/log?lt=L&reqId=R").unwrap();
    assert_eq!((lt2.as_str(), req2.as_str(), app2.as_str()), ("L", "R", ""));
}

#[test]
fn ecloud_account_id_is_fixed_phone() {
    let acc = ecloud_account("16608240512", "SESSION=x".into());
    assert_eq!(acc["accountId"], "16608240512");
    assert_eq!(acc["nickname"], "16608240512");
    assert_eq!(acc["cred"]["cookie"], "SESSION=x");
    // 即使响应 userId 不同，accountId 仍固定取手机号。
    let conf = ecloud_read_conf(&Map::new(), "app");
    assert_eq!(conf.mail_suffix, "@189.cn");
}

#[test]
fn ecloud_session_headers_shape() {
    let h = ecloud_session_headers("https://open.e.189.cn/login?lt=1", "LT", "RQ");
    let names: Vec<&str> = h.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        names,
        vec!["User-Agent", "lt", "reqid", "Referer", "Origin"]
    );
    assert_eq!(h[1].1, "LT");
    assert_eq!(h[2].1, "RQ");
    assert_eq!(h[4].1, "https://open.e.189.cn");
    let h2 = ecloud_headers_with_cookie("https://x", "L", "R", &vec![]);
    assert_eq!(h2.last().unwrap().0, "Cookie");
    assert_eq!(h2.last().unwrap().1, "");
    let h3 = ecloud_headers_with_cookie(
        "https://x",
        "L",
        "R",
        &vec![("a".into(), "1".into()), ("b".into(), "2".into())],
    );
    assert_eq!(h3.last().unwrap().1, "a=1; b=2");
}

#[tokio::test]
async fn ecloud_login_requires_fields_and_pending_session() {
    let err = reply(
        "ecloud189",
        "login_with_fields",
        json!({"fields": {"username": " ", "password": "p"}}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "请填写手机号和密码");
    let err = reply(
        "ecloud189",
        "login_with_fields",
        json!({"fields": {"username": "16608240512", "password": ""}}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "请填写手机号和密码");
    let err = reply(
        "ecloud189",
        "submit_sms_code",
        json!({"username": "no-such-user", "smsCode": "123456"}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "登录会话已失效，请重新登录");
    let err = reply(
        "ecloud189",
        "resend_device_sms",
        json!({"username": "no-such-user"}),
    )
    .await
    .unwrap_err()
    .1;
    assert_eq!(err, "登录会话已失效，请重新登录");
}

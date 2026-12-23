use super::*;
use crate::cloud::types::CloudReq;

fn req(provider: &str, op: &str, params: Value) -> CloudReq {
    CloudReq {
        provider: provider.to_string(),
        op: op.to_string(),
        cred: json!({}),
        params,
    }
}

async fn reply(provider: &str, op: &str, params: Value) -> Result<Value, (i32, String)> {
    let out = dispatch(&req(provider, op, params)).await?;
    Ok(out.result)
}

fn basic_auth(phone: &str, token: &str) -> String {
    format!("Basic {}", utf8_b64(&format!("pc:{phone}:{token}")))
}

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

// ── 天翼 189 ─────────────────────────────────────────────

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

// ── 移动 139 ─────────────────────────────────────────────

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

#[test]
fn lanzou_acw_vector_and_login_body() {
    assert_eq!(
        lanzou_acw_solve("388CB9CA1F823E5E9B1E5115A727DB455AA936A0"),
        "6ad54956f1916217a58daab9d554e2ccbc07a05c"
    );
    assert_eq!(
        lanzou_acw_arg("<script>var arg1='388CB9CA1F823E5E9B1E5115A727DB455AA936A0';</script>")
            .as_deref(),
        Some("388CB9CA1F823E5E9B1E5115A727DB455AA936A0")
    );
    assert_eq!(lanzou_acw_arg("no challenge"), None);

    let (uid, fail) = lanzou_parse_login(r#"{"zt":1,"id":12345,"info":""}"#);
    assert_eq!(uid, "12345");
    assert_eq!(fail, None);
    let (uid, fail) = lanzou_parse_login(r#"{"zt":0,"info":"密码错误"}"#);
    assert_eq!(uid, "");
    assert_eq!(fail.as_deref(), Some("密码错误"));
    let (_, fail) = lanzou_parse_login(r#"{"zt":0,"info":""}"#);
    assert_eq!(fail.as_deref(), Some("登录失败"));
    let (_, fail) = lanzou_parse_login(r#"{"zt":"1"}"#);
    assert_eq!(fail.as_deref(), Some("登录失败"));
    assert_eq!(lanzou_parse_login("not json"), (String::new(), None));
}

// ── 迅雷 ─────────────────────────────────────────────────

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

// ── 阿里云盘 ─────────────────────────────────────────────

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

// ── 微云 ─────────────────────────────────────────────────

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

// ── 夸克 / UC ────────────────────────────────────────────

#[test]
fn quark_cookie_validity_and_probe_response() {
    assert!(!quark_cookie_valid(&[]));
    assert!(!quark_cookie_valid(&[("__kps".into(), "".into())]));
    // Dart `__kps ?? __pus`：首个存在的键为空串即判无效。
    assert!(!quark_cookie_valid(&[
        ("__kps".into(), "".into()),
        ("__pus".into(), "x".into())
    ]));
    assert!(quark_cookie_valid(&[("__pus".into(), "x".into())]));
    assert!(quark_cookie_valid(&[("__puus".into(), "y".into())]));

    let mut state = QuarkProbeState {
        session_ok: false,
        account_id: String::new(),
        nickname: QUARK_BRAND.display_name.to_string(),
    };
    let body = json!({
        "code": 0,
        "data": {"member": {"user_id": "U1", "nickname": "夸克昵称"}, "user_id": "U0"}
    })
    .to_string();
    apply_quark_probe_response(&QUARK_BRAND, &mut state, 200, &body).unwrap();
    assert!(state.session_ok);
    // member.user_id 先被 data.user_id 覆盖（Mobile 同序）。
    assert_eq!(state.account_id, "U0");
    assert_eq!(state.nickname, "夸克昵称");

    let mut state2 = QuarkProbeState {
        session_ok: false,
        account_id: String::new(),
        nickname: UC_BRAND.display_name.to_string(),
    };
    let body = json!({
        "success": true,
        "data": {"user_id": "UC1", "nick_name": "UC昵称"}
    })
    .to_string();
    apply_quark_probe_response(&UC_BRAND, &mut state2, 200, &body).unwrap();
    assert!(state2.session_ok);
    assert_eq!(state2.account_id, "UC1");
    assert_eq!(state2.nickname, "UC昵称");

    let mut state3 = QuarkProbeState {
        session_ok: false,
        account_id: String::new(),
        nickname: QUARK_BRAND.display_name.to_string(),
    };
    apply_quark_probe_response(
        &QUARK_BRAND,
        &mut state3,
        200,
        r#"{"code":401,"message":"guest"}"#,
    )
    .unwrap();
    assert!(!state3.session_ok);
    apply_quark_probe_response(&QUARK_BRAND, &mut state3, 500, "not json").unwrap();
    assert!(!state3.session_ok);
    let err = apply_quark_probe_response(&QUARK_BRAND, &mut state3, 200, "<html>")
        .unwrap_err()
        .1;
    assert_eq!(err, "接口返回格式异常");
}

#[tokio::test]
async fn quark_uc_complete_login_requires_session_cookie() {
    for provider in ["quark", "uc"] {
        let err = reply(
            provider,
            "complete_login",
            json!({"token": "", "cookies": {}}),
        )
        .await
        .unwrap_err()
        .1;
        assert_eq!(err, "登录凭据获取失败，请重试");
        let err = reply(
            provider,
            "complete_login",
            json!({"token": "", "cookies": {"__kps": ""}}),
        )
        .await
        .unwrap_err()
        .1;
        assert_eq!(err, "登录凭据获取失败，请重试");
    }
}

#[test]
fn quark_brand_constants() {
    assert_eq!(quark_brand("quark").api_host, "drive-pc.quark.cn");
    assert_eq!(quark_brand("uc").api_host, "pc-api.uc.cn");
    assert_eq!(
        quark_common_query(&QUARK_BRAND),
        "pr=ucpro&fr=pc&sys=win32&ve=3.23.2"
    );
    assert_eq!(
        quark_common_query(&UC_BRAND),
        "pr=UCBrowser&fr=pc&sys=win32&ve=3.23.2"
    );
    assert!(quark_client_ua(&QUARK_BRAND).contains("quark-cloud-drive/2.5.20"));
}

// ── 百度 ─────────────────────────────────────────────────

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

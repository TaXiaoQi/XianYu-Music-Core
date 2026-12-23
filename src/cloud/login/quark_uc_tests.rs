use super::super::test_support::*;
use super::*;
use serde_json::json;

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

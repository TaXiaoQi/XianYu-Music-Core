use super::*;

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

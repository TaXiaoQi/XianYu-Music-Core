use super::*;

#[test]
fn md5_hex_vectors() {
    assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
}

#[test]
fn captcha_sign_shape() {
    // "1." + 32 位小写 hex；9 盐逐条摘要（确定性可复算）。
    let s = captcha_sign("dev1", 1729000000000);
    assert!(s.starts_with("1."));
    let hex = &s[2..];
    assert_eq!(hex.len(), 32);
    assert!(hex
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    // 同输入恒同输出。
    assert_eq!(s, captcha_sign("dev1", 1729000000000));
    assert_eq!(ALGORITHMS.len(), 9);
}

#[test]
fn captcha_sign_official_vector() {
    // 网页版官方页面实测向量：deviceID + timestamp 逐字复现官方 sign。
    assert_eq!(
        captcha_sign("9d0bc3fe3e945a12a3d6b5882ea31cd4", 1792128233219),
        "1.a213bb292c99017161615f707158e150"
    );
}

#[test]
fn action_of_paths() {
    assert_eq!(
        action_of("GET", &files_list_url("", "")),
        "GET:/drive/v1/files"
    );
    assert_eq!(
        action_of("POST", &format!("{API}/share/restore")),
        "POST:/drive/v1/share/restore"
    );
    assert_eq!(
        action_of("POST", &format!("{XLUSER}/auth/signin")),
        "POST:/v1/auth/signin"
    );
}

#[test]
fn headers_shape() {
    let cred = json!({ "ua": "UA1", "deviceId": "dev1" });
    let h = base_headers(&cred).unwrap();
    assert_eq!(
        h,
        vec![
            ("User-Agent".to_string(), "UA1".to_string()),
            (
                "Accept".to_string(),
                "application/json;charset=UTF-8".to_string()
            ),
            ("x-device-id".to_string(), "dev1".to_string()),
            ("x-client-id".to_string(), CLIENT_ID.to_string()),
            ("x-client-version".to_string(), CLIENT_VERSION.to_string()),
        ]
    );
    // 旧凭据无 ua → 过期。
    assert!(base_headers(&json!({ "accessToken": "a" })).is_err());
    // 鉴权头追加 Bearer + X-Captcha-Token。
    let ah = auth_headers(&cred, "at1", "ct1").unwrap();
    assert!(ah
        .iter()
        .any(|(k, v)| k == "Authorization" && v == "Bearer at1"));
    assert!(ah.iter().any(|(k, v)| k == "X-Captcha-Token" && v == "ct1"));
}

#[test]
fn rotated_cred_keys() {
    let cred = json!({ "userId": "u1", "deviceId": "d1", "ua": "UA1" });
    let r = rotated_cred(&cred, "at2", "rt2");
    assert_eq!(r["accessToken"], "at2");
    assert_eq!(r["refreshToken"], "rt2");
    assert_eq!(r["userId"], "u1");
    assert_eq!(r["deviceId"], "d1");
    assert_eq!(r["ua"], "UA1");
}

#[test]
fn files_list_url_filters_encoded() {
    assert_eq!(
            files_list_url("", "pt1"),
            "https://api-pan.xunlei.com/drive/v1/files?space=&__type=drive&refresh=true&__sync=true&parent_id=&page_token=pt1&with_audit=true&limit=100&filters=%7B%22phase%22%3A%7B%22eq%22%3A%22PHASE_TYPE_COMPLETE%22%7D%2C%22trashed%22%3A%7B%22eq%22%3Afalse%7D%7D"
        );
}

#[test]
fn share_detail_url_no_client_id() {
    assert_eq!(
        share_detail_url("sid1", ""),
        "https://api-pan.xunlei.com/drive/v1/share/detail?share_id=sid1&pass_code="
    );
    assert_eq!(
        file_meta_url("f1"),
        "https://api-pan.xunlei.com/drive/v1/files/f1"
    );
}

#[test]
fn share_object_wrap_semantics() {
    // 顶层 share 为对象 → 直接取。
    let nested = json!({ "share": { "pass_code_token": "t1" }, "list": [] });
    assert_eq!(pick_share_object(&nested)["pass_code_token"], "t1");
    // 无顶层 share → 整个响应视作 share。
    let flat = json!({ "pass_code_token": "t2" });
    assert_eq!(pick_share_object(&flat)["pass_code_token"], "t2");
    // 顶层 share 非对象 → 整个响应视作 share（Dart is Map 判断）。
    let weird = json!({ "share": "str", "pass_code_token": "t3" });
    assert_eq!(pick_share_object(&weird)["pass_code_token"], "t3");
}

#[test]
fn search_url_filters_encoded() {
    // 与 PikPak 搜索同构：filters 整串逐字符对齐设计稿再 encodeQueryComponent。
    assert_eq!(
            search_url("lofi beats", "pt1"),
            "https://api-pan.xunlei.com/drive/v1/files?parent_id=*&search=lofi+beats&filters=%7B%22trashed%22%3A%7B%22match%22%3A%22exact%22%2C%22value%22%3A%22false%22%7D%7D&page_token=pt1"
        );
}

#[test]
fn file_from_search_item_maps_fields() {
    let e = json!({
        "id": "f1",
        "name": "a.flac",
        "kind": "drive#folder",
        "size": 123,
        "parent_id": "p0",
    });
    let f = file_from_search_item(&e);
    assert_eq!(f["id"], "f1");
    assert_eq!(f["name"], "a.flac");
    assert_eq!(f["isDir"], true);
    assert_eq!(f["size"], 123);
    assert_eq!(f["parentId"], "p0");
    // 缺字段：isDir 回 false、parentId 回空串；播放只需 id，path 留空。
    let f2 = file_from_search_item(&json!({ "id": "f2", "name": "b.mp3" }));
    assert_eq!(f2["isDir"], false);
    assert_eq!(f2["parentId"], "");
    assert!(f.get("path").is_none());
}

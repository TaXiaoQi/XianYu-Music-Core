use super::*;

#[test]
fn auth_headers_shape() {
    let cred = json!({ "BDUSS": "abc", "STOKEN": "def" });
    let h = auth_headers(&cred);
    assert_eq!(h[0].0, "User-Agent");
    assert!(h[0].1.contains("Chrome/120.0.0.0"));
    assert_eq!(h[1].1, "https://pan.baidu.com/disk/main");
    assert_eq!(h[2].1, "BDUSS=abc; STOKEN=def");
}

#[test]
fn oauth_track_detection() {
    assert!(is_oauth(
        &json!({ "refreshToken": "r", "accessToken": "a" })
    ));
    assert!(is_oauth(&json!({ "accessToken": "a" })));
    assert!(!is_oauth(&json!({ "BDUSS": "b" })));
    assert!(!is_oauth(&json!({ "refreshToken": "" })));
    assert!(!is_oauth(&json!({})));
}

#[test]
fn xpan_url_shape() {
    assert_eq!(
        xpan_url("file", "AT", &[("method", "list"), ("dir", "/")]),
        "https://pan.baidu.com/rest/2.0/xpan/file?access_token=AT&method=list&dir=%2F"
    );
    assert_eq!(
        xpan_url("nas", "AT", &[("method", "uinfo")]),
        "https://pan.baidu.com/rest/2.0/xpan/nas?access_token=AT&method=uinfo"
    );
}

#[test]
fn xpan_item_maps_fields() {
    let e = json!({
        "fs_id": 123,
        "server_filename": "a.flac",
        "isdir": 0,
        "size": 4096,
        "path": "/music/a.flac",
    });
    let f = file_from_xpan_item(&e);
    assert_eq!(f["id"], "123");
    assert_eq!(f["name"], "a.flac");
    assert_eq!(f["path"], "/music/a.flac");
    assert_eq!(f["parentId"], "/music/a.flac");
    assert_eq!(f["isDir"], false);
}

#[test]
fn share_headers_referer_root() {
    let h = share_headers("BDUSS=a");
    assert_eq!(h[1].1, "https://pan.baidu.com/");
    assert_eq!(h[2].1, "BDUSS=a");
}

#[test]
fn randsk_cookie_encoding() {
    assert_eq!(cookie_with_randsk("BDUSS=a", ""), "BDUSS=a");
    assert_eq!(
        cookie_with_randsk("BDUSS=a", "x/y+z"),
        "BDUSS=a; BDCLND=x%2Fy%2Bz"
    );
}

#[test]
fn share_token_pair_from_entry() {
    let e = json!({ "share_id": 12345, "from": "/from/path" });
    let token = format!("{}:{}", jstr(e.get("share_id")), jstr(e.get("from")));
    assert_eq!(token, "12345:/from/path");
    // 转存时拆尾段（split(':').last）。
    assert_eq!(token.rsplit(':').next().unwrap(), "/from/path");
}

#[test]
fn fs_id_to_string() {
    assert_eq!(jstr(Some(&json!(123456))), "123456");
    assert_eq!(jstr(Some(&json!("str-id"))), "str-id");
    assert_eq!(jstr(None), "");
}

#[test]
fn name_fallback_skips_null_only() {
    let e = json!({ "server_filename": "", "filename": "fb.flac" });
    // Dart `??` 只跳 null：空串不回退。
    assert_eq!(
        coalesce_jstr(e.get("server_filename"), e.get("filename")),
        ""
    );
    let e2 = json!({ "filename": "fb.flac" });
    assert_eq!(
        coalesce_jstr(e2.get("server_filename"), e2.get("filename")),
        "fb.flac"
    );
}

#[test]
fn errno_interpretation() {
    assert_eq!(num_i64(json!({ "errno": 0 }).get("errno")), Some(0));
    assert_eq!(num_i64(json!({}).get("errno")), None);
    assert_eq!(num_i64(Some(&json!(2.0))), Some(2));
    assert_eq!(num_i64(Some(&json!(-105))), Some(-105));
}

#[test]
fn sign_cache_roundtrip_and_account_isolation() {
    let k = "unit-test-key";
    assert!(cached_sign(k).is_none());
    store_sign(k, "s1", "s3", 1700000000);
    assert_eq!(
        cached_sign(k),
        Some(("s1".to_string(), "s3".to_string(), 1700000000))
    );
    drop_sign(k);
    assert!(cached_sign(k).is_none());
    // 缓存键按登录态 Cookie 摘要：同账号稳定、异账号隔离。
    let a = sign_cache_key(&json!({ "BDUSS": "aaa" }));
    let b = sign_cache_key(&json!({ "BDUSS": "bbb" }));
    assert_ne!(a, b);
    assert_eq!(a, sign_cache_key(&json!({ "BDUSS": "aaa" })));
}

#[test]
fn search_url_shape() {
    // 2026-10 实测：/api/filesearch 恒 404，真实端点为 /api/search。
    assert_eq!(
        search_url("lofi beats"),
        "https://pan.baidu.com/api/search?dir=/&key=lofi+beats&web=1&clienttype=0&app_id=250528"
    );
    assert_eq!(
            search_url("周深"),
            "https://pan.baidu.com/api/search?dir=/&key=%E5%91%A8%E6%B7%B1&web=1&clienttype=0&app_id=250528"
        );
}

#[test]
fn file_from_search_item_maps_fields() {
    let e = json!({
        "fs_id": 123456,
        "server_filename": "a.flac",
        "isdir": 0,
        "size": 4096,
        "path": "/music/a.flac",
    });
    let f = file_from_search_item(&e);
    assert_eq!(f["id"], "123456");
    assert_eq!(f["name"], "a.flac");
    assert_eq!(f["isDir"], false);
    assert_eq!(f["size"], 4096);
    assert_eq!(f["path"], "/music/a.flac");
    // 响应无 parent_path：parentId 留空。
    assert!(f.get("parentId").is_none());
    // 目录条目 isdir==1。
    let d = file_from_search_item(&json!({ "fs_id": 9, "server_filename": "m", "isdir": 1 }));
    assert_eq!(d["isDir"], true);
    // 缺 server_filename 时回退 name。
    let n = file_from_search_item(&json!({ "fs_id": 7, "name": "b.mp3", "isdir": 0 }));
    assert_eq!(n["name"], "b.mp3");
}

#[test]
fn rate_limited_host_check() {
    assert!(is_rate_limited(&host_of("https://data.d2-ant.baidu.com/x")));
    assert!(is_rate_limited(&host_of("https://speed-limited.xxx.com/y")));
    assert!(!is_rate_limited(&host_of(
        "https://d.pcs.baidu.com/file?x=1"
    )));
    assert_eq!(host_of("https://u:p@host.example:8443/a"), "host.example");
}

#[test]
fn rc4_classic_vector() {
    // RC4 标准测试向量（key="Key", data="Plaintext"）。
    let out = rc4(b"Key", b"Plaintext");
    assert_eq!(
        out,
        vec![0xBB, 0xF3, 0x16, 0xE8, 0xD9, 0x40, 0xAF, 0x0A, 0xD3]
    );
}

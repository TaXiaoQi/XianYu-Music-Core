use super::*;

#[test]
fn cal_sign_official_vector() {
    // 独立实现（PowerShell .NET md5/base64）生成的对照向量，算法逐行
    // 对齐 OpenList drivers/139 calSign。
    assert_eq!(
        cal_sign(
            r#"{"a":"周深歌单123"}"#,
            "1792128233219",
            "abcdefgh12345678"
        ),
        "D6093DD9F20B51DD65ECBA49D16CA220"
    );
    // encodeURIComponent 保留字符语义：!'()* 原样、空格 %20。
    assert_eq!(
        js_encode_uri_component("a b!c*d'e(f)g~h-i_j.k"),
        "a%20b!c*d'e(f)g~h-i_j.k"
    );
    assert_eq!(js_encode_uri_component("周"), "%E5%91%A8");
}

#[test]
fn authorization_roundtrip() {
    let st = parse_authorization(&B64.encode(b"pc:16608240512:1|a|b|9999999999999|c")).unwrap();
    assert_eq!(st.account, "16608240512");
    assert_eq!(st.token, "1|a|b|9999999999999|c");
    assert_eq!(st.expiry_ms, 9999999999999);
    assert_eq!(
        st.basic,
        format!(
            "Basic {}",
            B64.encode(b"pc:16608240512:1|a|b|9999999999999|c")
        )
    );
    // 非法 base64 / 非 pc 前缀 / 空 token → 过期。
    assert!(parse_authorization("%%%").is_err());
    assert!(parse_authorization(&B64.encode(b"xx:a:b")).is_err());
    assert!(parse_authorization(&B64.encode(b"pc:a:")).is_err());
    assert!(parse_authorization(&B64.encode(b"pc:a:short")).is_ok());
}

#[test]
fn format_unix_ts_shape() {
    // 2026-10-16 06:03:53 UTC = 1792130633（PowerShell 独立核验）。
    assert_eq!(format_unix_ts(1792130633), "2026-10-16 06:03:53");
    assert_eq!(format_unix_ts(0), "1970-01-01 00:00:00");
}

#[test]
fn hcy_headers_shape() {
    let h = hcy_headers("Basic eGc=", r#"{"a":1}"#);
    let keys: Vec<&str> = h.iter().map(|(k, _)| k.as_str()).collect();
    for need in [
        "User-Agent",
        "Accept",
        "Authorization",
        "Caller",
        "CMS-DEVICE",
        "mcloud-channel",
        "mcloud-client",
        "mcloud-route",
        "mcloud-sign",
        "mcloud-version",
        "Origin",
        "Referer",
        "x-DeviceInfo",
        "x-huawei-channelSrc",
        "x-inner-ntwk",
        "x-m4c-caller",
        "x-m4c-src",
        "x-SvcType",
        "X-Yun-Api-Version",
        "X-Yun-App-Channel",
        "X-Yun-Channel-Source",
        "X-Yun-Client-Info",
        "X-Yun-Module-Type",
        "X-Yun-Svc-Type",
        "Inner-Hcy-Router-Https",
    ] {
        assert!(keys.contains(&need), "missing {need}");
    }
    let sign = h.iter().find(|(k, _)| k == "mcloud-sign").unwrap();
    let parts: Vec<&str> = sign.1.split(',').collect();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[2].len(), 32);
    assert_eq!(parts[2].to_uppercase(), parts[2]);
}

#[test]
fn list_body_shape() {
    let b = list_body("/", "");
    assert_eq!(b["parentFileId"], "/");
    assert_eq!(b["orderBy"], "updated_at");
    assert_eq!(b["pageInfo"]["pageSize"], json!(100));
    assert_eq!(b["pageInfo"]["pageCursor"], "");
    let b2 = list_body("/", "CUR1");
    assert_eq!(b2["pageInfo"]["pageCursor"], "CUR1");
    // 旧约定 "root"/空 归一为 "/"（实测 hcy 对 "root" 回空列表）。
    assert_eq!(list_body("root", "")["parentFileId"], "/");
    assert_eq!(list_body("", "")["parentFileId"], "/");
    assert_eq!(list_body("abc", "")["parentFileId"], "abc");
}

#[test]
fn item_mapping() {
    let e = json!({
        "fileId": "f1",
        "name": "song.flac",
        "type": "file",
        "size": 9,
        "parentFileId": "p9",
    });
    let f = file_from_item(&e);
    assert_eq!(f["id"], "f1");
    assert_eq!(f["name"], "song.flac");
    assert_eq!(f["isDir"], false);
    assert_eq!(f["size"], 9);
    assert_eq!(f["parentId"], "p9");
    let d = file_from_item(&json!({ "fileId": "d1", "name": "相册", "type": "folder" }));
    assert_eq!(d["isDir"], true);
    assert_eq!(d["parentId"], "");
}

#[test]
fn jstr_semantics() {
    assert_eq!(jstr(Some(&json!("a"))), "a");
    assert_eq!(jstr(Some(&json!(5))), "5");
    assert_eq!(jstr(Some(&json!(null))), "");
    assert_eq!(jstr(None), "");
}

#[test]
fn content_item_mapping() {
    let e = json!({
        "contentId": "c1",
        "contentName": "a.flac",
        "isCatalog": 0,
        "contentSize": 123,
        "parentCatalogId": "p9",
    });
    let f = file_from_content(&e, "root");
    assert_eq!(f["id"], "c1");
    assert_eq!(f["name"], "a.flac");
    assert_eq!(f["isDir"], false);
    assert_eq!(f["size"], 123);
    assert_eq!(f["parentId"], "p9");
}

#[test]
fn share_list_body_shape() {
    let r = &share_list_body("GUID1", "k3")["getOutLinkInfoReq"];
    assert_eq!(r["linkID"], "GUID1");
    assert_eq!(r["passwd"], "k3");
    // 根目录 pCaID 固定字符串 "root"（空串/-1/0 实测均回空列表）。
    assert_eq!(r["pCaID"], "root");
    assert_eq!(r["bNum"], json!(1));
    assert_eq!(r["eNum"], json!(100));
    assert_eq!(r["srtDr"], json!(1));
    assert_eq!(r["caSrt"], "");
    assert_eq!(r["coSrt"], "");
}

#[test]
fn share_dl_body_shape() {
    let r = &share_dl_body("GUID1", "/caID/coID", "16608240512")["dlFromOutLinkReqV3"];
    assert_eq!(r["linkID"], "GUID1");
    assert_eq!(r["account"], "16608240512");
    assert_eq!(r["coIDLst"]["item"], json!(["/caID/coID"]));
}

#[test]
fn outlink_item_mapping() {
    // 2026-10 新协议 coLst 条目：path 优先作 id（dlFromOutLinkV3 用它），
    // 缺失回落 coID；目录条目不进 coLst。
    let f = file_from_outlink(&json!({
        "coID": "FlhXF9",
        "coName": "天天-陶喆.flac",
        "coType": 2,
        "coSize": 29768198,
        "path": "/FlhXF9",
    }));
    assert_eq!(f["id"], "/FlhXF9");
    assert_eq!(f["name"], "天天-陶喆.flac");
    assert_eq!(f["isDir"], json!(false));
    assert_eq!(f["size"], json!(29768198));
    let f2 = file_from_outlink(&json!({ "coID": "X1", "coName": "a.mp3" }));
    assert_eq!(f2["id"], "X1");
    assert_eq!(f2["name"], "a.mp3");
}

#[test]
fn share_headers_signed_shape() {
    let h = share_headers_signed(r#"{"getOutLinkInfoReq":{"linkID":"G"}}"#);
    let keys: Vec<&str> = h.iter().map(|(k, _)| k.as_str()).collect();
    // 匿名分享网关头：不带 Authorization / Caller。
    assert!(!keys.contains(&"Authorization"));
    assert!(!keys.contains(&"Caller"));
    for need in [
        "CMS-DEVICE",
        "mcloud-sign",
        "mcloud-client",
        "X-Yun-Module-Type",
    ] {
        assert!(keys.contains(&need), "missing {need}");
    }
    let ct = h.iter().find(|(k, _)| *k == "Content-Type").unwrap();
    assert_eq!(ct.1, "application/json;charset=UTF-8");
    let sign = h.iter().find(|(k, _)| k == "mcloud-sign").unwrap();
    let parts: Vec<&str> = sign.1.split(',').collect();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[2].len(), 32);
    assert_eq!(parts[2].to_uppercase(), parts[2]);
}

#[test]
fn redirect_resolution() {
    assert_eq!(
        resolve_url("https://a.com/x", "https://b.com/y"),
        "https://b.com/y"
    );
    assert_eq!(
        resolve_url("https://a.com/x", "//b.com/y"),
        "https://b.com/y"
    );
    assert_eq!(resolve_url("https://a.com/x", "/y"), "https://a.com/y");
    assert_eq!(resolve_url("https://a.com/x/y", "z"), "https://a.com/x/z");
}

#[test]
fn xml_tag_extract() {
    let xml = "<root><return>0</return><token>abc|1|d|1792|</token><desc>ok</desc></root>";
    assert_eq!(xml_tag(xml, "return").as_deref(), Some("0"));
    assert_eq!(xml_tag(xml, "token").as_deref(), Some("abc|1|d|1792|"));
    assert_eq!(xml_tag(xml, "missing"), None);
}

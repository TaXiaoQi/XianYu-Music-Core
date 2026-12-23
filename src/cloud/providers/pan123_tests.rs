use super::*;

#[test]
fn md5_hex_vectors() {
    // 对齐 Dart md5Hex：小写 hex。
    assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(md5_hex("中文"), "a7bac2239fcdcb3a067903d8077c4a07");
}

#[test]
fn crc32_ieee_vectors() {
    // 标准向量（与 Go crc32.ChecksumIEEE 同为 IEEE 实现）。
    assert_eq!(crc32_ieee(b""), 0);
    assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    assert_eq!(
        crc32_ieee(b"The quick brown fox jumps over the lazy dog"),
        0x414F_A339
    );
}

#[test]
fn auth_headers_shape() {
    let h = auth_headers("tok123");
    assert_eq!(h[0].0, "User-Agent");
    assert_eq!(h[1].1, "https://yun.123pan.com/");
    assert_eq!(
        h[2],
        ("Origin".to_string(), "https://yun.123pan.com".to_string())
    );
    assert_eq!(h[3], ("Platform".to_string(), "web".to_string()));
    assert_eq!(h[4], ("App-Version".to_string(), "3".to_string()));
    assert_eq!(h[5].1, "Bearer tok123");
    // 空 token 不带 Authorization。
    let h0 = auth_headers("");
    assert_eq!(h0.len(), 5);
    assert!(!h0.iter().any(|(k, _)| k == "Authorization"));
}

#[test]
fn sign_url_shape() {
    // 签名段 {timeSign}={ts}-{rand}-{dataSign} 追加在 query 之后。
    assert_eq!(
        sign_url(
            "/b/api/user/info",
            "",
            &("123".to_string(), "1790000000-42-456".to_string()),
        ),
        "https://yun.123pan.com/b/api/user/info?123=1790000000-42-456"
    );
    assert_eq!(
        sign_url(
            "/b/api/file/list/new",
            "driveId=0&Page=1",
            &("9".to_string(), "1-2-3".to_string()),
        ),
        "https://yun.123pan.com/b/api/file/list/new?driveId=0&Page=1&9=1-2-3"
    );
}

#[test]
fn url_builders_yun_host_and_signed() {
    // 全部 URL 迁 yun.123pan.com 且以 {timeSign}={ts}-{rand}-{sign} 结尾。
    let u = list_url("0", 1);
    assert!(u.starts_with(
            "https://yun.123pan.com/b/api/file/list/new?driveId=0&limit=100&next=0&orderBy=file_id&orderDirection=desc&parentFileId=0&trashed=false&SearchData=&Page=1&OnlyLookAbnormalFile=0&event=homeListFile&operateType=4&inDirectSpace=false&"
        ));
    let s = search_url("lo fi", 2);
    assert!(s.contains("SearchData=lo+fi"));
    assert!(s.contains("&Page=2&"));
    assert!(s.starts_with("https://yun.123pan.com/b/api/file/list/new?"));
    let g = share_get_url("abc123", "pwd9");
    assert!(g.starts_with(
            "https://yun.123pan.com/b/api/share/get?limit=100&next=0&orderBy=file_id&orderDirection=desc&parentFileId=0&Page=1&shareKey=abc123&PassCode=pwd9&SharePwd=pwd9&"
        ));
    let file_ids = serde_json::to_string(&json!([{ "FileId": "42" }])).unwrap();
    assert_eq!(file_ids, r#"[{"FileId":"42"}]"#);
    let d = share_download_info_url("s1", "", &file_ids);
    assert!(d.starts_with(
            "https://yun.123pan.com/b/api/share/download/info?shareKey=s1&PassCode=&SharePwd=&fileIds=%5B%7B%22FileId%22%3A%2242%22%7D%5D&"
        ));
    let dl = download_info_url("42");
    assert!(dl.starts_with("https://yun.123pan.com/b/api/file/download_info?driveId=0&fileId=42&"));
    // 尾段签名值形如 {ts}-{rand}-{sign}（两个 -），键为 timeSign 数值串。
    let kv = dl.rsplit('&').next().unwrap();
    let (k, v) = kv.split_once('=').unwrap();
    assert!(!k.is_empty());
    assert_eq!(v.matches('-').count(), 2);
}

#[test]
fn file_from_search_item_maps_fields() {
    // 新网关 PascalCase；S3KeyFlag/Etag 复合塞进 token。
    let e = json!({
        "FileId": "f1",
        "FileName": "a.flac",
        "Type": 0,
        "Size": 123,
        "parentFileId": "p0",
        "S3KeyFlag": "s3k",
        "Etag": "et1",
    });
    let f = file_from_search_item(&e);
    assert_eq!(f["id"], "f1");
    assert_eq!(f["name"], "a.flac");
    assert_eq!(f["isDir"], false);
    assert_eq!(f["size"], 123);
    assert_eq!(f["parentId"], "p0");
    assert_eq!(f["token"], "S3KeyFlag:s3k|Etag:et1");
    // type==1 判目录；parentFileId 缺失回空串（搜索无目录上下文）；
    // 旧接口 camelCase 字段兜底；无 S3KeyFlag/Etag 时 token 保持 null。
    let d = file_from_search_item(&json!({ "fileId": 9, "filename": "dir", "type": 1 }));
    assert_eq!(d["isDir"], true);
    assert_eq!(d["id"], "9");
    assert_eq!(d["parentId"], "");
    assert!(d["token"].is_null());
}

#[test]
fn s3_token_and_param_roundtrip() {
    assert_eq!(
        s3_token("s3k", "et1").as_deref(),
        Some("S3KeyFlag:s3k|Etag:et1")
    );
    // 单边缺省仍编码另一边；全空 None。
    assert_eq!(s3_token("", "et1").as_deref(), Some("Etag:et1"));
    assert_eq!(s3_token("s3k", "").as_deref(), Some("S3KeyFlag:s3k"));
    assert_eq!(s3_token("", ""), None);
    let tok = s3_token("s3k", "et1").unwrap();
    assert_eq!(token_param(&tok, "S3KeyFlag"), Some("s3k"));
    assert_eq!(token_param(&tok, "Etag"), Some("et1"));
    assert_eq!(token_param(&tok, "Other"), None);
    // 值含 '|' 不产生（编码端不含分隔符），空值段被过滤。
    assert_eq!(token_param("S3KeyFlag:|Etag:", "Etag"), None);
}

#[test]
fn unwrap_interstitial_url_cases() {
    use base64::Engine as _;
    let real = "https://download.example.com/file.flac";
    // 标准字母表（含 +/= padding，percent 编码后入查询串）。
    let b64 = base64::engine::general_purpose::STANDARD.encode(real);
    let inter = format!(
        "https://web-pro2.cjjd18.com/index?params={}&is_s3=1",
        urlencoding::encode(&b64)
    );
    assert_eq!(unwrap_interstitial_url(&inter), real);
    // URL_SAFE 无 padding 变体兜底。
    let b64u = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(real);
    let inter2 = format!("https://x/index?params={b64u}");
    assert_eq!(unwrap_interstitial_url(&inter2), real);
    // 无 params / 非 base64：原样返回。
    assert_eq!(
        unwrap_interstitial_url("https://a.com/b.mp3"),
        "https://a.com/b.mp3"
    );
    assert_eq!(
        unwrap_interstitial_url("https://a.com/b?x=1"),
        "https://a.com/b?x=1"
    );
}

#[test]
fn extract_download_url_cases() {
    // 纯 URL 字符串。
    assert_eq!(extract_download_url(&json!("http://a/b")), "http://a/b");
    // JSON 串内嵌 DownloadUrl。
    assert_eq!(
        extract_download_url(&json!(r#"{"DownloadUrl":"http://x/1"}"#)),
        "http://x/1"
    );
    // JSON 串里再嵌 JSON 串（双层）。
    assert_eq!(
        extract_download_url(&json!(
            r#"{"DownloadUrl":"{\"download_url\":\"http://y/2\"}"}"#
        )),
        "http://y/2"
    );
    // 对象 + 小驼峰键。
    assert_eq!(
        extract_download_url(&json!({ "downloadUrl": "http://z/3" })),
        "http://z/3"
    );
    // backup 兜底。
    assert_eq!(
        extract_download_url(&json!({ "DownloadUrl": "no", "backup_download_url": "http://b/4" })),
        "http://b/4"
    );
    assert_eq!(
        extract_download_url(&json!({ "BackupDownloadUrl": "http://b/5" })),
        "http://b/5"
    );
    // 非法与缺失。
    assert_eq!(extract_download_url(&json!("not-json")), "");
    assert_eq!(extract_download_url(&json!({ "DownloadUrl": "" })), "");
    assert_eq!(extract_download_url(&Value::Null), "");
}

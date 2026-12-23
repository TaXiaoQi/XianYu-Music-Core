use super::*;

#[test]
fn brand_constants() {
    assert_eq!(brand_of("quark").api_host, "drive-pc.quark.cn");
    // 夸克 pr=ucpro；UC 2026-10-16 起切 UCBrowser（ucpro 通道拒 Web
    // Cookie，PC 实测 401 guest / UCBrowser 200）。
    assert_eq!(brand_of("quark").pr, "ucpro");
    assert_eq!(brand_of("uc").pr, "UCBrowser");
    assert_eq!(common_query(&QUARK), "pr=ucpro&fr=pc&sys=win32&ve=3.23.2");
}

#[test]
fn auth_headers_shape() {
    let cred = json!({ "kps": "a", "sign": "b" });
    let h = auth_headers(&QUARK, &cred);
    assert!(h[0].1.contains("quark-cloud-drive/2.5.20"));
    assert_eq!(h[1].1, "https://pan.quark.cn/");
    assert_eq!(h[2].1, "kps=a; sign=b");
}

#[test]
fn extract_url_array_and_object() {
    assert_eq!(
        extract_download_url(&json!([{ "download_url": "http://x" }])),
        Some("http://x".to_string())
    );
    assert_eq!(
        extract_download_url(&json!({ "download_url": "http://y" })),
        Some("http://y".to_string())
    );
    assert_eq!(extract_download_url(&json!({ "download_url": "" })), None);
}

#[test]
fn search_url_shape() {
    // 两家仅域名与 pr 不同，query 其余逐字一致（网页端抓包形态：q= 关键词）。
    assert_eq!(
            search_url(&QUARK, "lofi beats", 2),
            "https://drive-pc.quark.cn/1/clouddrive/file/search?pr=ucpro&fr=pc&_page=2&_size=50&_fetch_total=1&_sort=file_type:desc,updated_at:desc&_is_hl=1&q=lofi+beats"
        );
    assert_eq!(
            search_url(&UC, "flac", 1),
            "https://pc-api.uc.cn/1/clouddrive/file/search?pr=UCBrowser&fr=pc&_page=1&_size=50&_fetch_total=1&_sort=file_type:desc,updated_at:desc&_is_hl=1&q=flac"
        );
}

#[test]
fn list_dir_url_shape() {
    // 网页端抓包形态：_fetch_total=1 必带，否则响应无 _total、翻页失效。
    assert_eq!(
            list_dir_url(&QUARK, 2, "fidabc"),
            "https://drive-pc.quark.cn/1/clouddrive/file?pr=ucpro&fr=pc&sys=win32&ve=3.23.2&_page=2&_size=100&_fetch_total=1&pdir_fid=fidabc&_sort=file_type:asc,file_name:asc"
        );
    assert_eq!(
            list_dir_url(&UC, 1, "fid/含特殊 字符"),
            "https://pc-api.uc.cn/1/clouddrive/file?pr=UCBrowser&fr=pc&sys=win32&ve=3.23.2&_page=1&_size=100&_fetch_total=1&pdir_fid=fid%2F%E5%90%AB%E7%89%B9%E6%AE%8A+%E5%AD%97%E7%AC%A6&_sort=file_type:asc,file_name:asc"
        );
}

#[test]
fn file_from_search_item_maps_fields() {
    let e = json!({
        "fid": "fid1",
        "file_name": "a.flac",
        "dir": 1,
        "size": 123,
        "pdir_fid": "p0",
        "fid_token": "tok",
    });
    let f = file_from_search_item(&e);
    assert_eq!(f["id"], "fid1");
    assert_eq!(f["name"], "a.flac");
    assert_eq!(f["isDir"], true);
    assert_eq!(f["size"], 123);
    assert_eq!(f["parentId"], "p0");
    assert_eq!(f["token"], "tok");
    // 搜索无目录上下文：path 留空。
    assert!(f.get("path").is_none());
    // 缺字段：isDir 回 false、token 留空。
    let f2 = file_from_search_item(&json!({ "fid": "fid2", "file_name": "b.mp3" }));
    assert_eq!(f2["isDir"], false);
    assert_eq!(f2["parentId"], "");
    assert!(f2.get("token").is_none());
}

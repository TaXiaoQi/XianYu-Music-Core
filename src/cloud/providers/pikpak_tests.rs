use super::*;

#[test]
fn md5_hex_vectors() {
    // 对齐 Dart md5Hex：小写 hex（登录密码传 md5）。
    assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
}

#[test]
fn uuid_v4_format() {
    // 对齐 Dart uuidV4：小写、连字符分段 8-4-4-4-12，版本 4、变体 8/9/a/b。
    let u = uuid_v4();
    let parts: Vec<&str> = u.split('-').collect();
    assert_eq!(parts.len(), 5);
    assert_eq!(
        parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
        vec![8, 4, 4, 4, 12]
    );
    assert!(u.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
    assert!(u.chars().all(|c| !c.is_ascii_uppercase()));
    assert_eq!(parts[2].chars().next(), Some('4'));
    assert!(['8', '9', 'a', 'b'].contains(&parts[3].chars().next().unwrap()));
}

#[test]
fn api_headers_shape() {
    let h = api_headers("at1");
    assert_eq!(h[0].1, UA);
    assert_eq!(h[1].1, "Bearer at1");
    assert_eq!(
        h[2],
        ("Content-Type".to_string(), "application/json".to_string())
    );
    // 空 token 不带 Authorization（对齐 Dart if (accessToken.isNotEmpty)）。
    let h0 = api_headers("");
    assert_eq!(h0.len(), 2);
    assert!(!h0.iter().any(|(k, _)| k == "Authorization"));
}

#[test]
fn files_list_url_filters_encoded() {
    // filters 整串逐字符对齐 Dart jsonEncode 输出再 encodeQueryComponent。
    assert_eq!(
            files_list_url("", ""),
            "https://api-drive.mypikpak.com/drive/v1/files?parent_id=&limit=100&page_token=&filters=%7B%22phase%22%3A%7B%22in%22%3A%5B%22PHASE_TYPE_COMPLETE%22%5D%7D%2C%22trashed%22%3A%7B%22in%22%3Afalse%7D%7D"
        );
    assert_eq!(
            files_list_url("ab cd", "tok"),
            "https://api-drive.mypikpak.com/drive/v1/files?parent_id=ab+cd&limit=100&page_token=tok&filters=%7B%22phase%22%3A%7B%22in%22%3A%5B%22PHASE_TYPE_COMPLETE%22%5D%7D%2C%22trashed%22%3A%7B%22in%22%3Afalse%7D%7D"
        );
}

#[test]
fn share_detail_url_has_client_id() {
    assert_eq!(
            share_detail_url("sid1", "pwd 9"),
            "https://api-drive.mypikpak.com/drive/v1/share/detail?share_id=sid1&pass_code=pwd+9&client_id=YNxT9w7GMdWvEOKa"
        );
    assert_eq!(
        file_meta_url("f/1"),
        "https://api-drive.mypikpak.com/drive/v1/files/f%2F1"
    );
}

#[test]
fn search_url_filters_encoded() {
    // 搜索 filters 整串逐字符对齐设计稿再 encodeQueryComponent。
    assert_eq!(
            search_url("lofi beats", ""),
            "https://api-drive.mypikpak.com/drive/v1/files?parent_id=*&search=lofi+beats&filters=%7B%22trashed%22%3A%7B%22match%22%3A%22exact%22%2C%22value%22%3A%22false%22%7D%7D&page_token="
        );
    assert_eq!(
            search_url("flac", "pt1"),
            "https://api-drive.mypikpak.com/drive/v1/files?parent_id=*&search=flac&filters=%7B%22trashed%22%3A%7B%22match%22%3A%22exact%22%2C%22value%22%3A%22false%22%7D%7D&page_token=pt1"
        );
}

#[test]
fn file_from_search_item_maps_fields() {
    let e = json!({
        "id": "f1",
        "name": "a.flac",
        "kind": "drive#file",
        "size": 123,
        "parent_id": "p0",
    });
    let f = file_from_search_item(&e);
    assert_eq!(f["id"], "f1");
    assert_eq!(f["name"], "a.flac");
    assert_eq!(f["isDir"], false);
    assert_eq!(f["size"], 123);
    assert_eq!(f["parentId"], "p0");
    // 目录 kind 判定；parentId 缺省回空串。
    let d = file_from_search_item(&json!({ "id": "d1", "name": "dir", "kind": "drive#folder" }));
    assert_eq!(d["isDir"], true);
    assert_eq!(d["parentId"], "");
    // 播放只需 id：path 留空。
    assert!(f.get("path").is_none());
}

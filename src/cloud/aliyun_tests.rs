use super::*;

#[test]
fn share_item_fallbacks() {
    let e = json!({ "share_file_id": "s1", "file_name": "a.flac", "type": "file", "size": 10 });
    let f = file_from_share_item(&e);
    assert_eq!(f["id"], "s1");
    assert_eq!(f["name"], "a.flac");
    assert_eq!(f["isDir"], false);
}

#[test]
fn cred_cache_expiry_fields() {
    // 缓存有效期字段缺省为 0：必走刷新路径（网络调用），这里仅验证解析容错
    let cred = json!({ "accessToken": "a", "accessExpireMs": "" });
    let expire: i64 = cred
        .get("accessExpireMs")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    assert_eq!(expire, 0);
}

#[test]
fn search_body_shape() {
    let b = search_body("drv1", "周深", 200);
    assert_eq!(b["drive_id"], "drv1");
    assert_eq!(b["keyword"], "周深");
    assert_eq!(b["limit"], json!(100));
    assert_eq!(b["offset"], json!(200));
    assert_eq!(b["fields"], "*");
}

#[test]
fn search_items_mapping() {
    // 搜索响应 items 与 file/list 同构：播放（get_download_url）只需 file_id。
    let items = json!([
        { "file_id": "f1", "name": "a.flac", "type": "file", "size": 123, "parent_file_id": "p0" },
        { "file_id": "f2", "name": "dir", "type": "folder" },
    ]);
    let files = files_from_items(&items);
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["id"], "f1");
    assert_eq!(files[0]["name"], "a.flac");
    assert_eq!(files[0]["isDir"], false);
    assert_eq!(files[0]["size"], 123);
    assert_eq!(files[0]["parentId"], "p0");
    assert_eq!(files[1]["isDir"], true);
    assert_eq!(files[1]["size"], 0);
}

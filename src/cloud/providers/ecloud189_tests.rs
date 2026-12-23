use super::*;

#[test]
fn headers_cookie_conditional() {
    let h = auth_headers("SESSION=x");
    assert_eq!(h[0].1, UA);
    assert_eq!(h[1].1, "https://cloud.189.cn/web/main/");
    assert_eq!(h[2].1, "application/json;charset=UTF-8");
    assert_eq!(h[3].0, "Cookie");
    assert_eq!(h[3].1, "SESSION=x");
    // 空串不带 Cookie 头。
    assert_eq!(auth_headers("").len(), 3);
}

#[test]
fn dir_flag_semantics() {
    // list 目录用严格布尔。
    assert!(dart_bool(json!({ "dir": true }).get("dir")));
    assert!(!dart_bool(Some(&json!(1))));
    assert!(!dart_bool(None));
    // 分享用布尔或数值 1。
    assert!(dir_flag_189(Some(&json!(true))));
    assert!(dir_flag_189(Some(&json!(1))));
    assert!(dir_flag_189(Some(&json!(1.0))));
    assert!(!dir_flag_189(Some(&json!("1"))));
    assert!(!dir_flag_189(None));
}

#[test]
fn file_id_default() {
    assert_eq!(file_id_of(&json!({ "fileId": 999 })), "999");
    assert_eq!(file_id_of(&json!({ "fileId": "f-1" })), "f-1");
    assert_eq!(file_id_of(&json!({})), "-1");
    assert_eq!(file_id_of(&json!({ "fileId": null })), "-1");
}

#[test]
fn xml_text_extracts_sharevo() {
    // 2026-10-23 实测报文（截取）：平铺标量、值两端无空白。
    let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><shareVO><fileId>725191279626469549</fileId><fileName>Falling U (爱上你)-T-ara.flac</fileName><fileSize>28002902</fileSize><isFolder>false</isFolder><needAccessCode>1</needAccessCode><expireTime>0</expireTime></shareVO>";
    assert_eq!(
        xml_text(xml, "fileId").as_deref(),
        Some("725191279626469549")
    );
    assert_eq!(xml_text(xml, "isFolder").as_deref(), Some("false"));
    assert_eq!(xml_text(xml, "fileSize").as_deref(), Some("28002902"));
    assert_eq!(xml_text(xml, "shareId"), None);
    assert_eq!(xml_text(xml, "missing"), None);
}

#[test]
fn xml_blocks_extracts_entries() {
    let xml = "<listShareDirResponse><count>2</count><fileShareResponseInfos><fileId>a1</fileId><fileName>甲.flac</fileName><isDir>false</isDir></fileShareResponseInfos><fileShareResponseInfos><fileId>b2</fileId><fileName>专辑</fileName><isDir>true</isDir></fileShareResponseInfos></listShareDirResponse>";
    let blocks = xml_blocks(xml, "fileShareResponseInfos");
    assert_eq!(blocks.len(), 2);
    assert_eq!(xml_text(&blocks[0], "fileId").as_deref(), Some("a1"));
    assert_eq!(xml_text(&blocks[0], "isDir").as_deref(), Some("false"));
    assert_eq!(xml_text(&blocks[1], "fileId").as_deref(), Some("b2"));
    assert_eq!(xml_text(&blocks[1], "isDir").as_deref(), Some("true"));
    assert!(xml_blocks(xml, "nonexistent").is_empty());
}

#[test]
fn access_code_body_rule() {
    // 错误码 HTTP 200 + <success>false</success>；成功为空体。
    assert!(!access_code_ok(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><successResp><success>false</success></successResp>"
        ));
    assert!(access_code_ok(""));
    assert!(access_code_ok(
        "<successResp><success>true</success></successResp>"
    ));
}

#[test]
fn poll_url_and_state() {
    assert_eq!(
        check_task_url("T1"),
        "https://cloud.189.cn/api/open/batch/checkBatchTask.action?taskId=T1"
    );
    assert_eq!(
        check_task_url("a b"),
        "https://cloud.189.cn/api/open/batch/checkBatchTask.action?taskId=a+b"
    );
    assert!(task_done("2"));
    assert!(!task_done("1"));
    assert!(!task_done(""));
}

#[test]
fn task_status_num_or_str() {
    // taskStatus 数值 2 与字符串 "2" 均视为完成。
    let j = json!({ "data": { "taskStatus": 2 } });
    let state = jstr(j.pointer("/data/taskStatus"));
    assert_eq!(state, "2");
    assert!(task_done(&state));
    let j2 = json!({ "data": { "taskStatus": "2" } });
    assert!(task_done(&jstr(j2.pointer("/data/taskStatus"))));
}

#[test]
fn search_url_shape() {
    // 无 /api 前缀 + recursive/mediaType 参数（对齐同域 Cookie 实现抓包）。
    assert_eq!(
            search_url("lo fi", 2),
            "https://cloud.189.cn/open/file/searchFiles.action?folderId=-11&pageSize=60&pageNum=2&recursive=1&mediaType=0&filename=lo+fi"
        );
    assert_eq!(
            search_url("周深", 1),
            "https://cloud.189.cn/open/file/searchFiles.action?folderId=-11&pageSize=60&pageNum=1&recursive=1&mediaType=0&filename=%E5%91%A8%E6%B7%B1"
        );
}

#[test]
fn file_from_search_item_maps_fields() {
    // 列表形态键名。
    let f = file_from_search_item(&json!({
        "id": "f1", "name": "a.flac", "dir": true, "size": 123,
    }));
    assert_eq!(f["id"], "f1");
    assert_eq!(f["name"], "a.flac");
    assert_eq!(f["isDir"], true);
    assert_eq!(f["size"], 123);
    // 分享形态键名兜底（fileId/fileName/isDir/fileSize）。
    let f2 = file_from_search_item(&json!({
        "fileId": 999, "fileName": "b.mp3", "isDir": false, "fileSize": 9,
    }));
    assert_eq!(f2["id"], "999");
    assert_eq!(f2["name"], "b.mp3");
    assert_eq!(f2["isDir"], false);
    assert_eq!(f2["size"], 9);
    // 播放只需 id，parentId/path 留空。
    assert!(f.get("parentId").is_none());
    assert!(f.get("path").is_none());
}

#[test]
fn redirect_url_resolution() {
    assert_eq!(
        absolute_url("https://a.com/x", "https://b.com/y").as_deref(),
        Some("https://b.com/y")
    );
    assert_eq!(
        absolute_url("https://a.com/x", "//b.com/y").as_deref(),
        Some("https://b.com/y")
    );
    assert_eq!(
        absolute_url("https://a.com/x", "/y?z=1").as_deref(),
        Some("https://a.com/y?z=1")
    );
    assert_eq!(absolute_url("https://a.com/x", "y"), None);
}

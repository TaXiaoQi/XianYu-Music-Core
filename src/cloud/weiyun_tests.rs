use super::*;

#[test]
fn goapi_headers_cookie_conditional() {
    let h = goapi_headers(&json!({ "cookie": "a=1; b=2", "openid": "o" }));
    assert_eq!(h[0].1, UA);
    assert_eq!(h[1].1, "https://www.weiyun.com/");
    assert_eq!(h[2].0, "Cookie");
    assert_eq!(h[2].1, "a=1; b=2");
    // cookie 缺失/为空时不带 Cookie 头。
    assert_eq!(goapi_headers(&json!({ "openid": "o" })).len(), 2);
    assert_eq!(goapi_headers(&json!({ "cookie": "" })).len(), 2);
}

#[test]
fn req_header_shape() {
    // 旧分享网关头（parse_share/transfer_share 仍在用）。
    let h = req_header();
    assert_eq!(h["cmd"], json!(12001));
    assert_eq!(h["appid"], "30013");
    assert_eq!(h["version"], "3.9.9");
    assert_eq!(h["major_version"], "3");
    assert_eq!(h["fix_version"], "9");
}

#[test]
fn token_info_by_wy_uf() {
    // openid 登录（QQ/微信）：token_type 3 + login_key_type 1540。
    let t = token_info(&cookie_pairs(&json!({
        "cookie": "wy_uf=2; weiyun_qq_openid=OZ; uin=o123"
    })));
    assert_eq!(t["token_type"], json!(3));
    assert_eq!(t["login_key_type"], json!(1540));
    // QQ 快捷登录：p_skey 优先，缺省回退 skey。
    let t2 = token_info(&cookie_pairs(&json!({ "cookie": "skey=@abc" })));
    assert_eq!(t2["token_type"], json!(0));
    assert_eq!(t2["login_key_value"], "@abc");
    let t3 = token_info(&cookie_pairs(&json!({ "cookie": "p_skey=P1; skey=@abc" })));
    assert_eq!(t3["login_key_value"], "P1");
    // access_token（微信登录）。
    let t4 = token_info(&cookie_pairs(
        &json!({ "cookie": "wy_uf=1; openid=oX; access_token=T" }),
    ));
    assert_eq!(t4["token_type"], json!(1));
    assert_eq!(t4["login_key_value"], "T");
}

#[test]
fn goapi_header_shape() {
    let token = json!({ "token_type": 3, "login_key_type": 1540 });
    let h = goapi_header(2208, &token);
    assert_eq!(h["cmd"], json!(2208));
    assert_eq!(h["appid"], json!(30013)); // 数字。
    assert_eq!(h["version"], json!(3)); // 数字。
    assert_eq!(h["user_flag"], json!(3)); // = token_type。
    assert_eq!(h["qq_openid"], "");
    assert!(h["seq"].is_i64());
}

#[test]
fn goapi_body_double_serialization() {
    // req_header/req_body 均为 JSON **字符串**（双层序列化），业务
    // 数据键带 ".weiyun.{cmdName}MsgReq_body" 前缀。
    let cmd_name = "DiskDirList";
    let outer = json!({
        "req_header": serde_json::to_string(&goapi_header(2208, &token_info(&[]))).unwrap(),
        "req_body": serde_json::to_string(&json!({
            "ReqMsg_body": {
                "ext_req_head": {
                    "token_info": { "token_type": 3 },
                    "language_info": { "language_type": 2052 },
                },
                format!(".weiyun.{cmd_name}MsgReq_body"): { "dir_key": "k1" },
            }
        }))
        .unwrap(),
    });
    assert!(outer["req_header"].is_string());
    assert!(outer["req_body"].is_string());
    let inner: Value = serde_json::from_str(outer["req_body"].as_str().unwrap()).unwrap();
    assert_eq!(
        inner["ReqMsg_body"][&format!(".weiyun.{cmd_name}MsgReq_body")]["dir_key"],
        "k1"
    );
    assert_eq!(
        inner["ReqMsg_body"]["ext_req_head"]["language_info"]["language_type"],
        2052
    );
}

#[test]
fn goapi_url_and_retcode_parse() {
    // URL 形态：g_tk 取 wyctoken cookie，query 带 cmd。
    let pairs = cookie_pairs(&json!({ "cookie": "wyctoken=WT%201; a=b" }));
    let wyctoken = cookie_get(&pairs, "wyctoken");
    let url = format!(
        "https://www.weiyun.com/webapp/json/weiyunQdisk/DiskDirList?g_tk={}&cmd=2208",
        http::url_encode(wyctoken)
    );
    assert!(url.contains("g_tk=WT%25201"), "wyctoken 需二次编码: {url}");
    assert!(url.ends_with("cmd=2208"));
    // 响应：data|result 包 rsp_header.retcode 与 RspMsg_body（字符串）。
    let resp = json!({
        "data": {
            "rsp_header": { "retcode": 0, "cmdname": "DiskDirList" },
            "rsp_body": { "RspMsg_body": "{\"dir_list\":[],\"file_list\":[]}" },
        }
    });
    let result = resp.get("data").unwrap();
    assert_eq!(result.pointer("/rsp_header/retcode"), Some(&json!(0)));
    let msg = result
        .pointer("/rsp_body/RspMsg_body")
        .unwrap()
        .as_str()
        .unwrap();
    let parsed: Value = serde_json::from_str(msg).unwrap();
    assert!(parsed["file_list"].is_array());
}

#[test]
fn share_key_extraction() {
    let body = r#"var cfg = {"share_key" : "abc123XYZ", "x": 1};"#;
    assert_eq!(extract_share_key(body).as_deref(), Some("abc123XYZ"));
    assert_eq!(extract_share_key("no match here"), None);
}

#[test]
fn dir_entry_fallbacks() {
    let e = json!({ "dir_key": "dk1", "file_name": "目录", "file_id": "fid" });
    assert_eq!(coalesce_jstr(e.get("dir_key"), e.get("file_id")), "dk1");
    assert_eq!(coalesce_jstr(e.get("file_name"), e.get("dir_name")), "目录");
    let e2 = json!({ "file_id": "fid2", "dir_name": "fallback" });
    assert_eq!(coalesce_jstr(e2.get("dir_key"), e2.get("file_id")), "fid2");
    assert_eq!(
        coalesce_jstr(e2.get("file_name"), e2.get("dir_name")),
        "fallback"
    );
}

#[test]
fn is_dir_strict_bool() {
    // Dart `e['is_dir'] == true`：数字 1 不算。
    assert_eq!(
        json!({ "is_dir": true }).get("is_dir"),
        Some(&Value::Bool(true))
    );
    assert_ne!(
        json!({ "is_dir": 1 }).get("is_dir"),
        Some(&Value::Bool(true))
    );
    assert_ne!(json!({}).get("is_dir"), Some(&Value::Bool(true)));
}

#[test]
fn file_size_parsing() {
    assert_eq!(
        num_i64(json!({ "file_size": 1024 }).get("file_size")),
        Some(1024)
    );
    assert_eq!(num_i64(json!({}).get("file_size")), None);
}

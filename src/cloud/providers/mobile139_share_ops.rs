use super::*;

/// best-effort 转存（139 分享本可直链，转存作为留档兜底）：失败静默忽略。
pub(super) async fn transfer_share(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    require_cred(req)?;
    let share = req.param_obj("share");
    let ids: Vec<Value> = share
        .get("files")
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .map(|f| f.get("id").cloned().unwrap_or(json!("")))
                .collect()
        })
        .unwrap_or_default();
    let _ = post_json_follow(
        "https://share-kd-njs.yun.139.com/yun-share/richlifeApp/devapp/IBatchOprTask/createOuterLinkBatchOprTask",
        &h_headers(&req.cred_str("cookie")),
        &json!({
            "outLinkGUID": jstr(share.get("shareId")),
            "passcode": jstr(share.get("passcode")),
            "taskType": 2,
            "fileIds": ids,
        }),
    )
    .await;
    Ok(CloudOut::plain(json!(
        { "files": share.get("files").cloned().unwrap_or_else(|| json!([])) }
    )))
}

/// 直链（hcy/file/getDownloadUrl，{fileId} 报文）：优先 cdnUrl（cdnSwitch），
/// 回落 url。
pub(super) async fn direct_link(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    require_cred(req)?;
    let file = req.param_obj("file");
    let (basic, rotated) = prepare_auth(req).await?;
    let j = hcy_post(
        &basic,
        &format!("{HCYSVC}/file/getDownloadUrl"),
        &json!({ "fileId": jstr(file.get("id")) }),
    )
    .await?;
    let data = j
        .get("data")
        .filter(|d| d.is_object())
        .cloned()
        .unwrap_or(json!({}));
    let cdn_switch = data.get("cdnSwitch").and_then(Value::as_i64) == Some(1);
    let url = if cdn_switch {
        jstr(data.get("cdnUrl"))
    } else {
        jstr(data.get("url"))
    };
    if url.is_empty() {
        return Err(biz_err("直链获取失败"));
    }
    let name = jstr(file.get("name"));
    let size = file.get("size").and_then(Value::as_i64).unwrap_or(0);
    let out = direct_link_json(
        &url,
        json!({ "User-Agent": STREAM_UA }),
        Some(&name),
        Some(size),
        Some(now_ms() + DIRECT_TTL_MS),
    );
    Ok(match rotated {
        Some(new_auth) => CloudOut::rotated(out, json!({ "authorization": new_auth })),
        None => CloudOut::plain(out),
    })
}

pub async fn dispatch(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    match req.op.as_str() {
        "validate" => validate(req).await,
        "list_dir" => list_dir(req).await,
        "search_files" => search_files(req).await,
        "parse_share" => parse_share(req).await,
        "transfer_share" => transfer_share(req).await,
        "direct_link" => direct_link(req).await,
        "share_direct_link" => share_direct_link(req).await,
        _ => Err((400, "未知操作".to_string())),
    }
}

#[cfg(test)]
#[path = "mobile139_tests.rs"]
pub(super) mod tests;

use super::*;

/// "28.4 M" → 字节数（蓝奏列表 JSON 的 size 为格式化文本）。
/// Server 端对应物见下方 `parse_meta_page_size` 注释对照表。
pub fn parse_lanzou_size(s: &str) -> i64 {
    let t = s.trim();
    let num_end = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    let num: f64 = t[..num_end].trim().parse().unwrap_or(0.0);
    let mul: f64 = match t[num_end..].trim().to_uppercase().as_str() {
        "B" => 1.0,
        "K" | "KB" => 1024.0,
        "M" | "MB" => 1024.0 * 1024.0,
        "G" | "GB" => 1024.0 * 1024.0 * 1024.0,
        "T" | "TB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => 1.0,
    };
    (num * mul) as i64
}

/// 分享页 meta「文件大小：18.3 M」→ 字节数（Server `netdisk.rs`
/// `lanzou_page_size` 的 Core 对应物，语义逐行对齐：g 开头 1024^3、
/// k 开头 1024、其余一律 1024^2；结果 0 视为 None）。旧版分享页
/// （分支 B 无密码页）不带 size 字段，靠该函数从 HTML 补齐。
pub fn parse_meta_page_size(html: &str) -> Option<i64> {
    const KEY: &str = "文件大小";
    let idx = html.find(KEY)?;
    let rest = &html[idx + KEY.len()..];
    let rest = rest.trim_start_matches(|c: char| c == '：' || c == ':' || c.is_whitespace());
    let num_end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(rest.len());
    let num: f64 = rest[..num_end].parse().ok()?;
    let unit = rest[num_end..].trim_start().to_lowercase();
    let mult: f64 = if unit.starts_with('g') {
        1024.0 * 1024.0 * 1024.0
    } else if unit.starts_with('k') {
        1024.0
    } else {
        1024.0 * 1024.0
    };
    let bytes = (num * mult) as i64;
    (bytes > 0).then_some(bytes)
}

/// POST doupload.php（task 语义见 comm.js：47 目录树 / 5 文件列表 /
/// 22 文件分享链接）。uid 为空时 URL 不带 ?uid=（对齐 comm.js 各处）。
pub(super) async fn doupload(
    cookie: &str,
    uid: &str,
    form: Vec<(&str, String)>,
) -> Result<Value, (i32, String)> {
    let url = if uid.is_empty() {
        "https://pc.woozooo.com/doupload.php".to_string()
    } else {
        format!("https://pc.woozooo.com/doupload.php?uid={uid}")
    };
    let pairs: Vec<(String, String)> = form.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    let resp = post_form_follow(&url, &h_headers(cookie), pairs)
        .await
        .map_err(biz_err)?;
    if !resp.is_ok() {
        return Err(biz_err("目录列表请求失败"));
    }
    resp.json().map_err(biz_err)
}

pub(super) async fn list_dir(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    require_cred(req)?;
    let path = req.param_str("path");
    let page: i64 = req.param_str("cursor").parse().unwrap_or(1);
    let cookie = req.cred_str("cookie");
    // 框架页抽 uid + vei（改版后文件列表全走 AJAX，HTML 不再有文件行）。
    let frame = get_follow(
        "https://pc.woozooo.com/mydisk.php?item=files&action=index",
        &h_headers(&cookie),
    )
    .await
    .map_err(biz_err)?;
    if !frame.is_ok() {
        return Err(biz_err("目录列表请求失败"));
    }
    let Some((uid, vei)) = extract_uid_vei(&frame.body) else {
        return Err(biz_err("目录列表请求失败"));
    };
    let folder_id = if path.is_empty() { "-1" } else { path.as_str() };
    let mut files = Vec::new();
    // 文件夹（task=47，不分页）；翻页时跳过避免跨页重复。
    if page == 1 {
        let folders = doupload(
            &cookie,
            &uid,
            vec![
                ("task", "47".to_string()),
                ("folder_id", folder_id.to_string()),
                ("vei", vei.clone()),
            ],
        )
        .await?;
        if let Some(arr) = folders.get("text").and_then(Value::as_array) {
            for f in arr {
                let id = jstr(f.get("fol_id"));
                let name = html_unescape(&jstr(f.get("name"))).trim().to_string();
                if id.is_empty() || name.is_empty() {
                    continue;
                }
                files.push(file_json(&id, &name, true, 0, Some(&path), None, None));
            }
        }
    }
    // 文件（task=5，pg 翻页；info==0 表示还有下一页）。
    let list = doupload(
        &cookie,
        &uid,
        vec![
            ("task", "5".to_string()),
            ("folder_id", folder_id.to_string()),
            ("pg", page.to_string()),
            ("vei", vei),
        ],
    )
    .await?;
    if let Some(arr) = list.get("text").and_then(Value::as_array) {
        for f in arr {
            let id = jstr(f.get("id"));
            let name = html_unescape(&jstr(f.get("name_all"))).trim().to_string();
            if id.is_empty() {
                continue;
            }
            // 只收音频扩展名；名称判后缀。
            if !audio_ext_ok(&name) {
                continue;
            }
            let size = parse_lanzou_size(&jstr(f.get("size")));
            // token 存 'f:<id>'，直链时 task=22 换分享页链接（对齐
            // direct_link 的 token 语义）。
            let token = format!("f:{id}");
            files.push(file_json(
                &token,
                &name,
                false,
                size,
                Some(&path),
                None,
                Some(&token),
            ));
        }
    }
    // 蓝奏云 task=5 语义（对齐 comm.js）：info==0 还有下一页，info==1
    // 已到最后一页——与直觉相反，判断不能写 != 0。
    // 实测（2026-10-18）：请求页码超出范围时蓝奏云仍返回 info==0 且
    // text 为空——此时必须停止，否则全盘遍历会无限翻页。空页判定用
    // 原始 text 条数（files 已按音频扩展名过滤，不能反映真实空页）。
    let raw_page_count = list
        .get("text")
        .and_then(Value::as_array)
        .map_or(0, |a| a.len());
    let has_next = list.get("info").and_then(Value::as_i64).unwrap_or(1) == 0 && raw_page_count > 0;
    let next_cursor = if has_next {
        Some((page + 1).to_string())
    } else {
        None
    };
    Ok(CloudOut::plain(list_result_json(files, next_cursor)))
}

/// 免登录免转存：每个文件解析出直链塞 token。
pub(super) async fn parse_share(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    let info = pre_parse_share(req, "lanzou")?;
    let share_url = if info.url.is_empty() {
        req.param_str("url")
    } else {
        info.url.clone()
    };
    let pwd = req.param_str("pwd");
    let files = resolve_share_page_files(&share_url, &pwd).await?;
    if files.is_empty() {
        return Err(biz_err("分享已失效"));
    }
    let share_id = if info.share_id.is_empty() {
        share_url.clone()
    } else {
        info.share_id.clone()
    };
    let passcode = if pwd.is_empty() {
        None
    } else {
        Some(pwd.as_str())
    };
    Ok(CloudOut::plain(share_parse_json(
        "lanzou",
        files,
        Some(&share_id),
        None,
        passcode,
        true,
    )))
}

/// directPlayable=true，不支持转存（Dart 抛 UnsupportedError）。
pub(super) fn transfer_share() -> (i32, String) {
    biz_err("该盘分享不支持转存")
}

/// 我的网盘文件：file.token 为 'f:<id>'（列表时写入，2026-10 改版 AJAX
/// 列表不含分享链接）或旧数据的分享页地址。'f:' 前缀走 task=22 换分享
/// 链接（需登录 cred）再解析直链；http 直通免登录。
pub(super) async fn direct_link(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    let file = req.param_obj("file");
    let name = jstr(file.get("name"));
    let size = file.get("size").and_then(Value::as_i64).unwrap_or(0);
    let token = jstr(file.get("token"));
    if token.starts_with("http") {
        return Ok(CloudOut::plain(
            direct_from_share_page(&token, &name, size, "").await?,
        ));
    }
    let file_id = token.strip_prefix("f:").unwrap_or(&token);
    if file_id.is_empty() {
        return Err(biz_err("直链获取失败"));
    }
    require_cred(req)?;
    let j = doupload(
        &req.cred_str("cookie"),
        "",
        vec![("task", "22".to_string()), ("file_id", file_id.to_string())],
    )
    .await?;
    if j.get("zt").and_then(Value::as_i64) != Some(1) {
        return Err(biz_err("直链获取失败"));
    }
    let info = j.get("info").cloned().unwrap_or(Value::Null);
    let base = jstr(info.get("is_newd"));
    let fid = jstr(info.get("f_id"));
    if !base.starts_with("http") || fid.is_empty() {
        return Err(biz_err("直链获取失败"));
    }
    let share_url = format!("{}/{}", base.trim_end_matches('/'), fid);
    Ok(CloudOut::plain(
        direct_from_share_page(&share_url, &name, size, &jstr(info.get("pwd"))).await?,
    ))
}

/// 分享免转存直链：parseShareLink 时直链已塞 file.token；否则按分享页重解析。
/// Dart getShareDirectLink 不使用凭据（免登录直链），空 cred 可解析。
pub(super) async fn share_direct_link(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    let file = req.param_obj("file");
    let share = req.param_obj("share");
    let name = jstr(file.get("name"));
    let size = file.get("size").and_then(Value::as_i64).unwrap_or(0);
    let expire = now_ms() + 20 * 60 * 1000;
    let token = jstr(file.get("token"));
    if token.starts_with("http") {
        return Ok(CloudOut::plain(
            direct_link_json_with_waf(&token, &name, size, expire).await?,
        ));
    }
    // token 是分享页地址 → 重新解析（分享密码回填）。
    let pwd = jstr(share.get("passcode"));
    let url = if !token.is_empty() {
        token
    } else {
        jstr(share.get("shareId"))
    };
    let files = resolve_share_page_files(&url, &pwd).await?;
    for f in &files {
        let f_token = jstr(f.get("token"));
        if f.get("name").and_then(Value::as_str) == Some(name.as_str())
            && f_token.starts_with("http")
        {
            return Ok(CloudOut::plain(
                direct_link_json_with_waf(&f_token, &name, size, expire).await?,
            ));
        }
    }
    Err(biz_err("分享已失效"))
}

pub async fn dispatch(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    match req.op.as_str() {
        "validate" => validate(req).await,
        "list_dir" => list_dir(req).await,
        // HTML 页面形态无检索接口。
        "search_files" => Err(biz_err("该盘不支持文件搜索")),
        "parse_share" => parse_share(req).await,
        "transfer_share" => Err(transfer_share()),
        "direct_link" => direct_link(req).await,
        "share_direct_link" => share_direct_link(req).await,
        _ => Err((400, "未知操作".to_string())),
    }
}

#[cfg(test)]
#[path = "lanzou_tests.rs"]
pub(super) mod tests;

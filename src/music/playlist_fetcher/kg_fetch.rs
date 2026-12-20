use super::*;

/// 酷狗歌单 ID 提取：.html 链接 / special 路径 / id_ 前缀 / 纯数字
pub(super) fn get_kg_list_id(raw_id: &str) -> Option<String> {
    let id = raw_id;
    if id.contains(".html") {
        if let Some(caps) = kg_regex1_re().captures(id) {
            if let Some(m) = caps.get(1) {
                return Some(m.as_str().to_string());
            }
        }
    }
    if id.contains("special/") {
        if let Some(caps) = kg_regex2_re().captures(id) {
            if let Some(m) = caps.get(1) {
                return Some(m.as_str().to_string());
            }
        }
    }
    if kg_query_chars_re().is_match(id) {
        if let Some(caps) = kg_regex2_re().captures(id) {
            if let Some(m) = caps.get(1) {
                return Some(m.as_str().to_string());
            }
        }
        return None;
    }
    if id.starts_with("id_") {
        return Some(id[3..].to_string());
    }
    if kg_pure_numeric_re().is_match(id) {
        return Some(id.to_string());
    }
    None
}

/// v9/分页条目 → PlaylistSong（对齐 parseKgSong）
pub(super) fn parse_kg_song(item: &Value) -> Option<PlaylistSong> {
    let hash = truthy_str(item.get("hash"));
    let audio_id = ts_string(item.get("audio_id").filter(|v| !v.is_null()));
    if hash.is_empty() && audio_id.is_empty() {
        return None;
    }

    let singer_name = decode_name(&truthy_str(item.get("singername")));
    let songname = decode_name(&truthy_str(item.get("songname")));
    let album_name = decode_name(&truthy_str(item.get("album_name")));
    let duration_f = match item.get("duration") {
        Some(v) if js_truthy(v) => ts_number(v),
        _ => 0.0,
    };
    let duration_ms = duration_f as i64;

    let song_id_str = if !audio_id.is_empty() {
        audio_id.clone()
    } else {
        hash.clone()
    };
    let mut raw = json!({
        "songmid": song_id_str,
        "name": songname,
        "singer": singer_name,
        "source": "kg",
        "interval": format_play_time((duration_f / 1000.0).floor()),
    });
    if !hash.is_empty() {
        raw["hash"] = json!(hash);
    }

    Some(PlaylistSong::new(
        &song_id_str,
        &songname,
        &singer_name,
        &album_name,
        "",
        duration_ms,
        "酷狗",
        "kg",
        raw,
    ))
}

// ==================== gcid 链路 ====================

/// 对齐 getKgListDetailByGcid
pub(super) async fn get_kg_list_detail_by_gcid(
    raw_id: &str,
) -> Result<PlaylistImportResult, CoreError> {
    let mut global_collection_id: Option<String> = None;

    if let Some(caps) = kg_gcid_re().captures(raw_id) {
        if let Some(m) = caps.get(1) {
            let gcid = format!("gcid_{}", m.as_str());
            match decode_gcid(&gcid).await {
                Ok(g) => global_collection_id = Some(g),
                Err(e) => log::warn!(
                    "[playlist_fetcher] getKgListDetailByGcid: decodeGcid failed: {}",
                    e
                ),
            }
        }
    }

    if global_collection_id.is_none()
        && (raw_id.starts_with("http://") || raw_id.starts_with("https://"))
    {
        global_collection_id = resolve_kg_share_url(raw_id).await;
    }

    match global_collection_id {
        Some(g) => get_kg_gcid_detail(&g).await,
        None => Ok(PlaylistImportResult::empty("kg")),
    }
}

/// 对齐 resolveKgShareUrl：分享链接 → global_collection_id
pub(super) async fn resolve_kg_share_url(url: &str) -> Option<String> {
    let resp = match http_fetch_json(
        url,
        "GET",
        &[
            (
                "User-Agent",
                "Mozilla/5.0 (iPhone; CPU iPhone OS 9_1 like Mac OS X) AppleWebKit/601.1.46 (KHTML, like Gecko) Version/9.0 Mobile/13B143 Safari/601.1",
            ),
            ("Referer", url),
        ],
        None,
        None,
    )
    .await
    {
        Ok(r) => r,
        Err(e) => {
            log::warn!("[playlist_fetcher] resolveKgShareUrl failed: {}", e);
            return None;
        }
    };
    // TS：typeof resp.body === 'string' ? resp.body : JSON.stringify(resp.body)
    let body = match &resp.body {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if body.is_empty() {
        return None;
    }

    if let Some(caps) = kg_share_gcol_re().captures(&body) {
        if let Some(m) = caps.get(1) {
            if !m.as_str().is_empty() {
                return Some(m.as_str().to_string());
            }
        }
    }

    let gcid = kg_encode_gic_quoted_re()
        .captures(&body)
        .or_else(|| kg_encode_src_gid_quoted_re().captures(&body))
        .or_else(|| kg_encode_gic_re().captures(&body))
        .or_else(|| kg_encode_src_gid_re().captures(&body))
        .and_then(|c| c.get(1).map(|m| m.as_str().to_string()));

    if let Some(g) = gcid {
        match decode_gcid(&format!("gcid_{g}")).await {
            Ok(v) => return Some(v),
            Err(e) => log::warn!(
                "[playlist_fetcher] resolveKgShareUrl: decodeGcid({}) failed: {}",
                g,
                e
            ),
        }
    }

    None
}

/// 对齐 decodeGcid：gcid 短码 → global_collection_id
pub(super) async fn decode_gcid(gcid: &str) -> Result<String, CoreError> {
    let params = "dfid=-&appid=1005&mid=0&clientver=20109&clienttime=640612895&uuid=-";
    let body_str = format!(r#"{{"ret_info":1,"data":[{{"id":"{gcid}","id_type":2}}]}}"#);
    let signature = crate::host_crypto::kugou_sign(params, "android", &body_str);
    let url =
        format!("https://t.kugou.com/v1/songlist/batch_decode?{params}&signature={signature}");

    let resp = http_fetch_json(
        &url,
        "POST",
        &[
            (
                "User-Agent",
                "Mozilla/5.0 (Linux; Android 10; HUAWEI HMA-AL00) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/83.0.4103.106 Mobile Safari/537.36",
            ),
            ("Referer", "https://m.kugou.com/"),
            ("Content-Type", "application/json"),
        ],
        Some(&body_str),
        None,
    )
    .await?;

    let body = resp.body;
    if !body.is_object() {
        return Err(CoreError::from("decodeGcid: response not JSON".to_string()));
    }

    let err_code = nullish_chain_value(&body, &["error_code", "errcode", "err_code"]);
    if !is_strict_zero(&err_code) {
        return Err(CoreError::from(format!(
            "decodeGcid failed: errcode={}",
            js_display(&err_code)
        )));
    }

    // body.data?.list || body.list || body.info?.list || body.data?.info
    let list_v = body
        .pointer("/data/list")
        .filter(|v| js_truthy(v))
        .or_else(|| body.get("list").filter(|v| js_truthy(v)))
        .or_else(|| body.pointer("/info/list").filter(|v| js_truthy(v)))
        .or_else(|| body.pointer("/data/info").filter(|v| js_truthy(v)))
        .cloned()
        .unwrap_or(Value::Null);
    let Some(list) = list_v.as_array().filter(|a| !a.is_empty()) else {
        return Err(CoreError::from(
            "decodeGcid: missing or empty list".to_string(),
        ));
    };

    let first = &list[0];
    let gcol = match first_truthy(&[first.get("global_collection_id")]) {
        Some(v) => ts_string(Some(v)),
        None => ts_string(first.get("global_specialid").filter(|v| js_truthy(v))),
    };
    if gcol.is_empty() {
        return Err(CoreError::from(
            "decodeGcid: missing global_collection_id".to_string(),
        ));
    }

    Ok(gcol)
}

// ==================== song_v2 全量（对齐 getKgUserListDetail2） ====================

/// 对齐 getKgUserListDetail2：global_collection_id → info_v2 + song_v2 分页
pub(super) async fn get_kg_user_list_detail2(
    global_collection_id: &str,
) -> Result<PlaylistImportResult, CoreError> {
    if global_collection_id.len() > 1000 {
        return Ok(PlaylistImportResult::empty("kg"));
    }

    let id = global_collection_id;
    let common_headers: [(&str, &str); 5] = [
        ("mid", "1586163242519"),
        ("Referer", "https://m3ws.kugou.com/share/index.php"),
        (
            "User-Agent",
            "Mozilla/5.0 (iPhone; CPU iPhone OS 11_0 like Mac OS X) AppleWebKit/604.1.38 (KHTML, like Gecko) Version/11.0 Mobile/15A372 Safari/604.1",
        ),
        ("dfid", "-"),
        ("clienttime", "1586163242519"),
    ];

    let info_params = format!(
        "appid=1058&specialid=0&global_specialid={id}&format=jsonp&srcappid=2919&clientver=20000&clienttime=1586163242519&mid=1586163242519&uuid=1586163242519&dfid=-"
    );
    let info_sig = crate::host_crypto::kugou_sign(&info_params, "web", "");
    let info_url = format!(
        "https://mobiles.kugou.com/api/v5/special/info_v2?{info_params}&signature={info_sig}"
    );
    let info_resp = http_fetch_json(&info_url, "GET", &common_headers, None, None).await?;
    let info_body = info_resp.body;
    if !info_body.is_object() {
        return Err(CoreError::from("kg info_v2: response not JSON".to_string()));
    }

    let err_code = nullish_chain_value(&info_body, &["error_code", "errcode", "err_code"]);
    if !is_strict_zero(&err_code) {
        return Err(CoreError::from(format!(
            "kg info_v2 failed: errcode={}",
            js_display(&err_code)
        )));
    }

    // infoBody.data || infoBody
    let info = match info_body.get("data") {
        Some(d) if js_truthy(d) => d,
        _ => &info_body,
    };
    let song_count = match info.get("songcount") {
        Some(v) if js_truthy(v) => ts_number(v) as i64,
        _ => 0,
    };
    let playlist_name = decode_name(&truthy_str(info.get("specialname")));
    let playlist_img = truthy_str(info.get("imgurl")).replacen("{size}", "240", 1);
    let playlist_desc = decode_name(&truthy_str(info.get("intro")));
    let playlist_author = decode_name(&truthy_str(info.get("nickname")));

    let mut hash_list: Vec<Value> = Vec::new();
    let mut total = song_count;
    let mut p = 0;
    while total > 0 {
        let limit = total.min(300);
        total -= limit;
        p += 1;
        let song_params = format!(
            "appid=1058&global_specialid={id}&specialid=0&plat=0&version=8000&page={p}&pagesize={limit}&srcappid=2919&clientver=20000&clienttime=1586163263991&mid=1586163263991&uuid=1586163263991&dfid=-"
        );
        let song_sig = crate::host_crypto::kugou_sign(&song_params, "web", "");
        let song_url = format!(
            "https://mobiles.kugou.com/api/v5/special/song_v2?{song_params}&signature={song_sig}"
        );
        let song_resp = http_fetch_json(&song_url, "GET", &common_headers, None, None).await?;
        let song_body = song_resp.body;
        if !song_body.is_object() {
            break;
        }

        let s_err = nullish_chain_value(&song_body, &["error_code", "errcode", "err_code"]);
        if !is_strict_zero(&s_err) {
            break;
        }

        // songBody.data?.info || songBody.info || []
        let info_arr = song_body
            .pointer("/data/info")
            .filter(|v| js_truthy(v))
            .or_else(|| song_body.get("info").filter(|v| js_truthy(v)))
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        if let Some(items) = info_arr.as_array() {
            for item in items {
                hash_list.push(item.clone());
            }
        }
    }

    let songs = get_kg_music_infos(hash_list).await;

    let info_obj = PlaylistInfo {
        name: playlist_name,
        img: playlist_img,
        desc: playlist_desc,
        author: playlist_author,
        play_count: String::new(),
    };
    let total = songs.len() as i64;
    Ok(PlaylistImportResult {
        source: "kg".to_string(),
        songs,
        total,
        info: info_obj,
    })
}

// ==================== gcid 歌单 gateway 分页（对齐移动端 kg_sheet_import） ====================

/// gcid 歌单优先走 gateway get_other_list_file_nofilt 分页全量
/// （gcid 类型歌单用 song_v2 分页会报「歌单分页数据异常」），
/// 失败回落 get_kg_user_list_detail2（老歌单仍可用）。
pub(super) async fn get_kg_gcid_detail(gcol: &str) -> Result<PlaylistImportResult, CoreError> {
    match get_kg_gcid_detail_by_gateway(gcol).await {
        Ok(gw) if !gw.songs.is_empty() => return Ok(gw),
        Ok(_) => {}
        Err(e) => log::warn!(
            "[playlist_fetcher] getKgGcidDetail: gateway 分页失败: {}",
            e
        ),
    }
    get_kg_user_list_detail2(gcol).await
}

/// gateway get_other_list_file_nofilt 条目去重键：hash|audio_id(或 album_audio_id，缺省 0)|name
pub(super) fn gateway_dedup_key(item: &Value) -> String {
    let hash = ts_string(item.get("hash"));
    let num_part = match item.get("audio_id") {
        Some(v) if !v.is_null() => ts_string(Some(v)),
        _ => match item.get("album_audio_id") {
            Some(v) if !v.is_null() => ts_string(Some(v)),
            _ => "0".to_string(),
        },
    };
    format!("{hash}|{num_part}|{}", ts_string(item.get("name")))
}

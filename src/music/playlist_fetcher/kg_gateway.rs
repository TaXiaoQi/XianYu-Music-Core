use super::*;

/// 对齐 getKgGcidDetailByGateway（TS 返回 null 的场景以 Err 表达，由调用方记日志回落）
pub(super) async fn get_kg_gcid_detail_by_gateway(
    gcol: &str,
) -> Result<PlaylistImportResult, CoreError> {
    if gcol.len() > 1000 {
        return Err(CoreError::from(
            "kg gateway: global_collection_id too long".to_string(),
        ));
    }

    let headers: [(&str, &str); 5] = [
        (
            "User-Agent",
            "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi",
        ),
        ("kg-rc", "1"),
        ("kg-thash", "5d816a0"),
        ("kg-rec", "1"),
        ("kg-rf", "B9EDA08A64250DEFFBCADDEE00F8F25F"),
    ];

    let mut songs: Vec<PlaylistSong> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut begin_idx: i64 = 0;
    let mut total_count: i64 = -1;
    let mut page = 0;
    let mut name = String::new();
    let mut img = String::new();
    let mut author = String::new();

    while total_count < 0 || begin_idx < total_count {
        page += 1;
        if page > 10000 {
            return Err(CoreError::from(
                "kg gateway: 歌单分页超出合理范围".to_string(),
            ));
        }
        let clienttime_sec = (now_millis() / 1000).to_string();
        let params = format!(
            "area_code=1&appid=1005&begin_idx={begin_idx}&clienttime={clienttime_sec}&clientver=20489&extend_fields=abtags,hot_cmt,popularization&global_collection_id={}&mode=1&pagesize=300&personal_switch=1&plat=1&type=1&uuid=-",
            percent_encode_component(gcol)
        );
        let signature = crate::host_crypto::kugou_sign(&params, "android", "");
        let url = format!(
            "https://gateway.kugou.com/pubsongs/v2/get_other_list_file_nofilt?{params}&signature={signature}"
        );
        let resp = http_fetch_json(&url, "GET", &headers, None, None).await?;
        let body = resp.body;
        if !body.is_object() {
            return Err(CoreError::from("kg gateway: response not JSON".to_string()));
        }
        let status_v = nullish_chain_value(&body, &["status", "err_code", "error_code"]);
        let status = ts_number(&status_v);
        if status != 1.0 {
            return Err(CoreError::from(format!(
                "kg gateway: status={}",
                js_display(&status_v)
            )));
        }
        let data = match body.get("data") {
            Some(d) if d.is_object() || d.is_array() => d,
            _ => return Err(CoreError::from("kg gateway: missing data".to_string())),
        };

        if let Some(li) = data.get("list_info").filter(|v| v.is_object()) {
            if name.is_empty() {
                name = decode_name(&ts_string(li.get("name")));
            }
            if img.is_empty() {
                img = ts_string(li.get("pic")).replacen("{size}", "400", 1);
            }
            if author.is_empty() {
                author = decode_name(&ts_string(li.get("list_create_username")));
            }
        }

        let page_songs: Vec<Value> = data
            .get("songs")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if page_songs.is_empty() {
            if total_count > 0 && begin_idx < total_count {
                return Err(CoreError::from("kg gateway: 分页提前结束".to_string()));
            }
            break;
        }
        // Number(data.count ?? 0) || 0
        let reported = {
            let v = data
                .get("count")
                .filter(|x| !x.is_null())
                .cloned()
                .unwrap_or_else(|| json!(0));
            let n = ts_number(&v);
            if n.is_nan() {
                0.0
            } else {
                n
            }
        };
        if reported as i64 > total_count {
            total_count = reported as i64;
        }
        let mut added = 0;
        for item in &page_songs {
            if !item.is_object() {
                continue;
            }
            if ts_string(item.get("hash")).is_empty() {
                continue;
            }
            let key = gateway_dedup_key(item);
            if !seen.insert(key) {
                continue;
            }
            if let Some(parsed) = parse_gateway_song(item) {
                songs.push(parsed);
                added += 1;
            }
        }
        if added <= 0 {
            return Err(CoreError::from("kg gateway: 分页重复".to_string()));
        }
        begin_idx += page_songs.len() as i64;
        if total_count < 0 && (page_songs.len() as i64) < 300 {
            break;
        }
    }

    if songs.is_empty() {
        return Err(CoreError::from("kg gateway: no songs".to_string()));
    }
    enrich_kg_gateway_covers(&mut songs).await;
    let total = songs.len() as i64;
    Ok(PlaylistImportResult {
        source: "kg".to_string(),
        songs,
        total,
        info: PlaylistInfo {
            name,
            img,
            desc: String::new(),
            author,
            play_count: String::new(),
        },
    })
}

/// gateway get_other_list_file_nofilt 条目 → PlaylistSong。
/// 对齐移动端 _formatGatewayItem：name 为「歌手 - 歌名」合并格式需拆分。
pub(super) fn parse_gateway_song(item: &Value) -> Option<PlaylistSong> {
    let hash = ts_string(item.get("hash"));
    if hash.is_empty() {
        return None;
    }

    let raw_name = ts_string(item.get("name"));
    let mut artist = ts_string(item.get("singername"));
    let mut title = raw_name.clone();
    if raw_name.contains(" - ") {
        let parts: Vec<&str> = raw_name.split(" - ").collect();
        if artist.is_empty() {
            artist = parts[0].trim().to_string();
        }
        title = parts[1..].join(" - ").trim().to_string();
    }
    if title.is_empty() {
        let songname = truthy_str(item.get("songname"));
        title = if songname.is_empty() {
            raw_name.clone()
        } else {
            songname
        };
    }

    // String(item.audio_id ?? item.album_audio_id ?? '')
    let audio_id = match item.get("audio_id") {
        Some(v) if !v.is_null() => ts_string(Some(v)),
        _ => match item.get("album_audio_id") {
            Some(v) if !v.is_null() => ts_string(Some(v)),
            _ => String::new(),
        },
    };
    // Number(item.timelen ?? 0) || 0
    let timelen_f = match item.get("timelen") {
        Some(v) if !v.is_null() => ts_number(v),
        _ => 0.0,
    };
    let timelen_f = if timelen_f.is_nan() { 0.0 } else { timelen_f };
    let timelen = timelen_f as i64;
    // String(trans.union_cover ?? item.cover ?? '')（?? 仅跳过 nullish，空串不回落）
    let cover_url = {
        let union = item
            .get("trans_param")
            .and_then(|t| t.get("union_cover"))
            .filter(|v| !v.is_null());
        let cover_val = match union {
            Some(u) => Some(u.clone()),
            None => item.get("cover").filter(|v| !v.is_null()).cloned(),
        };
        ts_string(cover_val.as_ref()).replacen("{size}", "400", 1)
    };
    // String(item.albuminfo?.name ?? item.remark ?? '')
    let album_src = item
        .get("albuminfo")
        .and_then(|a| a.get("name"))
        .filter(|v| !v.is_null())
        .or_else(|| item.get("remark").filter(|v| !v.is_null()));
    let album_name = decode_name(&ts_string(album_src));

    let song_id_str = if !audio_id.is_empty() {
        audio_id.clone()
    } else {
        hash.clone()
    };
    let singer_display = if artist.is_empty() {
        "未知歌手".to_string()
    } else {
        artist.clone()
    };
    let mut raw = json!({
        "songmid": song_id_str,
        "name": title,
        "singer": singer_display,
        "source": "kg",
        "interval": format_play_time((timelen_f / 1000.0).floor()),
    });
    if !hash.is_empty() {
        raw["hash"] = json!(hash);
    }
    if !audio_id.is_empty() {
        raw["audioId"] = json!(audio_id);
    }

    Some(PlaylistSong::new(
        &song_id_str,
        &title,
        &singer_display,
        &album_name,
        &cover_url,
        timelen,
        "酷狗",
        "kg",
        raw,
    ))
}

/// gateway get_other_list_file_nofilt 条目只带 albuminfo（专辑名），不带封面
/// （union_cover/cover 常为空）。移动端展示态按 hash 懒解析所以看起来正常，
/// 桌面端必须在导入期落库：按 hash 批量走 v2/album_audio/audio 取
/// album_info.sizable_cover（100 首/批，签名链路与 get_kg_music_infos 一致）。
pub(super) async fn enrich_kg_gateway_covers(songs: &mut [PlaylistSong]) {
    // 缺封面且带 hash 的条目索引（先收集，避免与并行任务借用冲突）
    let missing: Vec<(usize, String, String)> = songs
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.cover_url.is_empty() && s.raw_data.get("hash").map(js_truthy).unwrap_or(false)
        })
        .map(|(i, s)| (i, ts_string(s.raw_data.get("hash")), s.title.clone()))
        .collect();
    if missing.is_empty() {
        return;
    }

    let mut handles = Vec::new();
    for batch in missing.chunks(100) {
        let batch = batch.to_vec();
        handles.push(tokio::spawn(async move {
            match fetch_kg_cover_batch(batch).await {
                Ok(v) => v,
                Err(e) => {
                    log::warn!(
                        "[playlist_fetcher] enrichKgGatewayCovers batch failed: {}",
                        e
                    );
                    Vec::new()
                }
            }
        }));
    }
    let mut updates: Vec<(usize, String)> = Vec::new();
    for handle in handles {
        match handle.await {
            Ok(v) => updates.extend(v),
            Err(e) => log::warn!(
                "[playlist_fetcher] enrichKgGatewayCovers batch join failed: {}",
                e
            ),
        }
    }
    for (idx, cover) in updates {
        if let Some(song) = songs.get_mut(idx) {
            song.cover_url = cover.clone();
            song.raw_data["union_cover"] = json!(cover);
        }
    }
}

/// 封面补全单批请求：返回 (歌曲索引, 封面 URL) 列表
pub(super) async fn fetch_kg_cover_batch(
    batch: Vec<(usize, String, String)>,
) -> Result<Vec<(usize, String)>, CoreError> {
    let key = crate::host_crypto::host_kugou_request_key();
    let data_items: Vec<Value> = batch
        .iter()
        .map(|(_, hash, title)| {
            json!({
                "hash": hash,
                "name": title,
                "page_id": 0,
                "type": "audio",
                "id": 0,
                "album_audio_id": 0,
                "album_id": "0",
            })
        })
        .collect();
    let data_obj = json!({
        "area_code": "1",
        "show_privilege": 1,
        "show_album_info": 1,
        "is_publish": "",
        "appid": 1005,
        "clientver": 11451,
        "mid": "1",
        "dfid": "-",
        "clienttime": now_millis(),
        "key": key,
        "fields": "album_info,audio_info",
        "data": data_items,
    });

    let resp = http_fetch_json(
        KG_AUDIO_GATEWAY_URL,
        "POST",
        &KG_AUDIO_HEADERS,
        Some(&data_obj.to_string()),
        None,
    )
    .await?;

    let body = resp.body;
    if !body.is_object() {
        return Ok(Vec::new());
    }
    let err_code = nullish_chain_value(&body, &["error_code", "errcode", "err_code"]);
    if !is_strict_zero(&err_code) {
        return Ok(Vec::new());
    }

    let data_v = body
        .get("data")
        .filter(|v| js_truthy(v))
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let Some(data_arr) = data_v.as_array() else {
        return Err(CoreError::from(
            "enrichKgGatewayCovers: response data is not iterable".to_string(),
        ));
    };

    let mut cover_by_hash: HashMap<String, String> = HashMap::new();
    for item in data_arr {
        // 元素可能本身是数组，取 first
        let first = if item.is_array() {
            item.get(0)
        } else {
            Some(item)
        };
        let Some(first) = first.filter(|v| js_truthy(v)) else {
            continue;
        };
        let hash = ts_string(first.pointer("/audio_info/hash")).to_lowercase();
        let album_info = first.get("album_info").filter(|v| js_truthy(v));
        let raw_cover = first_truthy(&[
            album_info.and_then(|a| a.get("sizable_cover")),
            album_info.and_then(|a| a.get("cover")),
            first.get("album_sizable_cover"),
            first.get("union_cover"),
        ]);
        if !hash.is_empty() {
            if let Some(rc) = raw_cover {
                cover_by_hash.insert(hash, ts_string(Some(rc)).replacen("{size}", "400", 1));
            }
        }
    }
    if cover_by_hash.is_empty() {
        return Ok(Vec::new());
    }

    Ok(batch
        .into_iter()
        .filter_map(|(idx, hash, _)| {
            let h = hash.to_lowercase();
            cover_by_hash.get(&h).map(|c| (idx, c.clone()))
        })
        .collect())
}

// ==================== 数字酷狗码 → t.kugou.com/command 反查 ====================

/// 对齐 getKgListDetailByCode（TS 返回 null 表示不可用，此处以 Ok(None) 表达）
pub(super) async fn get_kg_list_detail_by_code(
    code: &str,
) -> Result<Option<PlaylistImportResult>, CoreError> {
    let payload = json!({
        "appid": 1001,
        "clientver": 9020,
        "mid": "21511157a05844bd085308bc76ef3343",
        "clienttime": 640612895,
        "key": "36164c4015e704673c588ee202b9ecb8",
        "data": code,
    });
    let resp = http_fetch_json(
        "http://t.kugou.com/command/",
        "POST",
        &[("Content-Type", "application/json")],
        Some(&payload.to_string()),
        None,
    )
    .await?;
    let body = resp.body;
    if !body.is_object() {
        return Ok(None);
    }
    let status_v = nullish_chain_value(&body, &["status", "err_code", "error_code"]);
    if ts_number(&status_v) != 1.0 {
        return Ok(None);
    }
    let data = match body.get("data") {
        Some(d) if d.is_object() || d.is_array() => d,
        _ => return Ok(None),
    };
    let info = data.get("info").filter(|v| v.is_object());
    let name = decode_name(&truthy_str(info.and_then(|i| i.get("name"))));
    let gcol = ts_string(
        info.and_then(|i| i.get("global_collection_id"))
            .filter(|v| !v.is_null()),
    );
    if !gcol.is_empty() {
        let mut result = get_kg_gcid_detail(&gcol).await?;
        if result.info.name.is_empty() {
            result.info.name = name;
        }
        return Ok(Some(result));
    }
    // 老歌单：command 直出歌曲列表
    let list: Vec<Value> = data
        .get("list")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let songs: Vec<PlaylistSong> = list.iter().filter_map(parse_kg_song).collect();
    if songs.is_empty() {
        return Ok(None);
    }
    let total = songs.len() as i64;
    Ok(Some(PlaylistImportResult {
        source: "kg".to_string(),
        songs,
        total,
        info: PlaylistInfo {
            name,
            img: String::new(),
            desc: String::new(),
            author: String::new(),
            play_count: String::new(),
        },
    }))
}

// ==================== v2/album_audio/audio 批量详情 ====================

/// 对齐 getKgMusicInfos：hash 列表 → 批量详情（100 首/批并行）
pub(super) async fn get_kg_music_infos(list: Vec<Value>) -> Vec<PlaylistSong> {
    if list.is_empty() {
        return Vec::new();
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut deduped: Vec<Value> = Vec::new();
    for item in &list {
        let hash = truthy_str(item.get("hash"));
        if hash.is_empty() || seen.contains(&hash) {
            continue;
        }
        seen.insert(hash);
        deduped.push(item.clone());
    }

    let mut handles = Vec::new();
    for batch in deduped.chunks(100) {
        let batch = batch.to_vec();
        handles.push(tokio::spawn(async move {
            match fetch_kg_music_infos_batch(batch).await {
                Ok(v) => v,
                Err(e) => {
                    log::warn!("[playlist_fetcher] getKgMusicInfos batch failed: {}", e);
                    Vec::new()
                }
            }
        }));
    }

    let mut out: Vec<PlaylistSong> = Vec::new();
    for handle in handles {
        match handle.await {
            Ok(v) => out.extend(v),
            Err(e) => log::warn!(
                "[playlist_fetcher] getKgMusicInfos batch join failed: {}",
                e
            ),
        }
    }
    out
}

/// 批量详情单批请求
pub(super) async fn fetch_kg_music_infos_batch(
    batch: Vec<Value>,
) -> Result<Vec<PlaylistSong>, CoreError> {
    let key = crate::host_crypto::host_kugou_request_key();
    let data_obj = json!({
        "area_code": "1",
        "show_privilege": 1,
        "show_album_info": 1,
        "is_publish": "",
        "appid": 1005,
        "clientver": 11451,
        "mid": "1",
        "dfid": "-",
        "clienttime": now_millis(),
        "key": key,
        "fields": "album_info,author_name,audio_info,ori_audio_name,base,songname",
        "data": batch,
    });

    let resp = http_fetch_json(
        KG_AUDIO_GATEWAY_URL,
        "POST",
        &KG_AUDIO_HEADERS,
        Some(&data_obj.to_string()),
        None,
    )
    .await?;

    let body = resp.body;
    if !body.is_object() {
        return Ok(Vec::new());
    }
    let err_code = nullish_chain_value(&body, &["error_code", "errcode", "err_code"]);
    if !is_strict_zero(&err_code) {
        return Ok(Vec::new());
    }

    let data_v = body
        .get("data")
        .filter(|v| js_truthy(v))
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let Some(data_arr) = data_v.as_array() else {
        return Err(CoreError::from(
            "getKgMusicInfos: response data is not iterable".to_string(),
        ));
    };
    let mut songs: Vec<PlaylistSong> = Vec::new();
    for item in data_arr {
        // 元素可能本身是数组，取 first
        let first = if item.is_array() {
            item.get(0)
        } else {
            Some(item)
        };
        if let Some(f) = first.filter(|v| js_truthy(v)) {
            if let Some(parsed) = parse_kg_song_detail_v2(f) {
                songs.push(parsed);
            }
        }
    }
    Ok(songs)
}

/// 批量详情条目 → PlaylistSong（对齐 parseKgSongDetailV2）
pub(super) fn parse_kg_song_detail_v2(item: &Value) -> Option<PlaylistSong> {
    let audio_info = item
        .get("audio_info")
        .filter(|v| js_truthy(v))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let album_info = item
        .get("album_info")
        .filter(|v| js_truthy(v))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let hash = truthy_str(audio_info.get("hash"));
    let audio_id = ts_string(audio_info.get("audio_id").filter(|v| !v.is_null()));
    if hash.is_empty() && audio_id.is_empty() {
        return None;
    }

    let singer_name = decode_name(&truthy_str(item.get("author_name")));
    let songname = decode_name(&truthy_str(item.get("songname")));
    let album_name = decode_name(&truthy_str(album_info.get("album_name")));
    let album_cover = truthy_chain_str(&[album_info.get("sizable_cover"), album_info.get("cover")])
        .replacen("{size}", "400", 1);
    let duration_f = match audio_info.get("timelength") {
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
        &album_cover,
        duration_ms,
        "酷狗",
        "kg",
        raw,
    ))
}

/// TS `String(a || b || '')`：取第一个 truthy 值转字符串
pub(super) fn truthy_chain_str(vals: &[Option<&Value>]) -> String {
    match first_truthy(vals) {
        Some(v) => ts_string(Some(v)),
        None => String::new(),
    }
}

// ==================== 单测（仅纯函数，网络相关不测） ====================

#[cfg(test)]
#[path = "kg_tests.rs"]
pub(super) mod tests;

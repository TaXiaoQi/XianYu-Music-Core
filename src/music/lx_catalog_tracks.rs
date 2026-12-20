use super::*;

/// LX 歌单曲目拉取（对齐桌面 lxGetPlaylistTracks）。
pub async fn lx_playlist_tracks(
    source: &str,
    playlist_id: &str,
    page: u32,
    limit: u32,
) -> Result<LxPlaylistTracksResult, CoreError> {
    if playlist_id.is_empty() {
        return Ok(LxPlaylistTracksResult {
            list: Vec::new(),
            is_end: true,
        });
    }
    let result = match source {
        "kw" => {
            // 主路径：pl3_getlist 整单分页取全（老接口单次 rn=1000 部分歌单会被
            // 服务端截断）；任一页失败 → 放弃全部新接口结果，整体回退老接口重拉。
            match kw_playlist_tracks_all(playlist_id).await {
                Ok(all) => {
                    if page == 1 {
                        LxPlaylistTracksResult {
                            list: all,
                            is_end: true,
                        }
                    } else {
                        let (list, is_end) = slice_all_pages(all, page, limit);
                        LxPlaylistTracksResult { list, is_end }
                    }
                }
                Err(e) => {
                    log::warn!(
                        "[lx_catalog] KW 歌单 {} pl3_getlist 失败({})，回退老 getlistinfo",
                        playlist_id,
                        e
                    );
                    // www.kuwo.cn/api/www/playlist/playListInfo 已被风控，
                    // 改用 nplserver 无风控接口，一次 rn=1000 拉全部曲目。
                    let url = format!(
                        "http://nplserver.kuwo.cn/pl.svc?op=getlistinfo&pid={}&pn=0&rn=1000&encode=utf8&keyset=pl2012&vipver=MUSIC_9.1.1.2_BCS2&newver=1",
                        urlencode(playlist_id)
                    );
                    let body =
                        match http_get_json(&url, &[("Referer", "https://www.kuwo.cn/")]).await {
                            Ok(b) => b,
                            Err(e) => return Err(e),
                        };
                    if body.get("result").and_then(|v| v.as_str()) != Some("ok") {
                        return Ok(LxPlaylistTracksResult {
                            list: Vec::new(),
                            is_end: true,
                        });
                    }
                    let musiclist = body
                        .get("musiclist")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let list = musiclist.iter().map(|m| kw_music_item(source, m)).collect();
                    // nplserver 一次返回全部，isEnd 始终为 true
                    LxPlaylistTracksResult { list, is_end: true }
                }
            }
        }
        "kg" => {
            // 主路径：v9 歌单页单次全量（v3 接口对无 Referer 请求返回纯文本
            // "Access Deny ! No Actions !"，且其条目为小写字段，旧映射对不上）
            match kg_playlist_tracks_v9(playlist_id).await {
                Ok(all) => {
                    if page == 1 {
                        LxPlaylistTracksResult {
                            list: all,
                            is_end: true,
                        }
                    } else {
                        let (list, is_end) = slice_all_pages(all, page, limit);
                        LxPlaylistTracksResult { list, is_end }
                    }
                }
                Err(e) => {
                    log::warn!(
                        "[lx_catalog] KG 歌单 {} v9 页面全量失败({})，回退 v3 分页",
                        playlist_id,
                        e
                    );
                    let url = format!(
                        "http://mobilecdn.kugou.com/api/v3/song/special/getSongList?specialid={}&page={}&pagesize={}",
                        urlencode(playlist_id),
                        page,
                        limit
                    );
                    let data = http_get_json(&url, KG_V3_HEADERS).await?;
                    let info_list = data
                        .pointer("/data/info")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let list: Vec<LxSearchItem> =
                        info_list.iter().filter_map(kg_filter_data_v3).collect();
                    // 优先按上游 total 判定结尾，避免单页上限小于请求 pagesize 时提前截断
                    let total = data
                        .pointer("/data/total")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let is_end = if total > 0 {
                        (page - 1) as u64 * limit as u64 + list.len() as u64 >= total
                    } else {
                        (list.len() as u32) < limit
                    };
                    LxPlaylistTracksResult { list, is_end }
                }
            }
        }
        "tx" => {
            // 主路径：qzone 接口单次全量返回（QQ 插件导入同款，大歌单可完整加载），
            // 失败回退新签名(Mobile) uniform_get_Dissinfo 分页（其内部再有 Web 兜底）。
            match tx_playlist_tracks_full_fetch(playlist_id).await {
                Ok(all) => {
                    if page == 1 {
                        LxPlaylistTracksResult {
                            list: all,
                            is_end: true,
                        }
                    } else {
                        let (list, is_end) = slice_all_pages(all, page, limit);
                        LxPlaylistTracksResult { list, is_end }
                    }
                }
                Err(e) => {
                    log::warn!(
                        "[lx_catalog] TX 歌单 {} qzone 全量接口异常({})，回退 Mobile 分页",
                        playlist_id,
                        e
                    );
                    // 新签名(Mobile)通道被风控(reqCode 2001)或降级时 songlist 为空，
                    // 回退经典 Web 接口兜底。
                    let request_data = serde_json::json!({
                        "comm": { "ct": "24", "cv": "0" },
                        "req": {
                            "module": "music.srfDissInfo.aiDissInfo",
                            "method": "uniform_get_Dissinfo",
                            "param": {
                                "disstid": playlist_id,
                                "song_num": limit,
                                "song_begin": (page - 1) * limit,
                                "userinfo": 0, "tag": 1, "is_pull_album_info": 1,
                            },
                        },
                    });
                    let request_str =
                        serde_json::to_string(&request_data).map_err(|e| e.to_string())?;
                    let sign = zzc_sign(&request_str);
                    let url = format!("https://u.y.qq.com/cgi-bin/musics.fcg?sign={}", sign);
                    let songlist = match http_post_json(
                        &url,
                        &request_str,
                        &[
                            ("User-Agent", "Mozilla/5.0 (Linux; Android 12; EBG-AN10) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/107.0.5304.141 Mobile Safari/537.36"),
                            ("Content-Type", "application/json"),
                            ("Referer", "https://y.qq.com/"),
                        ],
                    )
                    .await
                    {
                        Ok(resp) => resp
                            .pointer("/req/data/songlist")
                            .and_then(|v| v.as_array())
                            .cloned()
                            .unwrap_or_default(),
                        Err(_) => Vec::new(),
                    };
                    let (list, is_end) = if songlist.is_empty() {
                        let list = tx_sheet_tracks_web_fallback(playlist_id, page, limit).await?;
                        let is_end = (list.len() as u32) < limit;
                        (list, is_end)
                    } else {
                        let list = tx_handle_result(&Value::Array(songlist));
                        let is_end = (list.len() as u32) < limit;
                        (list, is_end)
                    };
                    LxPlaylistTracksResult { list, is_end }
                }
            }
        }
        "wy" => {
            // 主路径：宿主全量（v3 detail 全量 trackIds + weapi 批量详情，复用
            // playlist_fetcher wy.rs；匿名 v6 明细只吐 10 条——「歌单只显示 10 首」
            // 根因），失败/空结果回退 v6 分页（遗留安全路径）
            match crate::music::playlist_fetcher::fetch_playlist_from_source(
                "wy".to_string(),
                playlist_id.to_string(),
            )
            .await
            {
                Ok(result) if !result.songs.is_empty() => {
                    let all: Vec<LxSearchItem> = result
                        .songs
                        .iter()
                        .map(|s| {
                            simple_item(
                                source,
                                s.id.clone(),
                                &s.title,
                                &s.artist,
                                &s.album,
                                Value::String(String::new()),
                                format_play_time(s.duration as f64 / 1000.0),
                                if s.cover_url.is_empty() {
                                    None
                                } else {
                                    Some(s.cover_url.replace("http://", "https://"))
                                },
                                None,
                            )
                        })
                        .collect();
                    if page == 1 {
                        LxPlaylistTracksResult {
                            list: all,
                            is_end: true,
                        }
                    } else {
                        let (list, is_end) = slice_all_pages(all, page, limit);
                        LxPlaylistTracksResult { list, is_end }
                    }
                }
                other => {
                    match other {
                        Err(e) => log::warn!(
                            "[lx_catalog] WY 歌单 {} 宿主全量失败({})，回退 v6 分页",
                            playlist_id,
                            e
                        ),
                        Ok(_) => log::warn!(
                            "[lx_catalog] WY 歌单 {} 宿主全量为空，回退 v6 分页",
                            playlist_id
                        ),
                    }
                    let offset = (page - 1) * limit;
                    let url = format!(
                        "https://music.163.com/api/v6/playlist/detail?id={}&n={}&offset={}",
                        urlencode(playlist_id),
                        limit,
                        offset
                    );
                    let data = http_get_json(
                        &url,
                        &[
                            (
                                "User-Agent",
                                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
                            ),
                            ("Referer", "https://music.163.com"),
                            ("Cookie", "MUSIC_A=1"),
                        ],
                    )
                    .await?;
                    let tracks = data
                        .pointer("/playlist/tracks")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let list: Vec<LxSearchItem> = tracks
                        .iter()
                        .map(|song| {
                            let al = song.get("album").or_else(|| song.get("al"));
                            let ar = song
                                .get("artists")
                                .or_else(|| song.get("ar"))
                                .and_then(|v| v.as_array())
                                .cloned()
                                .unwrap_or_default();
                            let singer = ar
                                .iter()
                                .filter_map(|s| s.get("name").and_then(|n| n.as_str()))
                                .collect::<Vec<&str>>()
                                .join("、");
                            let duration = song
                                .get("duration")
                                .or_else(|| song.get("dt"))
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.0)
                                / 1000.0;
                            let img = al
                                .and_then(|a| a.get("picUrl"))
                                .and_then(|v| v.as_str())
                                .map(|s| s.replace("http://", "https://"));
                            simple_item(
                                source,
                                song.get("id").map(|v| v.to_string()).unwrap_or_default(),
                                song.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                                &singer,
                                al.and_then(|a| a.get("name"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(""),
                                al.and_then(|a| a.get("id"))
                                    .cloned()
                                    .unwrap_or(Value::String(String::new())),
                                format_play_time(duration),
                                img,
                                None,
                            )
                        })
                        .collect();
                    LxPlaylistTracksResult {
                        is_end: (list.len() as u32) < limit,
                        list,
                    }
                }
            }
        }
        "mg" => {
            // playlist_callback 旧接口已下线（返回 HTML → Invalid JSON）。改用咪咕 App
            // 同款 queryMusicListSongs.do（对齐插件 getMusicSheetInfo / playlist_fetcher
            // mg.rs）：30/页，code='000000' + list，短页翻页取全；条目字段
            // songName/artists/album/length/albumImgs 为该接口实测命名
            let mg_page_size = limit.min(30);
            let url = format!(
                "https://app.c.nf.migu.cn/MIGUM2.0/v1.0/user/queryMusicListSongs.do?musicListId={}&pageNo={}&pageSize={}",
                urlencode(playlist_id),
                page,
                mg_page_size
            );
            let data = http_get_json(
                &url,
                &[
                    ("User-Agent", "Mozilla/5.0 (iPhone; CPU iPhone OS 16_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148"),
                    ("Referer", "https://m.music.migu.cn/"),
                ],
            )
            .await?;
            if let Some(code) = data.get("code").and_then(|v| v.as_str()) {
                if code != "000000" {
                    return Err(CoreError::from(format!(
                        "MG playlist {}: code={}",
                        playlist_id, code
                    )));
                }
            }
            let raw_list = data
                .get("list")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let list: Vec<LxSearchItem> = raw_list
                .iter()
                .map(|item| {
                    // artists 为 [{name}] 数组；缺失时回退 singer 竖线串（"A|B" → "A、B"）
                    let singers = match item.get("artists") {
                        Some(v) if v.as_array().map(|a| !a.is_empty()).unwrap_or(false) => {
                            v.clone()
                        }
                        _ => item
                            .get("singer")
                            .and_then(|v| v.as_str())
                            .map(|s| Value::String(s.replace('|', "、")))
                            .unwrap_or(Value::Null),
                    };
                    let singer = format_singer_name(&singers, "name");
                    let song_id = match item.get("songId").or_else(|| item.get("id")) {
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Number(n)) => n.to_string(),
                        _ => String::new(),
                    };
                    simple_item(
                        source,
                        song_id,
                        item.get("songName")
                            .or_else(|| item.get("name"))
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                        &singer,
                        item.get("album")
                            .or_else(|| item.get("albumName"))
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                        item.get("albumId")
                            .cloned()
                            .unwrap_or(Value::String(String::new())),
                        format_play_time(mg_duration_seconds(item)),
                        mg_cover_url(item),
                        item.get("copyrightId")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                    )
                })
                .collect();
            LxPlaylistTracksResult {
                is_end: (list.len() as u32) < mg_page_size,
                list,
            }
        }
        _ => return Err(CoreError::from(format!("Unknown lx source: {}", source))),
    };
    Ok(result)
}

/// 咪咕 queryMusicListSongs 条目封面：albumImgs[0].img → albumPic/img3/img2/img1，
/// http(s) 原样、// 补 http:、裸路径补 d.musicapp.migu.cn 前缀（对齐 playlist_fetcher mg.rs）
pub(super) fn mg_cover_url(item: &Value) -> Option<String> {
    let mut raw = String::new();
    if let Some(imgs) = item.get("albumImgs").and_then(|v| v.as_array()) {
        if let Some(first) = imgs.first() {
            raw = first
                .get("img")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
        }
    }
    if raw.is_empty() {
        for key in ["albumPic", "img3", "img2", "img1"] {
            if let Some(s) = item.get(key).and_then(|v| v.as_str()) {
                if !s.is_empty() {
                    raw = s.to_string();
                    break;
                }
            }
        }
    }
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Some(raw);
    }
    if let Some(rest) = raw.strip_prefix("//") {
        return Some(format!("http://{rest}"));
    }
    Some(format!("http://d.musicapp.migu.cn{raw}"))
}

/// 咪咕时长：候选字段顺序取第一个有效值；"mm:ss"/"hh:mm:ss" 逐段 ×60 累加，
/// 数字 ≥1000 按毫秒折算、否则按秒，返回秒（对齐 playlist_fetcher mg.rs）
pub(super) fn mg_duration_seconds(item: &Value) -> f64 {
    for key in [
        "duration",
        "length",
        "songTime",
        "playTime",
        "timeLength",
        "songLength",
        "lengthOfTrack",
    ] {
        match item.get(key) {
            Some(Value::String(s)) if s.contains(':') => {
                let mut total = 0.0f64;
                let mut ok = true;
                for part in s.split(':') {
                    match part.trim().parse::<f64>() {
                        Ok(n) => total = total * 60.0 + n,
                        Err(_) => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok && total > 0.0 {
                    return total;
                }
            }
            Some(Value::Number(n)) => {
                let v = n.as_f64().unwrap_or(0.0);
                if v > 0.0 {
                    return if v >= 1000.0 {
                        (v / 1000.0).round()
                    } else {
                        v.round()
                    };
                }
            }
            _ => {}
        }
    }
    0.0
}

pub(super) fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

// ==================== 专辑曲目 ====================

/// 检测 albumId 是否为有效专辑 ID（而非回退的专辑名）。
/// derive 专辑时 albumId/albumMid 均空会回退到专辑名，此时直连 API 必失败，
/// 由调用方走搜索回退（对齐桌面 isValidAlbumId）。
pub(super) fn is_valid_album_id(source: &str, album_id: &str) -> bool {
    if album_id.is_empty() {
        return false;
    }
    if source == "tx" {
        // TX albumMid：字母数字组合，通常以 "00" 开头
        album_id.len() >= 6 && album_id.chars().all(|c| c.is_ascii_alphanumeric())
    } else {
        // kw/kg/wy/mg：纯数字 ID
        album_id.chars().all(|c| c.is_ascii_digit())
    }
}

/// LX 专辑曲目（对齐桌面 lxGetAlbumSongs）：kw/kg/tx/wy/mg 原生专辑接口。
/// tx 复用 lx_search.rs 的签名 AlbumSongList；其余源走公开 Web 接口，
/// 结果映射回 LxSearchItem（types 留空，播放时由 url_resolver 统一解析）。
/// album_id 无效（可能是回退的专辑名）或接口失败时返回空数组，由调用方走搜索回退。
pub async fn lx_album_songs(
    source: &str,
    album_id: &str,
    page: u32,
    limit: u32,
) -> Result<Vec<LxSearchItem>, CoreError> {
    if !is_valid_album_id(source, album_id) {
        return Ok(Vec::new());
    }
    match source {
        "tx" => crate::music::lx_search::tx_album_songs(album_id, page, limit).await,
        "kw" => {
            let url = format!(
                "http://www.kuwo.cn/api/www/album/albumInfo?albumid={}&pn={}&rn={}",
                urlencode(album_id),
                page,
                limit
            );
            let data = http_get_json(
                &url,
                &[
                    ("csrf", "ABCDEF"),
                    ("Cookie", "kw_token=ABCDEF"),
                    ("Referer", "http://www.kuwo.cn/"),
                ],
            )
            .await?;
            let music_list = data
                .pointer("/data/musicList")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let list: Vec<LxSearchItem> = music_list
                .iter()
                .map(|m| {
                    let rid = match m.get("rid").or_else(|| m.get("id")) {
                        Some(Value::Number(n)) => n.to_string(),
                        Some(Value::String(s)) => s.clone(),
                        _ => String::new(),
                    };
                    let duration = m
                        .get("duration")
                        .and_then(|v| {
                            v.as_f64()
                                .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
                        })
                        .unwrap_or(0.0);
                    simple_item(
                        "kw",
                        rid,
                        m.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                        m.get("artist").and_then(|v| v.as_str()).unwrap_or(""),
                        m.get("album").and_then(|v| v.as_str()).unwrap_or(""),
                        m.get("albumid")
                            .cloned()
                            .unwrap_or(Value::String(album_id.to_string())),
                        format_play_time(duration),
                        m.get("pic").and_then(|v| v.as_str()).map(|s| s.to_string()),
                        None,
                    )
                })
                .collect();
            Ok(list)
        }
        "kg" => {
            let url = format!(
                "http://mobilecdn.kugou.com/api/v3/album/song?albumid={}&page={}&pagesize={}",
                urlencode(album_id),
                page,
                limit
            );
            // v3 接口需带 UA + Referer，否则返回纯文本 "Access Deny"
            let data = http_get_json(&url, KG_V3_HEADERS).await?;
            let info_list = data
                .pointer("/data/info")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let list: Vec<LxSearchItem> = info_list.iter().filter_map(kg_filter_data_v3).collect();
            Ok(list)
        }
        "wy" => {
            let url = format!("https://music.163.com/api/album/{}", urlencode(album_id));
            let data = http_get_json(
                &url,
                &[
                    (
                        "User-Agent",
                        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
                    ),
                    ("Referer", "https://music.163.com"),
                    ("Cookie", "MUSIC_A=1"),
                ],
            )
            .await?;
            let songs = data
                .get("songs")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let list: Vec<LxSearchItem> = songs
                .iter()
                .map(|song| {
                    let al = song.get("album").or_else(|| song.get("al"));
                    let ar = song
                        .get("artists")
                        .or_else(|| song.get("ar"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let singer = ar
                        .iter()
                        .filter_map(|s| s.get("name").and_then(|n| n.as_str()))
                        .collect::<Vec<&str>>()
                        .join("、");
                    let duration = song
                        .get("duration")
                        .or_else(|| song.get("dt"))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0)
                        / 1000.0;
                    let img = al
                        .and_then(|a| a.get("picUrl"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.replace("http://", "https://"));
                    simple_item(
                        "wy",
                        song.get("id").map(|v| v.to_string()).unwrap_or_default(),
                        song.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                        &singer,
                        al.and_then(|a| a.get("name"))
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                        al.and_then(|a| a.get("id"))
                            .cloned()
                            .unwrap_or(Value::String(album_id.to_string())),
                        format_play_time(duration),
                        img,
                        None,
                    )
                })
                .collect();
            Ok(list)
        }
        "mg" => {
            let url = format!(
                "https://m.music.migu.cn/migu/remoting/cms_album_song_list_tag?albumId={}&pageNo={}&pageSize={}",
                urlencode(album_id),
                page,
                limit
            );
            let data = http_get_json(&url, &[]).await?;
            let raw_list = data
                .get("resultList")
                .or_else(|| data.get("list"))
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let list: Vec<LxSearchItem> = raw_list
                .iter()
                .map(|item| {
                    let singers = item
                        .get("singerList")
                        .or_else(|| item.get("singers"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let singer = format_singer_name(&singers, "name");
                    let img = item
                        .get("img3")
                        .or_else(|| item.get("img2"))
                        .or_else(|| item.get("img1"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    let duration = item.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    simple_item(
                        "mg",
                        item.get("songId")
                            .or_else(|| item.get("id"))
                            .map(|v| v.to_string())
                            .unwrap_or_default(),
                        item.get("name")
                            .or_else(|| item.get("songName"))
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                        &singer,
                        item.get("album")
                            .or_else(|| item.get("albumName"))
                            .and_then(|v| v.as_str())
                            .unwrap_or(""),
                        item.get("albumId")
                            .cloned()
                            .unwrap_or(Value::String(album_id.to_string())),
                        format_play_time(duration),
                        img,
                        item.get("copyrightId")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                    )
                })
                .collect();
            Ok(list)
        }
        _ => Err(CoreError::from(format!("Unknown lx source: {}", source))),
    }
}

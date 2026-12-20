use super::*;

pub(super) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 伪随机参数（仅用于酷我 pl3_getlist 防缓存参数，无安全需求）
pub(super) fn kw_rand_param() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static STATE: AtomicU64 = AtomicU64::new(0);
    let n = STATE.fetch_add(0x9E3779B97F4A7C15, Ordering::Relaxed);
    (now_ms() ^ n).wrapping_mul(0x2545F4914F6CDD1D) % 100_000_000
}

/// 全量列表按页切片（page==1 由调用方直接返回全量；page>1 走 start=(page-1)*limit），
/// is_end = start + 本页长度 >= 全量长度。
pub(super) fn slice_all_pages(
    all: Vec<LxSearchItem>,
    page: u32,
    limit: u32,
) -> (Vec<LxSearchItem>, bool) {
    let start = ((page - 1) * limit) as usize;
    if start >= all.len() {
        return (Vec::new(), true);
    }
    let end = (start + limit as usize).min(all.len());
    let is_end = start + (end - start) >= all.len();
    (all[start..end].to_vec(), is_end)
}

/// 构造简化 LxSearchItem（专辑/歌单接口不返回音质信息，types 留空，
/// 播放时由 url_resolver 统一解析）。
#[allow(clippy::too_many_arguments)]
pub(super) fn simple_item(
    source: &str,
    songmid: String,
    name: &str,
    singer: &str,
    album_name: &str,
    album_id: Value,
    interval: String,
    img: Option<String>,
    copyright_id: Option<String>,
) -> LxSearchItem {
    LxSearchItem {
        name: decode_name(name),
        singer: decode_name(singer),
        album_name: decode_name(album_name),
        album_id,
        songmid,
        source: source.to_string(),
        interval,
        img,
        hash: None,
        str_media_mid: None,
        song_id: None,
        album_mid: None,
        copyright_id,
        types: Vec::new(),
        lx_types: None,
    }
}

/// KG v9 歌单页单次全量（对齐桌面端 kgSheetTracksV9 与 playlist_fetcher 的 v9 逻辑）。
/// 注意：该域名 HTTPS 证书 CN 不匹配，必须走明文 http。
pub(super) async fn kg_playlist_tracks_v9(
    playlist_id: &str,
) -> Result<Vec<LxSearchItem>, CoreError> {
    let url = format!(
        "http://www2.kugou.kugou.com/yueku/v9/special/single/{}-5-9999.html",
        urlencode(playlist_id)
    );
    let html = http_get_text(&url, KG_V3_HEADERS).await?;
    let re = KG_GLOBAL_DATA_RE
        .get_or_init(|| Regex::new(r"(?s)global\.data\s*=\s*(\[.+]);").expect("invalid regex"));
    let json_text = re
        .captures(&html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
        .ok_or("v9 页面未找到 global.data")?;
    let arr: Value = serde_json::from_str(json_text).map_err(|e| e.to_string())?;
    let items = arr.as_array().ok_or("v9 页面 global.data 不是数组")?;
    // v9 页 duration 为毫秒，换算为秒后再走 v3 条目映射
    let list: Vec<LxSearchItem> = items
        .iter()
        .filter_map(|item| {
            let mut item = item.clone();
            if let Some(ms) = item.get("duration").and_then(|v| v.as_f64()) {
                if let Some(obj) = item.as_object_mut() {
                    obj.insert("duration".to_string(), serde_json::json!(ms / 1000.0));
                }
            }
            kg_filter_data_v3(&item)
        })
        .collect();
    if list.is_empty() {
        return Err(CoreError::from("v9 页面歌曲列表为空".to_string()));
    }
    Ok(list)
}

/// KW musiclist 条目 → LxSearchItem（getlistinfo / pl3_getlist 字段形态一致：
/// id/rid、name、artist、album、albumid、duration(字符串秒)、albumpic/pic）。
pub(super) fn kw_music_item(source: &str, m: &Value) -> LxSearchItem {
    // id 可能是数字或 "MUSIC_xxx" 形式的字符串
    let rid = match m.get("id") {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    };
    let rid = rid.strip_prefix("MUSIC_").unwrap_or(&rid).to_string();
    let duration = m
        .get("duration")
        .and_then(|v| v.as_str().and_then(|s| s.parse::<f64>().ok()))
        .unwrap_or(0.0);
    let img = m
        .get("albumpic")
        .or_else(|| m.get("pic"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    simple_item(
        source,
        rid,
        m.get("name").and_then(|v| v.as_str()).unwrap_or(""),
        m.get("artist").and_then(|v| v.as_str()).unwrap_or(""),
        m.get("album").and_then(|v| v.as_str()).unwrap_or(""),
        m.get("albumid")
            .cloned()
            .unwrap_or(Value::String(String::new())),
        format_play_time(duration),
        img,
        None,
    )
}

/// KW 歌单整单分页取全（移植酷我插件 pl3_getlist 导入逻辑，老接口单次 rn=1000
/// 会被服务端截断）：pn 从 0 开始、rn=80；totalPage=ceil(total/80)；页签名去重；
/// 页间隔 200~300ms；最多 200 页。任一页失败返回 Err，由调用方整体回退老接口。
pub(super) async fn kw_playlist_tracks_all(
    playlist_id: &str,
) -> Result<Vec<LxSearchItem>, CoreError> {
    const PAGE_SIZE: usize = 80;
    const MAX_PAGES: u32 = 200;
    let mut all: Vec<LxSearchItem> = Vec::new();
    let mut page_signatures: std::collections::HashSet<String> = std::collections::HashSet::new();
    // 首页响应前 total 未知，用 u64::MAX 表示"未知"（对齐桌面 Infinity）
    let mut total_page: u64 = u64::MAX;
    let mut pn: u32 = 0;
    loop {
        if pn >= MAX_PAGES {
            return Err(CoreError::from("酷我歌单分页超出合理范围".to_string()));
        }
        let url = format!(
            "http://nplserver.kuwo.cn/pl.svc?op=pl3_getlist&pid={}&pn={}&rn={}&encode=utf-8&plat=pc&corp=kuwo&uid={}&sid={}&devid={}&prod=MUSIC_9.6.0.0_W1&ttime={}&sig={}&source=kwmusic_web_1.exe",
            urlencode(playlist_id),
            pn,
            PAGE_SIZE,
            kw_rand_param(),
            kw_rand_param(),
            kw_rand_param(),
            now_secs(),
            kw_rand_param(),
        );
        let body = http_get_json(&url, &[("Referer", "https://www.kuwo.cn/")]).await?;
        if body.get("errcode").and_then(|v| v.as_i64()) != Some(0) {
            return Err(CoreError::from(format!(
                "pl3_getlist errcode={:?}",
                body.get("errcode").cloned().unwrap_or(Value::Null)
            )));
        }
        let info = body.get("info").ok_or("pl3_getlist 缺少 info")?;
        let musiclist = info
            .get("musiclist")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if let Some(t) = info.get("total").and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        }) {
            total_page = t.div_ceil(PAGE_SIZE as u64);
        }
        // 页签名去重：上游重复返回同一页说明异常，报错退出（触发整体回退）
        let signature = serde_json::to_string(
            &musiclist
                .iter()
                .map(|m| {
                    m.get("id")
                        .or_else(|| m.get("musicrid"))
                        .cloned()
                        .unwrap_or(Value::Null)
                })
                .collect::<Vec<_>>(),
        )
        .unwrap_or_default();
        if !musiclist.is_empty() && !page_signatures.insert(signature) {
            return Err(CoreError::from("酷我歌单分页重复".to_string()));
        }
        // total 已知但本页为空 → 翻页提前结束
        if musiclist.is_empty() && total_page != u64::MAX && (pn as u64 + 1) <= total_page {
            return Err(CoreError::from("酷我歌单分页提前结束".to_string()));
        }
        all.extend(musiclist.iter().map(|m| kw_music_item("kw", m)));
        let got = musiclist.len();
        pn += 1;
        // 终止：翻完 totalPage（total 未知时按当页不足 80 判定收尾）
        if pn as u64 >= total_page || got < PAGE_SIZE {
            break;
        }
        // 翻页间隔，降低上游风控阈值触发概率（与酷我插件一致）
        tokio::time::sleep(Duration::from_millis(200 + (kw_rand_param() % 100))).await;
    }
    if all.is_empty() {
        return Err(CoreError::from("pl3_getlist 空列表".to_string()));
    }
    Ok(all)
}

/// TX 歌单 qzone 接口单次全量（对齐桌面端 txSheetTracksFullFetch，QQ 插件导入
/// 同款，大歌单可完整加载）。响应可能为 JSONP 包裹：去掉 callback( 前缀与结尾 )。
pub(super) async fn tx_playlist_tracks_full_fetch(
    playlist_id: &str,
) -> Result<Vec<LxSearchItem>, CoreError> {
    let url = format!(
        "https://i.y.qq.com/qzone-music/fcg-bin/fcg_ucc_getcdinfo_byids_cp.fcg?type=1&utf8=1&disstid={}&loginUin=0&format=json",
        urlencode(playlist_id)
    );
    let referer = format!("https://y.qq.com/n/ryqq/playlist/{}", playlist_id);
    let text = http_get_text(&url, &[("Referer", referer.as_str()), ("Cookie", "uin=0")]).await?;
    // 去掉 JSONP 包裹：前缀函数名 + 结尾右括号
    let mut body = text.trim();
    for prefix in ["MusicJsonCallback(", "jsonCallback(", "callback("] {
        if let Some(rest) = body.strip_prefix(prefix) {
            body = rest;
            break;
        }
    }
    let body = body.trim_end();
    let body = body.strip_suffix(')').unwrap_or(body);
    let data: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let song_all = data
        .pointer("/cdlist/0/songlist")
        .or_else(|| data.pointer("/data/cdlist/0/songlist"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if song_all.is_empty() {
        return Err(CoreError::from("empty songlist".to_string()));
    }
    Ok(tx_handle_result(&Value::Array(song_all)))
}

/// TX 歌单详情经典 Web 兜底：不依赖新签名(musics.fcg)风控体系。
pub(super) async fn tx_sheet_tracks_web_fallback(
    playlist_id: &str,
    page: u32,
    limit: u32,
) -> Result<Vec<LxSearchItem>, CoreError> {
    let url = format!(
        "https://c.y.qq.com/qzone/fcg-bin/fcg_ucc_getcdinfo_byids_cp.fcg?type=1&json=1&utf8=1&onlysong=0&new_format=1&disstid={}&format=json&g_tk=5381&loginUin=0&hostUin=0&inCharset=utf8&outCharset=utf-8&notice=0&platform=jq&needNewCode=0",
        urlencode(playlist_id)
    );
    let result = http_get_json(
        &url,
        &[
            ("User-Agent", "Mozilla/5.0 (iPhone; CPU iPhone OS 14_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/14.0 Mobile/15E148 Safari/604.1"),
            ("Referer", "https://y.qq.com/"),
        ],
    )
    .await?;
    let song_all = result
        .pointer("/data/cdlist/0/songlist")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let start = ((page - 1) * limit) as usize;
    let songlist: Vec<Value> = song_all
        .into_iter()
        .skip(start)
        .take(limit as usize)
        .collect();
    Ok(tx_handle_result(&Value::Array(songlist)))
}

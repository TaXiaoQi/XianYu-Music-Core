use crate::error::CoreError;
// 歌单导入汽水音乐平台实现：自前端 playlistImportQishui.ts 移植（内置主链路）。

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};

use super::common::{
    http_fetch_json, percent_encode_component, PlaylistImportResult, PlaylistInfo, PlaylistSong,
};

// ==================== 常量（与移动端 qishui_sheet_import.dart 对齐） ====================

const PC_BASE: &str = "https://api.qishui.com/luna/pc";
const PC_QUERY: &str = "aid=386088&app_name=luna_pc&region=cn&geo_region=cn&os_region=cn&sim_region=&device_id=2081836196178571&cdid=&iid=2081836196182667&version_name=3.8.0&version_code=30080000&channel=official&build_mode=master&network_carrier=&ac=wifi&tz_name=Asia/Shanghai&resolution=&device_platform=windows&device_type=Windows&os_version=Windows%2011%20Pro%20for%20Workstations&fp=2081836196178571";
const PC_HEADERS: &[(&str, &str)] = &[
    ("Accept", "*/*"),
    ("Content-Type", "application/json; charset=utf-8"),
    ("Accept-Encoding", "gzip, deflate"),
    ("User-Agent", "LunaPC/3.8.0(467160162)"),
    ("x-luna-background-type", "foreground"),
    ("x-luna-is-background-req", "0"),
    ("x-luna-is-local-user", "0"),
];
const WEB_SHARE_URL: &str = "https://music.douyin.com/qishui/share/playlist";
const WEB_SHARE_HEADERS: &[(&str, &str)] = &[
    (
        "Accept",
        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
    ),
    (
        "User-Agent",
        "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
    ),
];
const DOUYIN_IMAGE_BASE: &str = "https://p3-luna.douyinpic.com/img/";
/// build_image_url_from_cover 的默认尺寸（对齐 TS 默认参数）
const DEFAULT_COVER_SIZE: &str = "960:960";

const QUALITY_TO_BAKA: &[(&str, &str)] = &[
    ("medium", "128k"),
    ("higher", "192k"),
    ("highest", "320k"),
    ("lossless", "flac"),
    ("hi_res", "hires"),
    ("spatial", "atmos"),
];
const FALLBACK_BITRATE: &[(&str, i64)] = &[
    ("medium", 128000),
    ("higher", 192000),
    ("highest", 320000),
    ("lossless", 1411000),
    ("hi_res", 2304000),
    ("spatial", 324000),
];

// 关键词/来源判定（isQishuiKeyword / isQishuiSource）留在 TS，不移植。

// ==================== 正则（统一惰性初始化） ====================

struct Patterns {
    /// 纯数字 ID：^(\d+)$
    plain_id: Regex,
    /// 长数字串：\b\d{10,}\b
    long_id: Regex,
    /// 文本中的 URL：https?://[^\s@]+
    url: Regex,
    /// URL 路径 playlist/<id>
    playlist_path: Regex,
    /// URL 参数 playlist_id
    playlist_id: Regex,
    /// URL 参数 ugc_video_id
    ugc_video_id: Regex,
    /// URL 参数 id
    id_param: Regex,
    /// 落地页正文 playlist/<id>
    body_playlist_path: Regex,
    /// 落地页正文 playlist_id
    body_playlist_id: Regex,
    /// 落地页正文 id
    body_id_param: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| Patterns {
        plain_id: Regex::new(r"^(\d+)$").expect("内置静态正则必须可编译"),
        long_id: Regex::new(r"\b\d{10,}\b").expect("内置静态正则必须可编译"),
        url: Regex::new(r"https?://[^\s@]+").expect("内置静态正则必须可编译"),
        playlist_path: Regex::new(r"playlist/([\d]+)").expect("内置静态正则必须可编译"),
        playlist_id: Regex::new(r"[?&]playlist_id=([\d]+)").expect("内置静态正则必须可编译"),
        ugc_video_id: Regex::new(r"[?&]ugc_video_id=([\d]+)").expect("内置静态正则必须可编译"),
        id_param: Regex::new(r"[?&]id=([\d]+)").expect("内置静态正则必须可编译"),
        body_playlist_path: Regex::new(r"playlist/(\d+)").expect("内置静态正则必须可编译"),
        body_playlist_id: Regex::new(r"[?&]playlist_id=(\d+)").expect("内置静态正则必须可编译"),
        body_id_param: Regex::new(r"[?&]id=(\d+)").expect("内置静态正则必须可编译"),
    })
}

// ==================== 对齐 JS 语义的取值工具 ====================

/// 对齐 JS `typeof v === 'object' && v !== null`（JS 中数组也算 object）
fn is_object_like(v: &Value) -> bool {
    v.is_object() || v.is_array()
}

/// 对齐 JS `String(v ?? '')`：null/undefined → ''，标量按 JS 规则字符串化
fn js_string(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        // 容器类型在 JS 中 String() 退化为 "[object Object]"，真实数据不会走到这里
        Some(Value::Array(_) | Value::Object(_)) => "[object Object]".to_string(),
        Some(other) => other.to_string(),
    }
}

/// 对齐 TS firstText：第一个字符串化后非空且不等于 "null" 的值
fn first_text(vals: &[Option<&Value>]) -> String {
    for v in vals {
        let s = js_string(*v);
        if !s.is_empty() && s != "null" {
            return s;
        }
    }
    String::new()
}

/// 对齐 TS firstNotEmpty：第一个非空字符串
fn first_not_empty(candidates: &[String]) -> String {
    candidates
        .iter()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_default()
}

/// 对齐 TS asInt：有限数字截断为 i64，其余为 None
fn as_int(v: Option<&Value>) -> Option<i64> {
    v.and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .map(|n| n.trunc() as i64)
}

/// 对齐 TS normalizeDurationSeconds：正整数秒；> 10000 视为毫秒入参除以 1000
fn normalize_duration_seconds(v: Option<&Value>) -> Option<i64> {
    let n = as_int(v)?;
    if n <= 0 {
        return None;
    }
    Some(if n > 10000 { n / 1000 } else { n })
}

/// 对齐 TS asMapList：数组过滤出对象元素（显式排除数组）
fn as_map_list(v: Option<&Value>) -> Vec<Value> {
    match v {
        Some(Value::Array(arr)) => arr.iter().filter(|e| e.is_object()).cloned().collect(),
        _ => Vec::new(),
    }
}

/// 对齐 TS buildImageUrlFromCover：uri+template_prefix 拼静态图 URL，否则取 urls 首个
pub fn build_image_url_from_cover(url_cover: Option<&Value>, size: &str) -> String {
    let Some(v) = url_cover else {
        return String::new();
    };
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Object(obj) => {
            let uri = js_string(obj.get("uri"));
            let template_prefix = js_string(obj.get("template_prefix"));
            if !uri.is_empty() && !template_prefix.is_empty() {
                return format!(
                    "{}{}~{}-resize:{}.png",
                    DOUYIN_IMAGE_BASE, uri, template_prefix, size
                );
            }
            if let Some(Value::Array(raw_urls)) = obj.get("urls") {
                let urls: Vec<String> = raw_urls
                    .iter()
                    .map(|e| js_string(Some(e)))
                    .filter(|e| !e.is_empty())
                    .collect();
                if let Some(first) = urls.first() {
                    if uri.is_empty() || first.contains(&uri) {
                        return first.clone();
                    }
                    return format!("{}{}", first, uri);
                }
            }
            String::new()
        }
        _ => String::new(),
    }
}

/// 对齐 TS firstUrlList：cover.urls 数组里第一个非空字符串
fn first_url_list(cover: Option<&Value>) -> String {
    if let Some(Value::Array(urls)) = cover.and_then(|v| v.get("urls")) {
        for u in urls {
            let s = js_string(Some(u));
            if !s.is_empty() {
                return s;
            }
        }
    }
    String::new()
}

// ==================== 歌单详情主入口 ====================

pub(super) async fn get_list_detail_qishui(
    raw_id: &str,
) -> Result<PlaylistImportResult, CoreError> {
    let Some(id) = extract_qishui_id(raw_id).await else {
        return Ok(PlaylistImportResult::empty("qishui"));
    };

    let detail = match fetch_playlist_detail(&id).await? {
        Some(detail) => detail,
        None => return Ok(PlaylistImportResult::empty("qishui")),
    };
    if detail.media_resources.is_empty() {
        return Ok(PlaylistImportResult::empty("qishui"));
    }

    let mut songs: Vec<PlaylistSong> = Vec::new();
    for raw in &detail.media_resources {
        if let Some(parsed) = format_track(raw) {
            songs.push(parsed);
        }
    }
    if songs.is_empty() {
        return Ok(PlaylistImportResult::empty("qishui"));
    }

    let sheet = parse_playlist_item(detail.playlist_info.as_ref());
    let info = PlaylistInfo {
        name: sheet.title,
        img: sheet.artwork,
        desc: sheet.description,
        author: sheet.artist,
        play_count: (if sheet.works_num != 0 {
            sheet.works_num
        } else {
            songs.len() as i64
        })
        .to_string(),
    };
    let total = if sheet.works_num > 0 {
        sheet.works_num
    } else {
        songs.len() as i64
    };

    Ok(PlaylistImportResult {
        source: "qishui".to_string(),
        songs,
        total,
        info,
    })
}

// ==================== ID 提取（抄 extractQishuiId） ====================

async fn extract_qishui_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let p = patterns();

    // 纯数字 ID
    if let Some(caps) = p.plain_id.captures(trimmed) {
        return Some(caps[1].to_string());
    }

    if let Some(id) = extract_id_from_url(trimmed) {
        return Some(id);
    }

    // 长数字串兜底
    if let Some(m) = p.long_id.find(trimmed) {
        return Some(m.as_str().to_string());
    }

    // 遍历文本中的所有链接；短链需要请求解析
    for m in p.url.find_iter(trimmed) {
        let url = m.as_str();
        if let Some(id) = extract_id_from_url(url) {
            return Some(id);
        }
        let lower = url.to_lowercase();
        if lower.contains("douyin.com/s/") || lower.contains("qishui.douyin.com") {
            if let Some(id) = resolve_redirect_id(url).await {
                return Some(id);
            }
        }
    }
    None
}

fn extract_id_from_url(url: &str) -> Option<String> {
    let p = patterns();
    if let Some(caps) = p.playlist_path.captures(url) {
        return Some(caps[1].to_string());
    }
    if let Some(caps) = p.playlist_id.captures(url) {
        return Some(caps[1].to_string());
    }
    if let Some(caps) = p.ugc_video_id.captures(url) {
        return Some(caps[1].to_string());
    }
    if let Some(caps) = p.id_param.captures(url) {
        return Some(caps[1].to_string());
    }
    None
}

/// 短链解析：读 location 逐跳跟随；落地页直接正则提取
async fn resolve_redirect_id(url: &str) -> Option<String> {
    let resp = match http_fetch_json(url, "GET", WEB_SHARE_HEADERS, None, None).await {
        Ok(resp) => resp,
        Err(e) => {
            log::warn!("[playlist_fetcher] [qs-import] 短链解析失败: {}", e);
            return None;
        }
    };

    if let Some(location) = resp.header("location") {
        if !location.is_empty() {
            if let Some(id) = extract_id_from_url(location) {
                return Some(id);
            }
            let lower = location.to_lowercase();
            if lower.contains("douyin.com/s/") || lower.contains("qishui.douyin.com") {
                return Box::pin(resolve_redirect_id(location)).await;
            }
        }
    }

    // httpFetch 可能已自动跟随重定向：从落地页内容提取
    let body = resp.text.as_str();
    if !body.is_empty() {
        if let Some(caps) = patterns().body_playlist_path.captures(body) {
            return Some(caps[1].to_string());
        }
        if let Some(caps) = patterns().body_playlist_id.captures(body) {
            return Some(caps[1].to_string());
        }
        if let Some(caps) = patterns().body_id_param.captures(body) {
            return Some(caps[1].to_string());
        }
    }
    None
}

// ==================== 歌单详情（PC API → web 兜底） ====================

struct QishuiPlaylistDetail {
    playlist_info: Option<Value>,
    media_resources: Vec<Value>,
}

async fn fetch_playlist_detail(id: &str) -> Result<Option<QishuiPlaylistDetail>, CoreError> {
    let api_detail = fetch_from_api(id).await?;
    if let Some(api) = &api_detail {
        if !api.media_resources.is_empty() {
            return Ok(api_detail);
        }
    }

    if let Some(web_detail) = fetch_from_web(id).await {
        if !web_detail.media_resources.is_empty() {
            let info_id = web_detail
                .playlist_info
                .as_ref()
                .and_then(|info| info.get("id"))
                .map(|v| js_string(Some(v)))
                .unwrap_or_default();
            if info_id == id {
                return Ok(Some(web_detail));
            }
        }
    }
    Ok(None)
}

async fn fetch_from_api(id: &str) -> Result<Option<QishuiPlaylistDetail>, CoreError> {
    let mut cursor = String::new();
    let mut playlist_info: Option<Value> = None;
    let mut resources: Vec<Value> = Vec::new();
    let mut seen_cursors: HashSet<String> = HashSet::new();
    for page in 0..10000 {
        let url = format!(
            "{}/playlist/detail?{}&playlist_id={}&cursor={}&count=100",
            PC_BASE,
            PC_QUERY,
            id,
            percent_encode_component(&cursor)
        );
        let resp = http_fetch_json(&url, "GET", PC_HEADERS, None, None).await?;
        let data = &resp.body;
        let media_resources = data.get("media_resources");
        if !is_object_like(data) || !media_resources.is_some_and(Value::is_array) {
            if page == 0 {
                return Ok(None);
            }
            return Err(CoreError::from("[汽水音乐] 歌单分页数据异常".to_string()));
        }
        if playlist_info.is_none() {
            if let Some(playlist) = data.get("playlist").filter(|v| is_object_like(v)) {
                playlist_info = Some(playlist.clone());
            }
        }
        if let Some(items) = media_resources.and_then(Value::as_array) {
            for item in items {
                if is_object_like(item) {
                    resources.push(item.clone());
                }
            }
        }
        // has_more === true | 1 | "1"
        let has_more = match data.get("has_more") {
            Some(v) => {
                v.as_bool() == Some(true) || v.as_i64() == Some(1) || v.as_str() == Some("1")
            }
            None => false,
        };
        if !has_more {
            return Ok(Some(QishuiPlaylistDetail {
                playlist_info,
                media_resources: resources,
            }));
        }
        let next = js_string(data.get("next_cursor"));
        if resources.is_empty() || next.is_empty() || next == cursor || seen_cursors.contains(&next)
        {
            return Err(CoreError::from("[汽水音乐] 歌单分页游标未推进".to_string()));
        }
        seen_cursors.insert(next.clone());
        cursor = next;
    }
    Ok(None)
}

async fn fetch_from_web(id: &str) -> Option<QishuiPlaylistDetail> {
    let url = format!("{}?playlist_id={}", WEB_SHARE_URL, id);
    let resp = match http_fetch_json(&url, "GET", WEB_SHARE_HEADERS, None, None).await {
        Ok(resp) => resp,
        Err(e) => {
            log::warn!("[playlist_fetcher] [qs-import] web 分享页解析失败: {}", e);
            return None;
        }
    };
    let html = resp.text;
    if html.is_empty() {
        return None;
    }
    let router_data = extract_router_data(&html)?;
    let playlist_page = router_data
        .get("loaderData")
        .and_then(|loader| loader.get("playlist_page"))
        .filter(|v| is_object_like(v))?;
    let playlist_info = playlist_page
        .get("playlistInfo")
        .filter(|v| is_object_like(v))
        .cloned();
    let media_resources = playlist_page
        .get("medias")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter(|e| is_object_like(e)).cloned().collect())
        .unwrap_or_default();
    Some(QishuiPlaylistDetail {
        playlist_info,
        media_resources,
    })
}

fn extract_router_data(html: &str) -> Option<Value> {
    const ASSIGNMENT: &str = "_ROUTER_DATA = ";
    // 归一化 CRLF：Windows 下 git autocrlf checkout 的 fixture/文件可能带 \r，
    // 结束标记统一按 \n 匹配（网络 HTML 不受影响，归一化仅一次拷贝）
    let html = html.replace("\r\n", "\n");
    let start = html.find(ASSIGNMENT)?;
    let json_start = start + ASSIGNMENT.len();
    let rest = &html[json_start..];
    let end_rel = rest
        .find(";\nfunction runWindowFn")
        .or_else(|| rest.find(";</script>"))?;
    let decoded: Value = serde_json::from_str(&rest[..end_rel]).ok()?;
    if is_object_like(&decoded) {
        Some(decoded)
    } else {
        None
    }
}

// ==================== 条目格式化（抄 parseTrackItem） ====================

fn normalize_track(raw: &Value) -> Value {
    if let Some(entity) = raw.get("entity") {
        if is_object_like(entity) {
            if let Some(tw) = entity.get("track_wrapper") {
                if is_object_like(tw) {
                    if let Some(track) = tw.get("track") {
                        if is_object_like(track) {
                            return track.clone();
                        }
                    }
                }
            }
            if let Some(track) = entity.get("track") {
                if is_object_like(track) {
                    return track.clone();
                }
            }
            if let Some(video) = entity.get("video") {
                if is_object_like(video) {
                    return video.clone();
                }
            }
            if let Some(video) = entity.get("ugc_video") {
                if is_object_like(video) {
                    return video.clone();
                }
            }
        }
    }
    if let Some(track) = raw.get("track") {
        if is_object_like(track) {
            return track.clone();
        }
    }
    raw.clone()
}

fn format_track(raw: &Value) -> Option<PlaylistSong> {
    let track = normalize_track(raw);
    let is_video = is_video_track(raw, &track);
    let album = track.get("album").filter(|v| is_object_like(v));
    let video_id = first_text(&[
        track.get("video_id"),
        track.get("ugc_video_id"),
        track.get("id"),
        track.get("vid"),
    ]);
    let artwork = first_not_empty(&[
        build_image_url_from_cover(album.and_then(|a| a.get("url_cover")), DEFAULT_COVER_SIZE),
        build_image_url_from_cover(track.get("cover_url"), DEFAULT_COVER_SIZE),
        first_url_list(track.get("image_url")),
        first_url_list(track.get("share_cover_url")),
        js_string(track.get("coverURL")),
        js_string(track.get("firstFrameURL")),
    ]);
    let mut artist_entries = as_map_list(track.get("artists"));
    if artist_entries.is_empty() {
        if let Some(author_info) = track.get("author_info").filter(|v| is_object_like(v)) {
            artist_entries.push(author_info.clone());
        }
    }
    let singer_list = build_singer_list(&artist_entries);
    let primary_name = singer_list
        .first()
        .and_then(|primary| primary.get("name"))
        .map(|v| js_string(Some(v)))
        .unwrap_or_default();
    let fee = i64::from(
        track
            .get("label_info")
            .filter(|v| is_object_like(v))
            .and_then(|v| v.get("only_vip_playable"))
            .and_then(Value::as_bool)
            == Some(true),
    );
    let id = js_string(track.get("id"));
    let final_id = if id.is_empty() { video_id.clone() } else { id };
    if final_id.is_empty() {
        return None;
    }
    let title = first_not_empty(&[
        js_string(track.get("name")),
        js_string(track.get("title")),
        js_string(track.get("videoName")),
        js_string(track.get("desc")),
        String::new(),
    ]);
    let artist = first_not_empty(&[
        primary_name,
        js_string(track.get("artistName")),
        js_string(track.get("author")),
        String::new(),
    ]);
    // track.duration ?? track.duration_ms：仅 null/undefined 时回退
    let duration_raw = match track.get("duration") {
        Some(Value::Null) | None => track.get("duration_ms"),
        other => other,
    };
    let duration_sec = normalize_duration_seconds(duration_raw);
    let album_name = album
        .and_then(|a| a.get("name"))
        .map(|v| js_string(Some(v)))
        .unwrap_or_default();
    let album_id = album
        .and_then(|a| a.get("id"))
        .map(|v| js_string(Some(v)))
        .unwrap_or_default();
    let qualities = qualities_from_bit_rates(track.get("bit_rates"));

    let is_video_json = if is_video {
        Value::Bool(true)
    } else {
        Value::Null
    };
    let video_id_json = if is_video {
        Value::String(video_id.clone())
    } else {
        Value::Null
    };
    let vid_json = if is_video {
        Value::String(video_id.clone())
    } else {
        Value::String(first_text(&[track.get("vid"), track.get("video_id")]))
    };

    // 宿主补充键 songmid/name/singer/source：兼容播放链
    let raw_data = json!({
        "id": final_id.clone(),
        "title": title.clone(),
        "artist": artist.clone(),
        "singerList": singer_list,
        "album": album_name.clone(),
        "albumId": album_id,
        "artwork": artwork,
        "duration": duration_sec,
        "qualities": qualities,
        "fee": fee,
        "is_video": is_video_json,
        "videoId": video_id_json,
        "vid": vid_json,
        "songmid": final_id,
        "name": title,
        "singer": artist,
        "source": "qishui",
    });

    Some(PlaylistSong::new(
        &final_id,
        &title,
        &artist,
        &album_name,
        &artwork,
        duration_sec.unwrap_or(0) * 1000,
        "汽水音乐",
        "qishui",
        raw_data,
    ))
}

#[path = "qishui_track_utils.rs"]
mod track_utils;
use track_utils::*;

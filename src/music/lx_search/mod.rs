use crate::error::CoreError;
// lx_search.rs - LX 音源搜索（Rust 实现）
//
// 将前端 lxMusicSdk.ts 中的搜索逻辑迁移到 Rust，支持 kw / kg / tx / wy / mg / qs 六个音源。
// 搜索结果带 5 分钟缓存，供 find_alternative_lx_source 换源命令使用。
//
// 与前端搜索保持一致的字段解析和音质映射，确保换源匹配结果与前端搜索结果兼容。

use crate::music::url_resolver::LxTypeEntry;
use base64::Engine;
use regex::Regex;
use serde::Serialize;
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
// 拆分说明：各音源见 kw/kg/tx/wy/mg/qs.rs，共享工具与签名见本文件。

mod kg;
mod kw;
mod mg;
mod qs;
mod tx;
mod wy;

pub use kg::kg_filter_data_v3;
use kg::*;
use kw::*;
use mg::*;
use qs::*;
pub use qs::{qs_play_auth_to_cek, qs_resolve_play, QS_UA};
pub use tx::tx_handle_result;
use tx::*;
pub use tx::{random_5_digits, random_tx_guid};
pub use tx::{tx_album_songs, tx_batch_track_interval, tx_search_albums};
use wy::*;

/// 搜索结果项（与前端 LxSearchResultItem 对应）
#[derive(Serialize, Clone, Debug)]
pub struct LxSearchItem {
    pub name: String,
    pub singer: String,
    pub album_name: String,
    pub album_id: serde_json::Value,
    pub songmid: String,
    pub source: String,
    pub interval: String,
    pub img: Option<String>,
    pub hash: Option<String>,
    pub str_media_mid: Option<String>,
    pub song_id: Option<serde_json::Value>,
    pub album_mid: Option<String>,
    pub copyright_id: Option<String>,
    /// 音质列表 (type, size, hash)
    pub types: Vec<LxTypeTuple>,
    /// 音质 → { size, hash } 映射
    pub lx_types: Option<HashMap<String, LxTypeEntry>>,
}

/// 单页大小：搜索按 30/页翻页取数。各上游对单页 pageSize 上限不一
/// （大 pagesize 单请求会被截断成 30~47 条不等，即「搜不到更多」的根因），
/// 统一翻页拼取，limit≤30 时行为与原先单请求完全一致
pub const SEARCH_PAGE_SIZE: u32 = 30;
/// 最多翻页数：初始搜索 90 条（3 页），滚动加载更多逐步 +90（每档 3 页），
/// 20 页（600 条/源）封顶——热门歌上游总数数千，全量拉取会触发风控且尾部
/// 相关性早已无意义，600 条对搜索场景即"完整"
pub const SEARCH_MAX_PAGES: u32 = 20;

/// 跨页去重键：songmid/hash 优先（同源唯一），缺省回退 name+singer+album
pub fn search_dedup_key(it: &LxSearchItem) -> String {
    if !it.songmid.is_empty() {
        return format!("{}:{}", it.source, it.songmid);
    }
    if let Some(h) = &it.hash {
        if !h.is_empty() {
            return format!("{}:{}", it.source, h);
        }
    }
    format!("{}:{}:{}", it.source, it.name, it.singer)
}

/// 按页取数拼满 target 条：顺序翻页，某页不足一页（末页）或失败即提前收敛；
/// 已取得的页保留，全部失败才上抛首个错误。limit≤SEARCH_PAGE_SIZE 时仅请求 1 页。
/// 每页结果写入按页缓存——加载更多以更大 limit 重取时旧页命中缓存、只拉新页
pub async fn search_fill_pages<F, Fut>(
    source: &str,
    keyword: &str,
    target: u32,
    page_fetch: F,
) -> Result<Vec<LxSearchItem>, CoreError>
where
    F: Fn(u32) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<LxSearchItem>, CoreError>>,
{
    let pages = target.div_ceil(SEARCH_PAGE_SIZE).clamp(1, SEARCH_MAX_PAGES);
    let mut out: Vec<LxSearchItem> = Vec::new();
    let mut first_err: Option<String> = None;
    for page in 1..=pages {
        let items = if let Some(cached) = get_cached_search_page(source, keyword, page).await {
            cached
        } else {
            match page_fetch(page).await {
                Ok(fresh) => {
                    set_cached_search_page(source, keyword, page, fresh.clone()).await;
                    fresh
                }
                Err(e) => {
                    first_err = first_err.or(Some(String::from(e)));
                    break;
                }
            }
        };
        let fetched = items.len() as u32;
        out.extend(items);
        if fetched < SEARCH_PAGE_SIZE {
            break; // 末页：上游没有更多了
        }
    }
    if out.is_empty() {
        return Err(CoreError::from(
            first_err.unwrap_or_else(|| "search: no results".into()),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|it| seen.insert(search_dedup_key(it)));
    Ok(out)
}

#[derive(Serialize, Clone, Debug)]
pub struct LxTypeTuple {
    #[serde(rename = "type")]
    pub quality_type: String,
    pub size: Option<String>,
    pub hash: Option<String>,
}

pub(crate) fn push_lx_type(
    types: &mut Vec<LxTypeTuple>,
    lx_types: &mut HashMap<String, LxTypeEntry>,
    quality: &str,
    size: Option<String>,
    hash: Option<String>,
) {
    types.push(LxTypeTuple {
        quality_type: quality.into(),
        size: size.clone(),
        hash: hash.clone(),
    });
    lx_types.insert(quality.into(), LxTypeEntry { size, hash });
}

struct SearchCacheEntry {
    items: Vec<LxSearchItem>,
    expires_at: Instant,
    last_access: Instant,
}

static SEARCH_CACHE: OnceLock<Arc<RwLock<HashMap<String, SearchCacheEntry>>>> = OnceLock::new();

fn search_cache() -> &'static Arc<RwLock<HashMap<String, SearchCacheEntry>>> {
    SEARCH_CACHE.get_or_init(|| Arc::new(RwLock::new(HashMap::new())))
}

const SEARCH_CACHE_TTL_SECS: u64 = 300; // 5 分钟
/// 缓存硬上限：过期清理后仍超容量时，按 LRU（最久未访问）淘汰
const SEARCH_CACHE_MAX_ENTRIES: usize = 200;

fn make_search_cache_key(source: &str, keyword: &str, limit: u32) -> String {
    format!("{}/{}/{}", source, keyword, limit)
}

/// 按页缓存键：与整结果缓存共用一张表（前缀区分）。加载更多用更大 limit
/// 重取时，旧页直接命中本缓存，上游零重复请求
fn make_page_cache_key(source: &str, keyword: &str, page: u32) -> String {
    format!("page/{}/{}/{}", source, keyword, page)
}

/// 查询搜索缓存
///
/// 命中且未过期时返回拷贝并刷新 `last_access`（LRU）；过期则惰性删除该条目，
/// 避免过期项长期占内存。使用写锁以更新访问时间，缓存操作极轻量可接受。
async fn get_cached_search(source: &str, keyword: &str, limit: u32) -> Option<Vec<LxSearchItem>> {
    let key = make_search_cache_key(source, keyword, limit);
    let mut cache = search_cache().write().await;
    let now = Instant::now();
    let entry = cache.get_mut(&key)?;
    if entry.expires_at <= now {
        cache.remove(&key);
        return None;
    }
    entry.last_access = now;
    Some(entry.items.clone())
}

async fn set_cached_search(source: &str, keyword: &str, limit: u32, items: Vec<LxSearchItem>) {
    let mut cache = search_cache().write().await;
    let key = make_search_cache_key(source, keyword, limit);
    let now = Instant::now();
    cache.insert(
        key,
        SearchCacheEntry {
            items,
            expires_at: now + Duration::from_secs(SEARCH_CACHE_TTL_SECS),
            last_access: now,
        },
    );

    // 先清过期项；若仍超容量，按 last_access 最早淘汰（LRU）
    evict_search_cache(&mut cache, now);
}

/// 淘汰过期与超容量条目：先 `retain` 未过期项，再按 `last_access` 升序移除最旧条目直至不超上限
fn evict_search_cache(cache: &mut HashMap<String, SearchCacheEntry>, now: Instant) {
    cache.retain(|_, e| e.expires_at > now);
    let excess = cache.len().saturating_sub(SEARCH_CACHE_MAX_ENTRIES);
    if excess == 0 {
        return;
    }
    let mut keys: Vec<(String, Instant)> = cache
        .iter()
        .map(|(k, e)| (k.clone(), e.last_access))
        .collect();
    keys.sort_unstable_by_key(|(_, t)| *t);
    for (k, _) in keys.into_iter().take(excess) {
        cache.remove(&k);
    }
}

/// 按页缓存读写（与整结果缓存同表同 TTL 同 LRU 淘汰）
async fn get_cached_search_page(
    source: &str,
    keyword: &str,
    page: u32,
) -> Option<Vec<LxSearchItem>> {
    let key = make_page_cache_key(source, keyword, page);
    let mut cache = search_cache().write().await;
    let now = Instant::now();
    let entry = cache.get_mut(&key)?;
    if entry.expires_at <= now {
        cache.remove(&key);
        return None;
    }
    entry.last_access = now;
    Some(entry.items.clone())
}

async fn set_cached_search_page(source: &str, keyword: &str, page: u32, items: Vec<LxSearchItem>) {
    let mut cache = search_cache().write().await;
    let key = make_page_cache_key(source, keyword, page);
    let now = Instant::now();
    cache.insert(
        key,
        SearchCacheEntry {
            items,
            expires_at: now + Duration::from_secs(SEARCH_CACHE_TTL_SECS),
            last_access: now,
        },
    );
    evict_search_cache(&mut cache, now);
}

/// 清除搜索缓存
pub async fn clear_lx_search_cache() {
    let mut cache = search_cache().write().await;
    cache.clear();
}

pub fn format_play_time(seconds: f64) -> String {
    if seconds.is_nan() || seconds <= 0.0 {
        return "00:00".to_string();
    }
    let total = seconds as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{:02}:{:02}", m, s)
}

/// 网易云图片 ID 加密，用于拼接封面 CDN 路径。
///
/// 搜索接口只返回 `album.picId`、不返回 `picUrl`，需本地推导：
/// picId 与固定密钥逐字节异或 → MD5 → base64（`/`→`_`、`+`→`-`）。
/// （实现已提升至 `crate::music::cover_url::encrypt_netease_pic_id`，此处委托。）
use crate::music::cover_url::encrypt_netease_pic_id;

/// 由网易云专辑的 picId 构造封面 URL。
///
/// picId 可能是数字或字符串（超出 i64 精度时以字符串返回），两者都要支持。
fn wy_cover_url(album: &serde_json::Value) -> Option<String> {
    // 优先用接口直接给出的 picUrl（部分接口版本会返回）。
    if let Some(url) = album.get("picUrl").and_then(|v| v.as_str()) {
        if !url.is_empty() {
            return Some(url.replace("http://", "https://"));
        }
    }
    // 回退：用 picId 本地推导，避免为每首歌额外请求专辑详情。
    let pic = album.get("picId")?;
    let pic_id = match pic {
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => s.clone(),
        _ => return None,
    };
    if pic_id.is_empty() || pic_id == "0" {
        return None;
    }
    Some(format!(
        "https://p1.music.126.net/{}/{}.jpg",
        encrypt_netease_pic_id(&pic_id),
        pic_id
    ))
}

pub fn size_formate(bytes: f64) -> String {
    if bytes <= 0.0 {
        return "0B".to_string();
    }
    if bytes < 1024.0 {
        return format!("{}B", bytes as u64);
    }
    if bytes < 1024.0 * 1024.0 {
        return format!("{:.1}KB", bytes / 1024.0);
    }
    if bytes < 1024.0 * 1024.0 * 1024.0 {
        return format!("{:.1}MB", bytes / (1024.0 * 1024.0));
    }
    format!("{:.1}GB", bytes / (1024.0 * 1024.0 * 1024.0))
}

/// HTML 数字实体正则（`&#38;` / `&#x26;`），惰性编译一次复用
static HTML_NUMERIC_RE: OnceLock<Regex> = OnceLock::new();

/// 解码 HTML 数字实体（十进制/十六进制）为真实字符；无效码点原样保留
fn decode_numeric_entities(s: &str) -> String {
    let re = HTML_NUMERIC_RE
        .get_or_init(|| Regex::new(r"&#(x?[0-9a-fA-F]+);").expect("内置静态正则必须可编译"));
    re.replace_all(s, |caps: &regex::Captures| {
        let digits = &caps[1];
        let parsed = if let Some(hex) = digits
            .strip_prefix('x')
            .or_else(|| digits.strip_prefix('X'))
        {
            u32::from_str_radix(hex, 16)
        } else {
            digits.parse::<u32>()
        };
        match parsed {
            Ok(cp) if cp != 0 => char::from_u32(cp)
                .map(|c| c.to_string())
                .unwrap_or_else(|| caps[0].to_string()),
            _ => caps[0].to_string(),
        }
    })
    .into_owned()
}

/// HTML 实体解码（覆盖常见命名实体 + 数字实体，前缀等价于前端 `he` 库的常用场景）
pub fn decode_name(s: &str) -> String {
    let named = s
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");
    decode_numeric_entities(&named)
}

/// 从歌手数组中提取歌手名（与前端 formatSingerName 一致）
pub fn format_singer_name(singers: &serde_json::Value, name_key: &str) -> String {
    if let Some(arr) = singers.as_array() {
        let names: Vec<String> = arr
            .iter()
            .filter_map(|item| {
                item.get(name_key)
                    .and_then(|n| n.as_str())
                    .map(|s| decode_name(s.trim()))
                    .filter(|s| !s.is_empty())
            })
            .collect();
        return names.join("、");
    }
    if let Some(s) = singers.as_str() {
        return decode_name(s);
    }
    String::new()
}

/// 构造酷我封面 URL（把开头尺寸段替换为目标尺寸）
/// （实现已提升至 `crate::music::cover_url::build_kuwo_album_cover_url`，此处委托。）
use crate::music::cover_url::build_kuwo_album_cover_url as build_kuwo_cover_url;

/// 构造酷狗封面 URL（替换 {size} 占位符并升级为 HTTPS）
pub fn build_kugou_cover_url(url: &str, size: u32) -> Option<String> {
    let u = url.trim();
    if u.is_empty() {
        return None;
    }
    let u = u.replacen("http://", "https://", 1);
    let u = u.replace("{size}", &size.to_string());
    Some(u)
}

/// 全局 HTTP 客户端单例：复用连接池 / TLS 会话，避免每次请求重建 Client。
///
/// 保持默认 TLS 证书校验，避免搜索和解析链路被中间人篡改。
static HTTP_CLIENT: OnceLock<Result<reqwest::Client, CoreError>> = OnceLock::new();

pub fn http_client() -> &'static Result<reqwest::Client, CoreError> {
    HTTP_CLIENT.get_or_init(|| {
        crate::security::ssrf::outbound_client_builder(true)
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())
            .map_err(CoreError::from)
    })
}

pub async fn http_get_json(
    url: &str,
    headers: &[(&str, &str)],
) -> Result<serde_json::Value, CoreError> {
    let body = http_get_text(url, headers).await?;
    serde_json::from_str(&body)
        .map_err(|e| format!("Invalid JSON: {}", e))
        .map_err(CoreError::from)
}

/// GET 请求返回原始响应文本（酷我 rid_pic 封面接口为纯文本响应）
pub async fn http_get_text(url: &str, headers: &[(&str, &str)]) -> Result<String, CoreError> {
    crate::security::ssrf::validate_outbound_url_strict(url).await?;
    let client = http_client().as_ref().map_err(|e| e.clone())?;
    let mut req = client.get(url);
    for (key, value) in headers {
        req = req.header(*key, *value);
    }

    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp.text().await.map_err(|e| e.to_string())?;

    if status != 200 {
        return Err(CoreError::from(format!("HTTP {} for {}", status, url)));
    }
    Ok(body)
}

pub async fn http_post_json(
    url: &str,
    body: &str,
    headers: &[(&str, &str)],
) -> Result<serde_json::Value, CoreError> {
    let client = http_client().as_ref().map_err(|e| e.clone())?;
    let mut req = client.post(url).body(body.to_string());
    for (key, value) in headers {
        req = req.header(*key, *value);
    }

    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body_text = resp.text().await.map_err(|e| e.to_string())?;

    if status != 200 {
        return Err(CoreError::from(format!("HTTP {} for {}", status, url)));
    }

    serde_json::from_str(&body_text)
        .map_err(|e| format!("Invalid JSON: {}", e))
        .map_err(CoreError::from)
}

const TX_PART_1_INDEXES: [usize; 8] = [23, 14, 6, 36, 16, 40, 7, 19];
const TX_PART_2_INDEXES: [usize; 8] = [16, 1, 32, 12, 19, 27, 8, 5];
const TX_SCRAMBLE_VALUES: [u8; 20] = [
    89, 39, 179, 150, 218, 82, 58, 252, 177, 52, 186, 123, 120, 64, 242, 133, 143, 161, 121, 179,
];

fn sha1_hex(text: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(text.as_bytes());
    let result = hasher.finalize();
    hex::encode(result)
}

fn pick_hash_by_idx(hash: &str, indexes: &[usize]) -> String {
    indexes
        .iter()
        .map(|&idx| hash.chars().nth(idx).unwrap_or('0'))
        .collect()
}

/// TX 签名（与前端 zzcSign 一致）
pub fn zzc_sign(text: &str) -> String {
    let hash = sha1_hex(text);
    let part1 = pick_hash_by_idx(&hash, &TX_PART_1_INDEXES);
    let part2 = pick_hash_by_idx(&hash, &TX_PART_2_INDEXES);

    // part3: XOR scramble values with hash bytes
    let mut part3_bytes = Vec::with_capacity(20);
    for (i, &scramble) in TX_SCRAMBLE_VALUES.iter().enumerate() {
        let hex_pair = &hash[i * 2..i * 2 + 2];
        let hash_byte = u8::from_str_radix(hex_pair, 16).unwrap_or(0);
        part3_bytes.push(scramble ^ hash_byte);
    }

    // Base64 encode and remove [\/+=]
    let b64 = base64::engine::general_purpose::STANDARD.encode(&part3_bytes);
    let b64_clean: String = b64
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | '+' | '='))
        .collect();

    format!("zzc{}{}{}", part1, b64_clean, part2).to_lowercase()
}

pub fn mg_create_signature(time: &str, text: &str) -> (String, String) {
    let device_id = "963B7AA0D21511ED807EE5846EC87D20";
    let signature_md5 = "6cdc72a439cef99a3418d2a78aa28c73";
    let input = format!(
        "{}{}yyapp2d16148780a1dcc7408e06336b98cfd50{}{}",
        text, signature_md5, device_id, time
    );
    let sign = format!("{:x}", md5::compute(input.as_bytes()));
    (sign, device_id.to_string())
}

/// 搜索 LX 音源
///
/// 优先查询缓存，缓存未命中时执行实际搜索。
/// 搜索成功后自动写入缓存。
pub async fn lx_search(
    source: &str,
    keyword: &str,
    limit: u32,
) -> Result<Vec<LxSearchItem>, CoreError> {
    // 归一化 limit：0 表示使用各音源默认值，缓存键统一用实际查询条数，避免同一结果存多份
    let default_limit = match source {
        "tx" => 50,
        "mg" => 20,
        _ => 30,
    };
    let actual_limit = if limit == 0 { default_limit } else { limit };

    // 查询缓存
    if let Some(cached) = get_cached_search(source, keyword, actual_limit).await {
        return Ok(cached);
    }

    // 执行搜索
    let items = match source {
        "kw" => search_kw(keyword, actual_limit).await,
        "kg" => search_kg(keyword, actual_limit).await,
        "tx" => search_tx(keyword, actual_limit).await,
        "wy" => search_wy(keyword, actual_limit).await,
        "mg" => search_mg(keyword, actual_limit).await,
        "qs" => search_qs(keyword, actual_limit).await,
        _ => Err(format!("Unknown LX source: {}", source)).map_err(CoreError::from),
    }?;

    // 写入缓存
    set_cached_search(source, keyword, actual_limit, items.clone()).await;

    Ok(items)
}

/// 清除所有 LX 缓存（URL + 搜索）
#[allow(dead_code, reason = "跨端兼容/保留接口：供宿主薄壳或后续功能使用")] // 桌面端 Tauri command，移动端核心以下层函数复用
pub async fn clear_lx_all_cache() -> Result<(), CoreError> {
    clear_lx_search_cache().await;
    let _ = crate::music::url_resolver::clear_lx_url_cache().await;
    Ok(())
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;

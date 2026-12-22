//! 在线音频头预取缓存（桌面 / 移动端共用）。
//!
//! 统一缓存 Range 前缀字节、请求头与播放前探测，供代理伺服与播放器跳过
//! 首段重复请求。桌面端注入系统代理阻塞客户端，移动端通过 FRB 调用。

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub struct HeadEntry {
    pub bytes: Arc<Vec<u8>>,
    pub range_ok: bool,
    pub total_length: u64,
    pub content_type: Option<String>,
    pub stored_at: Instant,
    pub stored_at_ms: u64,
}

/// FRB/跨端传输用条目快照。
#[derive(Clone, Debug)]
pub struct HeadEntryDto {
    pub bytes: Vec<u8>,
    pub range_ok: bool,
    pub total_length: u64,
    pub content_type: Option<String>,
    pub stored_at_ms: u64,
}

const MAX_ENTRIES: usize = 12;
const MAX_TOTAL_BYTES: usize = 24 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(15 * 60);
const MAX_READ_GUARD: u64 = 8 * 1024 * 1024;

fn heads() -> &'static Mutex<HashMap<String, HeadEntry>> {
    static HEADS: OnceLock<Mutex<HashMap<String, HeadEntry>>> = OnceLock::new();
    HEADS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn inflight() -> &'static Mutex<HashMap<String, Instant>> {
    static INFLIGHT: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    INFLIGHT.get_or_init(|| Mutex::new(HashMap::new()))
}

fn headers_map() -> &'static Mutex<HashMap<String, HashMap<String, String>>> {
    static HEADERS: OnceLock<Mutex<HashMap<String, HashMap<String, String>>>> = OnceLock::new();
    HEADERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn key_of(url: &str) -> String {
    crate::player::stream_cache::sanitize_stream_url(url)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 记录 URL 对应的上游请求头（去掉 Range，避免与预取范围冲突）。
pub fn register_headers(url: &str, headers: Option<HashMap<String, String>>) {
    let key = key_of(url);
    if key.is_empty() {
        return;
    }
    let Some(headers) = headers else {
        return;
    };
    if headers.is_empty() {
        return;
    }
    let mut cleaned = HashMap::new();
    for (k, v) in headers {
        let name = k.trim();
        let value = v.trim();
        if name.is_empty() || value.is_empty() {
            continue;
        }
        if name.eq_ignore_ascii_case("range") {
            continue;
        }
        cleaned.insert(name.to_string(), value.to_string());
    }
    if cleaned.is_empty() {
        return;
    }
    if let Ok(mut map) = headers_map().lock() {
        map.insert(key, cleaned);
    }
}

pub fn headers_for(url: &str) -> Option<HashMap<String, String>> {
    let key = key_of(url);
    let map = headers_map().lock().ok()?;
    map.get(&key).cloned()
}

pub fn lookup(url: &str) -> Option<HeadEntry> {
    let key = key_of(url);
    let mut map = heads().lock().ok()?;
    let entry = map.get_mut(&key)?;
    if entry.stored_at.elapsed() > TTL {
        map.remove(&key);
        return None;
    }
    Some(entry.clone())
}

pub fn lookup_for_inject(url: &str) -> Option<HeadEntry> {
    let entry = lookup(url)?;
    if !entry.range_ok || entry.bytes.is_empty() {
        return None;
    }
    Some(entry)
}

fn to_dto(entry: HeadEntry) -> HeadEntryDto {
    HeadEntryDto {
        bytes: entry.bytes.as_ref().clone(),
        range_ok: entry.range_ok,
        total_length: entry.total_length,
        content_type: entry.content_type,
        stored_at_ms: entry.stored_at_ms,
    }
}

pub fn lookup_dto(url: &str) -> Option<HeadEntryDto> {
    lookup(url).map(to_dto)
}

pub fn lookup_for_play_dto(url: &str) -> Option<HeadEntryDto> {
    let entry = lookup(url)?;
    if !entry.range_ok || entry.bytes.is_empty() || entry.total_length == 0 {
        return None;
    }
    Some(to_dto(entry))
}

fn evict_locked(map: &mut HashMap<String, HeadEntry>) {
    let mut total: usize = map.values().map(|e| e.bytes.len()).sum();
    while map.len() > MAX_ENTRIES || total > MAX_TOTAL_BYTES {
        let oldest = map
            .iter()
            .min_by_key(|(_, e)| e.stored_at)
            .map(|(k, _)| k.clone());
        match oldest {
            Some(k) => {
                if let Some(e) = map.remove(&k) {
                    total = total.saturating_sub(e.bytes.len());
                }
            }
            None => break,
        }
    }
}

fn store_entry(key: String, entry: HeadEntry) {
    if let Ok(mut map) = heads().lock() {
        map.insert(key, entry);
        evict_locked(&mut map);
    }
}

fn begin_inflight(key: &str) -> bool {
    let mut inflight = match inflight().lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    inflight.retain(|_, t| t.elapsed() < Duration::from_secs(60));
    if inflight.contains_key(key) {
        return false;
    }
    inflight.insert(key.to_string(), Instant::now());
    true
}

fn end_inflight(key: &str) {
    if let Ok(mut inflight) = inflight().lock() {
        inflight.remove(key);
    }
}

pub fn clear() {
    if let Ok(mut map) = heads().lock() {
        map.clear();
    }
    if let Ok(mut map) = headers_map().lock() {
        map.clear();
    }
    if let Ok(mut map) = inflight().lock() {
        map.clear();
    }
}

fn parse_content_range_total(value: &str) -> u64 {
    value
        .rsplit('/')
        .next()
        .and_then(|tail| tail.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

fn filter_request_headers(headers: Option<&HashMap<String, String>>) -> Vec<(String, String)> {
    let Some(headers) = headers else {
        return Vec::new();
    };
    headers
        .iter()
        .filter_map(|(k, v)| {
            let name = k.trim();
            let value = v.trim();
            if name.is_empty() || value.is_empty() {
                return None;
            }
            let lower = name.to_ascii_lowercase();
            if lower == "range" || lower == "host" || lower == "content-length" {
                return None;
            }
            Some((name.to_string(), value.to_string()))
        })
        .collect()
}

fn is_non_audio_content_type(content_type: &str) -> bool {
    content_type.contains("text/html")
        || content_type.contains("application/json")
        || content_type.contains("text/plain")
        || content_type.contains("xml")
}

fn build_blocking_client(
    builder: reqwest::blocking::ClientBuilder,
) -> Result<reqwest::blocking::Client, String> {
    builder
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(10))
        .gzip(true)
        .brotli(true)
        .deflate(true)
        .redirect(crate::security::ssrf::ip_literal_redirect_policy())
        .dns_resolver(crate::security::ssrf::pinned_dns_resolver())
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))
}

fn fetch_head_blocking(
    url: &str,
    headers: Option<&HashMap<String, String>>,
    user_agent: Option<&str>,
    max_bytes: u64,
    builder: reqwest::blocking::ClientBuilder,
) -> Result<HeadEntry, String> {
    let max_bytes = max_bytes.clamp(64 * 1024, MAX_READ_GUARD);
    let client = build_blocking_client(builder)?;

    let mut req = client.get(url);
    if let Some(ua) = user_agent {
        req = req.header(reqwest::header::USER_AGENT, ua);
    }
    for (k, v) in filter_request_headers(headers) {
        if let (Ok(name), Ok(val)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(&v),
        ) {
            req = req.header(name, val);
        }
    }
    req = req.header(
        reqwest::header::RANGE,
        format!("bytes=0-{}", max_bytes.saturating_sub(1)),
    );

    let mut resp = req.send().map_err(|e| format!("片头请求失败: {e}"))?;
    let status = resp.status();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    if is_non_audio_content_type(&content_type) {
        return Err("片头响应非音频内容".to_string());
    }
    if status == reqwest::StatusCode::PARTIAL_CONTENT {
        let total_length = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .map(parse_content_range_total)
            .unwrap_or(0);
        let mut bytes = Vec::with_capacity(max_bytes as usize);
        resp.take(max_bytes)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.is_empty() {
            return Err("片头为空".to_string());
        }
        return Ok(HeadEntry {
            bytes: Arc::new(bytes),
            range_ok: true,
            total_length,
            content_type: (!content_type.is_empty()).then_some(content_type),
            stored_at: Instant::now(),
            stored_at_ms: now_ms(),
        });
    }
    if status.is_success() {
        let mut bytes = Vec::with_capacity(max_bytes as usize);
        let _ = (&mut resp).take(max_bytes).read_to_end(&mut bytes);
        return Err("服务器不支持 Range，片头缓存放弃".to_string());
    }
    Err(format!("片头请求 HTTP {status}"))
}

/// 启动后台预取（桌面端注入系统代理阻塞客户端 builder）。
pub fn prefetch_with_builder(
    url: &str,
    headers: Option<HashMap<String, String>>,
    max_bytes: u64,
    user_agent: Option<&str>,
    builder: reqwest::blocking::ClientBuilder,
) -> bool {
    let key = key_of(url);
    if key.is_empty() || !key.starts_with("http") {
        return false;
    }
    register_headers(&key, headers.clone());
    if lookup(&key).is_some() {
        return false;
    }
    if !begin_inflight(&key) {
        return false;
    }
    let key_clone = key.clone();
    let ua = user_agent.map(|s| s.to_string());
    std::thread::spawn(move || {
        let result = fetch_head_blocking(
            &key_clone,
            headers.as_ref(),
            ua.as_deref(),
            max_bytes,
            builder,
        );
        if let Ok(entry) = result {
            store_entry(key_clone.clone(), entry);
        }
        end_inflight(&key_clone);
    });
    true
}

/// 默认阻塞客户端预取（桌面端兼容入口）。
pub fn prefetch(url: &str, headers: Option<HashMap<String, String>>, max_bytes: u64) -> bool {
    prefetch_with_builder(
        url,
        headers,
        max_bytes,
        None,
        reqwest::blocking::Client::builder(),
    )
}

async fn fetch_head_async(
    url: &str,
    headers: Option<&HashMap<String, String>>,
    max_bytes: u64,
) -> Result<HeadEntry, String> {
    let max_bytes = max_bytes.clamp(64 * 1024, MAX_READ_GUARD);
    let client = crate::security::ssrf::outbound_client_builder(true)
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(10))
        .gzip(true)
        .brotli(true)
        .deflate(true)
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;

    let mut req = client.get(url);
    for (k, v) in filter_request_headers(headers) {
        if let (Ok(name), Ok(val)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(&v),
        ) {
            req = req.header(name, val);
        }
    }
    req = req.header(
        reqwest::header::RANGE,
        format!("bytes=0-{}", max_bytes.saturating_sub(1)),
    );
    let mut resp = req.send().await.map_err(|e| format!("片头请求失败: {e}"))?;
    let status = resp.status();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    if is_non_audio_content_type(&content_type) {
        return Err("片头响应非音频内容".to_string());
    }
    if status == reqwest::StatusCode::PARTIAL_CONTENT {
        let total_length = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .map(parse_content_range_total)
            .unwrap_or(0);
        let mut bytes = Vec::new();
        while bytes.len() < max_bytes as usize {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    let remain = max_bytes as usize - bytes.len();
                    bytes.extend_from_slice(&chunk[..chunk.len().min(remain)]);
                }
                Ok(None) => break,
                Err(e) => return Err(format!("读取片头失败: {e}")),
            }
        }
        if bytes.is_empty() {
            return Err("片头为空".to_string());
        }
        return Ok(HeadEntry {
            bytes: Arc::new(bytes),
            range_ok: true,
            total_length,
            content_type: (!content_type.is_empty()).then_some(content_type),
            stored_at: Instant::now(),
            stored_at_ms: now_ms(),
        });
    }
    if status.is_success() {
        return Err("服务器不支持 Range，片头缓存放弃".to_string());
    }
    Err(format!("片头请求 HTTP {status}"))
}

/// 移动端异步预取入口（FRB 调用）。
pub async fn prefetch_async(
    url: String,
    headers: Option<HashMap<String, String>>,
    max_bytes: u64,
) -> bool {
    let key = key_of(&url);
    if key.is_empty() || !key.starts_with("http") {
        return false;
    }
    register_headers(&key, headers.clone());
    if lookup(&key).is_some() {
        return false;
    }
    if !begin_inflight(&key) {
        return false;
    }
    let result = fetch_head_async(&key, headers.as_ref(), max_bytes).await;
    if let Ok(entry) = result {
        store_entry(key.clone(), entry);
        end_inflight(&key);
        true
    } else {
        end_inflight(&key);
        false
    }
}

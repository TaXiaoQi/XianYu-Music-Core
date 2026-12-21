use crate::error::CoreError;
// 歌单导入酷狗平台实现：自前端 playlistImportKg.ts 移植（内置主链路）。

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::{json, Value};

use super::common::{
    decode_name, format_play_time, http_fetch_json, percent_encode_component, PlaylistImportResult,
    PlaylistInfo, PlaylistSong,
};

// ==================== 懒编译正则（对齐 TS 模块级字面量） ====================

/// 定义 `fn 名字() -> &'static Regex` 形式的懒编译正则访问器
macro_rules! lazy_re {
    ($getter:ident, $pattern:literal) => {
        fn $getter() -> &'static Regex {
            static RE: OnceLock<Regex> = OnceLock::new();
            RE.get_or_init(|| Regex::new($pattern).expect("内置静态正则必须可编译"))
        }
    };
}

// kgGcidRegex / kgRegex1 / kgRegex2（playlistImportBase.ts 随迁）
lazy_re!(kg_gcid_re, r"gcid_(\w+)");
lazy_re!(kg_regex1_re, r"/(\d+)\.html(?:\?.*|&.*$|#.*$|$)");
lazy_re!(kg_regex2_re, r"/special/(?:single/)?(\d+)");
lazy_re!(kg_query_chars_re, r"[?&:/]");
lazy_re!(kg_pure_numeric_re, r"^\d+$");
lazy_re!(kg_numeric_1_32_re, r"^\d{1,32}$");
// global_collection_id=(\w+)（主流程分发）
lazy_re!(kg_global_collection_re, r"global_collection_id=(\w+)");
// v9 页面 global.data = [...] 与 global = {...} 提取（(?s) 跨行，对齐 [\s\S]）
lazy_re!(kg_global_data_re, r"(?s)global\.data\s*=\s*(\[.+]);");
lazy_re!(
    kg_list_info_re,
    r#"(?s)global\s*=\s*\{.+?name:\s*"(.+?)".+?pic:\s*"(.+?)".+?};"#
);
// 分享链接 gcid 提取（resolveKgShareUrl 依次匹配）
lazy_re!(
    kg_share_gcol_re,
    r#"global_collection_id["']?\s*[:=]\s*["']?(\w+)"#
);
lazy_re!(kg_encode_gic_quoted_re, r#""encode_gic"\s*:\s*"(\w+)""#);
lazy_re!(
    kg_encode_src_gid_quoted_re,
    r#""encode_src_gid"\s*:\s*"(\w+)""#
);
lazy_re!(kg_encode_gic_re, r#"encode_gic["']?\s*[:=]\s*["']?(\w+)"#);
lazy_re!(
    kg_encode_src_gid_re,
    r#"encode_src_gid["']?\s*[:=]\s*["']?(\w+)"#
);

// ==================== 常量 ====================

/// v2/album_audio/audio 批量详情接口（enrich 封面 / getKgMusicInfos 共用）
const KG_AUDIO_GATEWAY_URL: &str = "http://gateway.kugou.com/v2/album_audio/audio";
const KG_AUDIO_HEADERS: [(&str, &str); 7] = [
    ("KG-THash", "13a3164"),
    ("KG-RC", "1"),
    ("KG-Fake", "0"),
    ("KG-RF", "00869891"),
    (
        "User-Agent",
        "Android712-AndroidPhone-11451-376-0-FeeCacheUpdate-wifi",
    ),
    ("x-router", "kmr.service.kugou.com"),
    ("Content-Type", "application/json"),
];

// ==================== TS 语义小工具 ====================

/// JS 真值判断：null/false/0/'' 为假，其余（含空数组/空对象）为真
fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// TS `String(v ?? '')`：nullish → ''，其余按 JS String() 语义转字符串
fn ts_string(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(other) => other.to_string(),
    }
}

/// TS `v || ''`：falsy → ''，truthy 值按 String() 语义转字符串
fn truthy_str(v: Option<&Value>) -> String {
    match v {
        Some(x) if js_truthy(x) => ts_string(Some(x)),
        _ => String::new(),
    }
}

/// TS `Number(v)`：数字原样、字符串解析（空/空白串 → 0，非数字 → NaN）、布尔 0/1
fn ts_number(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                0.0
            } else {
                t.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::Null => 0.0,
        _ => f64::NAN,
    }
}

/// TS `a ?? b ?? c ?? -1`：返回第一个非 nullish 的值（全部缺失 → -1）
fn nullish_chain_value(body: &Value, keys: &[&str]) -> Value {
    for k in keys {
        if let Some(v) = body.get(k) {
            if !v.is_null() {
                return v.clone();
            }
        }
    }
    json!(-1)
}

/// TS 严格比较 `!== 0`：仅 JSON 数字 0 视为通过（字符串 "0" 不算）
fn is_strict_zero(v: &Value) -> bool {
    matches!(v, Value::Number(n) if n.as_f64() == Some(0.0))
}

/// TS 模板串插值 `${errCode}`：字符串原样，其余按 JSON 文本
fn js_display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// TS `a || b || c`（truthy 链）：返回第一个 truthy 的 JSON 值
fn first_truthy<'a>(vals: &[Option<&'a Value>]) -> Option<&'a Value> {
    vals.iter()
        .flatten()
        .find(|&x| js_truthy(x))
        .map(|v| v as _)
}

/// TS Date.now()：当前毫秒时间戳
fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

// ==================== 主流程（对齐 getListDetailKg） ====================

/// 酷狗歌单导入入口
pub(super) async fn get_list_detail_kg(raw_id: &str) -> Result<PlaylistImportResult, CoreError> {
    if raw_id.contains("gcid_") {
        return get_kg_list_detail_by_gcid(raw_id).await;
    }
    if raw_id.contains("global_collection_id") {
        if let Some(caps) = kg_global_collection_re().captures(raw_id) {
            if let Some(m) = caps.get(1) {
                if !m.as_str().is_empty() {
                    return get_kg_gcid_detail(m.as_str()).await;
                }
            }
        }
    }
    // 纯数字酷狗码：先 t.kugou.com/command 反查（gcid → gateway 全量，
    // 对齐移动端 kg_sheet_import），反查失败再当 specialid 走 v9 页面
    let trimmed = raw_id.trim();
    if kg_numeric_1_32_re().is_match(trimmed) {
        match get_kg_list_detail_by_code(trimmed).await {
            Ok(Some(by_code)) if !by_code.songs.is_empty() => return Ok(by_code),
            Ok(_) => {}
            Err(e) => log::warn!(
                "[playlist_fetcher] getListDetailKg: command 反查失败: {}",
                e
            ),
        }
    }
    let id = get_kg_list_id(raw_id);
    if id.is_none() && (raw_id.starts_with("http://") || raw_id.starts_with("https://")) {
        if let Some(gcid) = resolve_kg_share_url(raw_id).await {
            return get_kg_user_list_detail2(&gcid).await;
        }
    }
    let Some(id) = id else {
        return Ok(PlaylistImportResult::empty("kg"));
    };

    // v9 歌单页
    let url = format!("https://www2.kugou.kugou.com/yueku/v9/special/single/{id}-5-9999.html");
    let resp = http_fetch_json(&url, "GET", &[], None, None).await?;
    let body = resp.text.as_str();

    let Some(list_caps) = kg_global_data_re().captures(body) else {
        return Ok(PlaylistImportResult::empty("kg"));
    };
    let list_json = list_caps.get(1).map(|m| m.as_str()).unwrap_or("");
    let list_arr: Vec<Value> = match serde_json::from_str(list_json) {
        Ok(v) => v,
        Err(_) => return Ok(PlaylistImportResult::empty("kg")),
    };

    let mut songs: Vec<PlaylistSong> = Vec::new();
    for item in &list_arr {
        if let Some(parsed) = parse_kg_song(item) {
            songs.push(parsed);
        }
    }

    let info = match kg_list_info_re().captures(body) {
        Some(caps) => PlaylistInfo {
            name: decode_name(caps.get(1).map(|m| m.as_str()).unwrap_or("")),
            img: caps.get(2).map(|m| m.as_str()).unwrap_or("").to_string(),
            desc: String::new(),
            author: String::new(),
            play_count: String::new(),
        },
        None => PlaylistInfo::default(),
    };

    let total = songs.len() as i64;
    Ok(PlaylistImportResult {
        source: "kg".to_string(),
        songs,
        total,
        info,
    })
}

// ==================== ID 归一化（对齐 playlistImportBase.getKgListId） ====================

#[path = "kg_fetch.rs"]
mod fetch;
use fetch::*;

#[path = "kg_gateway.rs"]
mod gateway;
use gateway::*;

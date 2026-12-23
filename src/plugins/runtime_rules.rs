//! 插件运行时编排纯规则（Core 单点，`full` feature）。
//!
//! 收口桌面端原先留在 TS 的插件引擎编排规则：用户变量归一/静态提取、
//! LX 响应归一（musicUrl / lyric）、LX 脚本头解析、失败负缓存与鉴权熔断
//! 状态机（now 由调用方注入，便于测试）、Baka 音质/歌词格式纯判定与
//! URL 清洗/适配。各函数语义对齐桌面端原 TS 实现（逐行移植），
//! 不含 IO，命令薄壳在桌面端 `src-tauri`。

use crate::error::CoreError;
use crate::music::quality as core_quality;
use crate::plugins::error_patterns;
use crate::plugins::failure_ledger::{self, FailureClass};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

fn trunc_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn first_non_null<'a>(record: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    for key in keys {
        if let Some(value) = record.get(*key) {
            if !value.is_null() {
                return Some(value);
            }
        }
    }
    None
}

fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

// ==================== 用户变量归一 / 静态提取 ====================

fn normalize_one_user_variable(item: &Value) -> Option<Value> {
    let record = item.as_object()?;
    let name = first_non_null(record, &["key", "name", "id"])
        .map(js_string)
        .unwrap_or_default()
        .trim()
        .to_string();
    if name.is_empty() {
        return None;
    }

    let raw_type = first_non_null(record, &["type", "inputType"])
        .map(js_string)
        .unwrap_or_default()
        .to_lowercase();
    let var_type = if raw_type == "password" {
        "password"
    } else if raw_type == "select" {
        "select"
    } else {
        "text"
    };

    let raw_options: Vec<Value> = record
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| record.get("enums").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    let options: Vec<String> = raw_options
        .iter()
        .map(|option| match option {
            Value::String(s) => s.clone(),
            Value::Object(obj) => first_non_null(obj, &["value", "key", "label", "name"])
                .map(js_string)
                .unwrap_or_default()
                .trim()
                .to_string(),
            other => js_string(other).trim().to_string(),
        })
        .filter(|s| !s.is_empty())
        .collect();

    let mut out = Map::new();
    out.insert("name".to_string(), json!(name));
    let title = match record.get("title") {
        Some(Value::String(s)) => Some(s.clone()),
        _ => match record.get("label") {
            Some(Value::String(s)) => Some(s.clone()),
            _ => match record.get("name") {
                Some(Value::String(s)) if s != &name => Some(s.clone()),
                _ => None,
            },
        },
    };
    if let Some(title) = title {
        out.insert("title".to_string(), json!(title));
    }
    out.insert("type".to_string(), json!(var_type));
    if let Some(default_value) = first_non_null(record, &["defaultValue", "default", "value"]) {
        out.insert("defaultValue".to_string(), json!(js_string(default_value)));
    }
    out.insert("options".to_string(), json!(options));
    let description = record
        .get("description")
        .and_then(Value::as_str)
        .or_else(|| record.get("desc").and_then(Value::as_str))
        .or_else(|| record.get("remark").and_then(Value::as_str));
    if let Some(d) = description {
        out.insert("description".to_string(), json!(d));
    }
    let placeholder = record
        .get("placeholder")
        .and_then(Value::as_str)
        .or_else(|| record.get("hint").and_then(Value::as_str));
    if let Some(p) = placeholder {
        out.insert("placeholder".to_string(), json!(p));
    }
    out.insert(
        "required".to_string(),
        json!(record.get("required").map(js_truthy).unwrap_or(false)),
    );
    Some(Value::Object(out))
}

/// 归一用户变量定义（数组 / 对象映射 / 标量值），对齐 TS `normalizePluginUserVariables`。
pub fn normalize_plugin_user_variables(raw_json: &str) -> Result<String, CoreError> {
    let raw: Value =
        serde_json::from_str(raw_json).map_err(|e| format!("用户变量解析失败: {e}"))?;
    let list: Vec<Value> = match &raw {
        Value::Array(items) => items.clone(),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| {
                let mut item = Map::new();
                item.insert("name".to_string(), json!(key));
                if let Some(obj) = value.as_object() {
                    for (k, v) in obj {
                        item.insert(k.clone(), v.clone());
                    }
                } else {
                    item.insert("defaultValue".to_string(), value.clone());
                }
                Value::Object(item)
            })
            .collect(),
        _ => Vec::new(),
    };

    let normalized: Vec<Value> = list
        .iter()
        .filter_map(normalize_one_user_variable)
        .collect();
    serde_json::to_string(&normalized).map_err(|e| e.to_string().into())
}

fn extract_string_property(source: &str, prop: &str) -> Option<String> {
    let escaped = regex::escape(prop);
    let mut best: Option<(usize, String)> = None;
    for quote in ['\'', '"', '`'] {
        let q = regex::escape(&quote.to_string());
        let pattern = format!(r#"(?:^|[,\s]){escaped}\s*:\s*{q}([\s\S]*?){q}"#);
        let Ok(re) = Regex::new(&pattern) else {
            continue;
        };
        if let Some(caps) = re.captures(source) {
            let Some(m) = caps.get(0) else { continue };
            let value = caps
                .get(1)
                .map(|m| m.as_str().trim().to_string())
                .unwrap_or_default();
            if best.as_ref().is_none_or(|(start, _)| m.start() < *start) {
                best = Some((m.start(), value));
            }
        }
    }
    best.map(|(_, v)| v).filter(|v| !v.is_empty())
}

fn extract_boolean_property(source: &str, prop: &str) -> Option<bool> {
    let escaped = regex::escape(prop);
    let pattern = format!(r#"(?:^|[,\s]){escaped}\s*:\s*(true|false)"#);
    let re = Regex::new(&pattern).ok()?;
    re.captures(source)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str() == "true")
}

fn extract_balanced_array(script: &str, key: &str) -> Option<String> {
    let key_index = script.find(key)?;
    let colon_rel = script[key_index + key.len()..].find(':')?;
    let colon_index = key_index + key.len() + colon_rel;
    let start_rel = script[colon_index + 1..].find('[')?;
    let start = colon_index + 1 + start_rel;

    let mut depth = 0_i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (offset, ch) in script[start..].char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' || ch == '`' {
            quote = Some(ch);
            continue;
        }
        if ch == '[' {
            depth += 1;
        }
        if ch == ']' {
            depth -= 1;
            if depth == 0 {
                let end = start + offset + ch.len_utf8();
                return Some(script[start..end].to_string());
            }
        }
    }
    None
}

/// 从脚本源码静态提取 `userVariables` 数组并归一，对齐 TS
/// `extractPluginUserVariablesFromScript`。
pub fn extract_plugin_user_variables_from_script(script: &str) -> Result<String, CoreError> {
    let Some(array_source) = extract_balanced_array(script, "userVariables") else {
        return Ok("[]".to_string());
    };
    let re = Regex::new(r"\{([\s\S]*?)\}").map_err(|e| e.to_string())?;
    let mut raw: Vec<Value> = Vec::new();
    for caps in re.captures_iter(&array_source) {
        let body = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let mut item = Map::new();
        for prop in [
            "key",
            "name",
            "id",
            "title",
            "label",
            "type",
            "inputType",
            "defaultValue",
            "default",
            "value",
            "description",
            "desc",
            "remark",
            "placeholder",
            "hint",
        ] {
            if let Some(value) = extract_string_property(body, prop) {
                item.insert(prop.to_string(), json!(value));
            }
        }
        if let Some(required) = extract_boolean_property(body, "required") {
            item.insert("required".to_string(), json!(required));
        }
        if item.contains_key("key") || item.contains_key("name") || item.contains_key("id") {
            raw.push(Value::Object(item));
        }
    }
    normalize_plugin_user_variables(&Value::Array(raw).to_string())
}

// ==================== LX 脚本头 / 响应归一 ====================

/// 解析 LX 脚本头部块注释 `@name/@version/@author/@description/@homepage`。
/// 对齐 TS `parseLxScriptInfo`（名称 24 / 版本 36 / 作者 56 / 描述 36 / 主页 1024 字符截断）。
pub fn parse_lx_script_info(script: &str) -> String {
    static RX_HEADER: OnceLock<Regex> = OnceLock::new();
    static RX_LINE: OnceLock<Regex> = OnceLock::new();
    let rx_header =
        RX_HEADER.get_or_init(|| Regex::new(r"(?s)^/\*.*?\*/").expect("static regex must compile"));
    let rx_line = RX_LINE
        .get_or_init(|| Regex::new(r"^\s?\*\s?@(\w+)\s(.+)$").expect("static regex must compile"));

    let mut infos: HashMap<String, String> = HashMap::new();
    if let Some(header) = rx_header.find(script).map(|m| m.as_str()) {
        for line in header.split('\n') {
            let line = line.trim_end_matches('\r');
            let Some(caps) = rx_line.captures(line) else {
                continue;
            };
            let key = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let value = caps
                .get(2)
                .map(|m| m.as_str().trim().to_string())
                .unwrap_or_default();
            infos.insert(key.to_string(), value);
        }
    }
    let get = |key: &str| infos.get(key).map(String::as_str).unwrap_or("");
    json!({
        "name": trunc_chars(get("name"), 24),
        "version": trunc_chars(get("version"), 36),
        "author": trunc_chars(get("author"), 56),
        "description": trunc_chars(get("description"), 36),
        "homepage": trunc_chars(get("homepage"), 1024),
    })
    .to_string()
}

fn extract_url_field(map: &Map<String, Value>) -> Option<Value> {
    for key in ["url", "link", "playUrl"] {
        if let Some(value) = map.get(key) {
            if !value.is_null() {
                return Some(value.clone());
            }
        }
    }
    None
}

fn normalize_music_url_value(response: &Value) -> Option<String> {
    let mut music_url: Value = match response {
        Value::Object(map) => extract_url_field(map).unwrap_or(Value::String(String::new())),
        Value::String(s) => {
            let mut current = Value::String(s.clone());
            if s.trim_start().starts_with('{') {
                if let Ok(Value::Object(inner)) = serde_json::from_str::<Value>(s) {
                    if let Some(extracted) = extract_url_field(&inner) {
                        if js_truthy(&extracted) {
                            current = extracted;
                        }
                    }
                }
            }
            current
        }
        _ => return None,
    };
    if let Value::String(s) = &music_url {
        if s.trim_start().starts_with('{') {
            if let Ok(Value::Object(inner)) = serde_json::from_str::<Value>(s) {
                if let Some(extracted) = extract_url_field(&inner) {
                    if js_truthy(&extracted) {
                        music_url = extracted;
                    }
                }
            }
        }
    }
    let Value::String(raw) = music_url else {
        return None;
    };
    let cleaned = raw.trim().trim_start_matches('`').trim_end_matches('`');
    if cleaned.is_empty()
        || utf16_len(cleaned) > 2048
        || !(cleaned.starts_with("http:") || cleaned.starts_with("https:"))
    {
        return None;
    }
    Some(cleaned.to_string())
}

/// 归一 LX 插件 `musicUrl` 返回值（对象/字符串/JSON 字符串），非法返回 None。
pub fn normalize_lx_music_url(response_json: &str) -> Option<String> {
    let response: Value = serde_json::from_str(response_json).ok()?;
    normalize_music_url_value(&response)
}

fn pick_string(record: &Map<String, Value>, keys: &[&str]) -> String {
    for key in keys {
        if let Some(s) = record.get(*key).and_then(Value::as_str) {
            if !s.is_empty() {
                return s.to_string();
            }
        }
    }
    String::new()
}

/// 归一 LX 插件歌词响应（主歌词/译文/罗马音/逐字等字段），字段缺失或超 51200
/// 返回错误（与 TS `normalizeLxLyricResponse` 一致）。
pub fn normalize_lx_lyric_response(response_json: &str) -> Result<String, CoreError> {
    let response: Value =
        serde_json::from_str(response_json).map_err(|e| format!("歌词响应解析失败: {e}"))?;
    let Some(record) = response.as_object() else {
        return Err(CoreError::from(
            "lyric response is not an object".to_string(),
        ));
    };

    let lyric = pick_string(record, &["lyric", "rawLrc", "lrc"]);
    let tlyric = pick_string(record, &["tlyric", "translation", "translateLyric"]);
    let rlyric = pick_string(record, &["rlyric", "romanization"]);
    let lxlyric = pick_string(record, &["lxlyric"]);
    let yrc = pick_string(record, &["yrc"]);
    let qrc = pick_string(record, &["qrc"]);
    let eslrc = pick_string(record, &["eslrc", "enhancedLrc", "enh_lrc"]);

    if lyric.is_empty()
        && lxlyric.is_empty()
        && yrc.is_empty()
        && qrc.is_empty()
        && eslrc.is_empty()
    {
        return Err(CoreError::from(format!(
            "lyric response missing or empty: {}",
            trunc_chars(response_json, 100)
        )));
    }
    if [&lyric, &lxlyric, &yrc, &qrc, &eslrc]
        .iter()
        .any(|value| utf16_len(value) > 51200)
    {
        return Err(CoreError::from("lyric response too large".to_string()));
    }
    let limited = |value: String| -> Option<String> {
        if utf16_len(&value) < 51200 {
            Some(value)
        } else {
            None
        }
    };
    let out = json!({
        "lyric": lyric,
        "tlyric": limited(tlyric),
        "rlyric": limited(rlyric),
        "lxlyric": limited(lxlyric),
        "yrc": limited(yrc),
        "qrc": limited(qrc),
        "eslrc": limited(eslrc),
    });
    serde_json::to_string(&out).map_err(|e| e.to_string().into())
}

// ==================== 错误判定 / 音质解析 ====================

/// 动作不支持（`action not support` / `not support`）。
pub fn is_action_not_supported(message: &str) -> bool {
    static RX: OnceLock<Regex> = OnceLock::new();
    let re = RX.get_or_init(|| {
        Regex::new(r"(?i)action\s+not\s+support|not\s+support").expect("static regex must compile")
    });
    re.is_match(message)
}

/// 音质不支持报错（Core error_patterns 单点）。
pub fn is_unsupported_quality_error(message: &str) -> bool {
    error_patterns::is_unsupported_quality(message)
}

/// Baka 源级致命错误（鉴权失效关键词并集，Core error_patterns 单点）。
pub fn is_fatal_media_source_error(message: &str) -> bool {
    error_patterns::is_auth_failure(message)
}

/// 音质键归一（Core 梯子 + 桌面 `spatial` 兼容）。
fn normalize_quality_ext(raw: &str) -> Option<String> {
    if raw.trim().eq_ignore_ascii_case("spatial") {
        return Some("spatial".to_string());
    }
    core_quality::normalize_quality_key(raw).map(|q| q.to_string())
}

/// 归一声明支持的音质列表（去重保序；非数组/无有效档位返回 JSON null）。
pub fn normalize_supported_qualities(raw_json: &str) -> Result<String, CoreError> {
    let raw: Value =
        serde_json::from_str(raw_json).map_err(|e| format!("supported qualities 解析失败: {e}"))?;
    let Some(items) = raw.as_array() else {
        return Ok("null".to_string());
    };
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if let Some(raw_q) = item.as_str() {
            if let Some(q) = normalize_quality_ext(raw_q) {
                if !out.contains(&q) {
                    out.push(q);
                }
            }
        }
    }
    if out.is_empty() {
        Ok("null".to_string())
    } else {
        serde_json::to_string(&out).map_err(|e| e.to_string().into())
    }
}

const QUALITY_KEYS_DESC: [&str; 15] = [
    "master",
    "atmos_pro",
    "atmos_plus",
    "spatial",
    "atmos",
    "dts",
    "dolby",
    "vinyl",
    "hires",
    "flac24bit",
    "flac",
    "320k",
    "192k",
    "128k",
    "mgg",
];

const LEGACY_QUALITY_ALIASES: [(&str, &str); 6] = [
    ("standard", "128k"),
    ("low", "128k"),
    ("high", "320k"),
    ("exhigh", "320k"),
    ("super", "flac"),
    ("lossless", "flac"),
];

/// 从「仅支持 320k」这类报错中解析插件自报唯一支持档位（空串 = 未解析）。
pub fn extract_only_supported_quality(err_msg: &str) -> String {
    static RX_INTENT: OnceLock<Regex> = OnceLock::new();
    static RX_BITRATE: OnceLock<Regex> = OnceLock::new();
    let intent = RX_INTENT.get_or_init(|| {
        Regex::new(r"(?i)(仅支持|只支持|只可使用|only\s+supports?|support\s+only|supports?\s+only)")
            .expect("static regex must compile")
    });
    let bitrate = RX_BITRATE.get_or_init(|| {
        Regex::new(r"(?:^|[^\d])(\d{2,4})\s*k(?:bps)?(?:$|[^\d])")
            .expect("static regex must compile")
    });
    if !intent.is_match(err_msg) {
        return String::new();
    }
    let text = err_msg.to_lowercase();
    for quality in QUALITY_KEYS_DESC {
        if text.contains(quality) {
            return quality.to_string();
        }
    }
    for (alias, quality) in LEGACY_QUALITY_ALIASES {
        if text.contains(alias) {
            return quality.to_string();
        }
    }
    if let Some(caps) = bitrate.captures(&text) {
        if let Some(m) = caps.get(1) {
            let raw = format!("{}k", m.as_str());
            if let Some(q) = normalize_quality_ext(&raw) {
                return q;
            }
        }
    }
    String::new()
}

/// 从媒体 URL 查询参数推断实际音质（`quality/level/br/bitrate/rate`，兼容旧别名）。
pub fn infer_actual_quality_from_media_url(url: &str, fallback: Option<&str>) -> String {
    static LEGACY: [(&str, &str); 6] = [
        ("low", "128k"),
        ("standard", "128k"),
        ("high", "320k"),
        ("exhigh", "320k"),
        ("super", "flac"),
        ("lossless", "flac"),
    ];
    if let Ok(parsed) = reqwest::Url::parse(url) {
        let pairs: Vec<(String, String)> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        for key in ["quality", "level", "br", "bitrate", "rate"] {
            let Some((_, raw)) = pairs
                .iter()
                .find(|(k, _)| k == key)
                .filter(|(_, v)| !v.is_empty())
            else {
                continue;
            };
            let cleaned = raw.trim().trim_end_matches(|c: char| {
                matches!(c, ',' | '`' | '\'' | '"') || c.is_whitespace()
            });
            if let Some(q) = normalize_quality_ext(cleaned) {
                return q;
            }
            let lower = cleaned.to_lowercase();
            if let Some((_, quality)) = LEGACY.iter().find(|(alias, _)| *alias == lower) {
                return (*quality).to_string();
            }
        }
    }
    fallback.unwrap_or("").to_string()
}

/// 插件返回结果里的 `quality` 字段优先，否则从 URL 推断。
pub fn infer_actual_quality_from_plugin_result(
    result_json: &str,
    url: &str,
    fallback: Option<&str>,
) -> String {
    if let Ok(Value::Object(record)) = serde_json::from_str::<Value>(result_json) {
        if let Some(raw_quality) = record.get("quality").and_then(Value::as_str) {
            if let Some(q) = normalize_quality_ext(raw_quality) {
                return q;
            }
        }
    }
    infer_actual_quality_from_media_url(url, fallback)
}

// ==================== 歌词格式 / URL 清洗 / Baka 媒体适配 ====================

/// 歌词文本格式嗅探（ttml/yrc/qrc/eslrc/krc/lrc-a2/lyl/lys/lqe/lrc/plain）。
pub fn detect_lyric_format(content: &str) -> String {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return "plain".to_string();
    }
    if trimmed.starts_with("<?xml") || trimmed.starts_with("<tt") || trimmed.contains("<tt ") {
        return "ttml".to_string();
    }
    if trimmed.starts_with('{') && trimmed.contains("\"content\"") {
        if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
            let truthy_len = |value: Option<&Value>| -> bool {
                match value {
                    Some(Value::String(s)) => !s.is_empty(),
                    Some(Value::Array(a)) => !a.is_empty(),
                    Some(Value::Object(o)) => !o.is_empty(),
                    _ => false,
                }
            };
            if truthy_len(parsed.get("lyric")) || truthy_len(parsed.get("content")) {
                return "yrc".to_string();
            }
        }
    }
    let re = |pattern: &str| Regex::new(pattern).expect("static regex must compile");
    if re(r"^\[(?:ti|ar|al|by|offset):").is_match(trimmed) && re(r"\[\d+,\d+\]").is_match(trimmed) {
        return "qrc".to_string();
    }
    if re(r"\[\d+:\d+\.\d+\]<\d+:\d+\.\d+>").is_match(trimmed) {
        return "eslrc".to_string();
    }
    if re(r"(?m)^\[\d+,\d+\].*\(-?\d+,-?\d+(?:,-?\d+)?\)").is_match(trimmed) {
        return "krc".to_string();
    }
    if trimmed.contains("[ti:") && trimmed.contains("[al:") {
        return "lrc-a2".to_string();
    }
    if re(r"<\d+>").is_match(trimmed) && re(r"\[\d+:\d+\.\d+\]").is_match(trimmed) {
        return "lyl".to_string();
    }
    if re(r#"(?m)^\{.*"startTime".*"endTime".*\}"#).is_match(trimmed) {
        return "lys".to_string();
    }
    if trimmed.starts_with("[lqe:") || trimmed.contains("[lqe:") {
        return "lqe".to_string();
    }
    if re(r"\[\d+:\d+\.\d+\]").is_match(trimmed) || re(r"\[\d+:\d+\]").is_match(trimmed) {
        return "lrc".to_string();
    }
    "plain".to_string()
}

fn kugou_url_char_allowed(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '/' | ':' | '?' | '&' | '=' | '_' | '-' | '.' | '~' | '#' | '+' | '%' | '@'
        )
}

/// 清洗酷狗插件返回的夹杂文本/引号的 URL（截取首个 http(s):// 至合法尾部）。
pub fn clean_kugou_plugin_url(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let https_idx = raw.find("https://");
    let http_idx = raw.find("http://");
    let start = match (https_idx, http_idx) {
        (Some(h), Some(p)) => {
            if h <= p {
                h
            } else {
                p
            }
        }
        (Some(h), None) => h,
        (None, Some(p)) => p,
        (None, None) => return String::new(),
    };
    let mut url = raw[start..].to_string();
    while let Some(last) = url.chars().last() {
        if kugou_url_char_allowed(last) {
            break;
        }
        url.pop();
    }
    url
}

/// 酷狗代理接口 URL 判定（haitangw / `/kgqq/` / `kg.php` 且带参数或 .php）。
pub fn is_likely_kugou_proxy_api_url(url_like: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url_like) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or("").to_lowercase();
    let path = parsed.path().to_lowercase();
    let has_level = parsed
        .query_pairs()
        .any(|(k, _)| k == "type" || k == "level");
    (host.contains("haitangw.cc") || path.contains("/kgqq/") || path.ends_with("/kg.php"))
        && (path.ends_with(".php") || has_level)
}

fn read_quality_hash(media_item: &Map<String, Value>, quality_key: &str) -> String {
    if let Some(hash) = media_item
        .get("qualities")
        .and_then(Value::as_object)
        .and_then(|q| q.get(quality_key))
        .and_then(Value::as_object)
        .and_then(|entry| entry.get("hash"))
        .and_then(Value::as_str)
    {
        if !hash.trim().is_empty() {
            return hash.trim().to_string();
        }
    }
    let pick = |fields: &[&str]| -> String {
        for field in fields {
            if let Some(s) = media_item.get(*field).and_then(Value::as_str) {
                if !s.trim().is_empty() {
                    return s.trim().to_string();
                }
            }
        }
        String::new()
    };
    match quality_key {
        "320k" => pick(&["320hash"]),
        "flac" => pick(&["sqhash", "SQFileHash"]),
        "flac24bit" | "hires" | "master" | "vinyl" | "dolby" | "dts" | "atmos" | "atmos_plus"
        | "atmos_pro" => pick(&["ResFileHash", "origin_hash", "sqhash", "SQFileHash"]),
        _ => String::new(),
    }
}

/// 按选中档位改写酷狗媒体条目 hash 字段（对齐 TS `adaptKugouMediaItemForQuality`）。
pub fn adapt_kugou_media_item_for_quality(
    media_item_json: &str,
    quality_key: &str,
) -> Result<String, CoreError> {
    let value: Value =
        serde_json::from_str(media_item_json).map_err(|e| format!("mediaItem 解析失败: {e}"))?;
    let Some(record) = value.as_object() else {
        return Ok(media_item_json.to_string());
    };
    let selected = read_quality_hash(record, quality_key);
    if selected.is_empty() {
        return serde_json::to_string(&value).map_err(|e| e.to_string().into());
    }
    let mut adapted = record.clone();
    if matches!(quality_key, "128k" | "192k" | "mgg") {
        adapted.insert("id".to_string(), json!(selected));
        adapted.insert("hash".to_string(), json!(selected));
        adapted.remove("sqhash");
        adapted.remove("ResFileHash");
        return serde_json::to_string(&adapted).map_err(|e| e.to_string().into());
    }
    if quality_key == "320k" {
        adapted.insert("id".to_string(), json!(selected));
        adapted.insert("hash".to_string(), json!(selected));
        adapted.insert("320hash".to_string(), json!(selected));
        adapted.remove("sqhash");
        adapted.remove("ResFileHash");
        return serde_json::to_string(&adapted).map_err(|e| e.to_string().into());
    }
    adapted.insert("id".to_string(), json!(selected));
    adapted.insert("hash".to_string(), json!(selected));
    if quality_key == "flac" {
        adapted.insert("sqhash".to_string(), json!(selected));
    } else {
        adapted.insert("ResFileHash".to_string(), json!(selected));
        adapted.insert("sqhash".to_string(), json!(selected));
    }
    serde_json::to_string(&adapted).map_err(|e| e.to_string().into())
}

fn normalize_baka_source_text(text: &str) -> bool {
    // is_kugou_like 判定在 Core music::media_platform（baka_source_text_flags 命令同源）
    crate::music::media_platform::is_kugou_like_text(text)
}

/// Baka 媒体条目按音质适配（酷狗系才改写 hash，其余原样返回）。
/// `source_text` 为 `source.name source.id mediaItem.platform mediaItem.source` 拼接。
pub fn adapt_baka_media_item_for_quality(
    source_text: &str,
    media_item_json: &str,
    quality_key: &str,
) -> Result<String, CoreError> {
    if normalize_baka_source_text(&source_text.to_lowercase()) {
        adapt_kugou_media_item_for_quality(media_item_json, quality_key)
    } else {
        serde_json::from_str::<Value>(media_item_json)
            .map_err(|e| CoreError::from(format!("mediaItem 解析失败: {e}")))?;
        Ok(media_item_json.to_string())
    }
}

// ==================== 运行时状态机：鉴权熔断 / LX 失败负缓存 ====================

/// 鉴权失败记账结果（TS `markAuthFailure` 只用 streak/until 打日志）。
#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuthFailureOutcome {
    pub streak: u32,
    pub banned_until_ms: Option<u64>,
}

/// 运行时策略状态（进程内，`now_ms` 由调用方注入）：桌面沙箱鉴权熔断与
/// LX 音乐直链确定性/能力型失败负缓存。与 Core failure_ledger 同口径。
#[derive(Default)]
pub struct RuntimePolicyState {
    auth_streak: HashMap<String, u32>,
    auth_banned_until: HashMap<String, u64>,
    lx_deterministic_until: HashMap<String, u64>,
    lx_capability_until: HashMap<String, u64>,
}

impl RuntimePolicyState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前鉴权熔断截止时间（过期即清并重置连续计数）。
    pub fn auth_banned_until(&mut self, plugin_id: &str, now_ms: u64) -> Option<u64> {
        let until = self.auth_banned_until.get(plugin_id).copied()?;
        if now_ms > until {
            self.auth_banned_until.remove(plugin_id);
            self.auth_streak.insert(plugin_id.to_string(), 0);
            None
        } else {
            Some(until)
        }
    }

    pub fn auth_should_skip(&mut self, plugin_id: &str, now_ms: u64) -> bool {
        self.auth_banned_until(plugin_id, now_ms).is_some()
    }

    /// 记一次鉴权失败（仅 Auth 类）。能力型报错忽略；熔断窗口内不刷新截止时间。
    pub fn auth_record_failure(
        &mut self,
        plugin_id: &str,
        message: &str,
        now_ms: u64,
    ) -> Option<AuthFailureOutcome> {
        if error_patterns::is_capability(message) {
            return None;
        }
        if self.auth_should_skip(plugin_id, now_ms) {
            return None;
        }
        let streak = self.auth_streak.get(plugin_id).copied().unwrap_or(0) + 1;
        self.auth_streak.insert(plugin_id.to_string(), streak);
        let banned_until = if streak >= failure_ledger::AUTH_BAN_THRESHOLD {
            let ttl_secs = failure_ledger::ban_ttl(FailureClass::Auth, streak);
            let until = now_ms + ttl_secs * 1000;
            self.auth_banned_until.insert(plugin_id.to_string(), until);
            Some(until)
        } else {
            None
        };
        Some(AuthFailureOutcome {
            streak,
            banned_until_ms: banned_until,
        })
    }

    /// 请求成功：连续失败计数归零（既有熔断截止时间保留至到期，对齐 TS）。
    pub fn auth_record_success(&mut self, plugin_id: &str) {
        self.auth_streak.insert(plugin_id.to_string(), 0);
    }

    fn lx_deterministic_banned(&mut self, plugin_id: &str, now_ms: u64) -> bool {
        let Some(until) = self.lx_deterministic_until.get(plugin_id).copied() else {
            return false;
        };
        if now_ms > until {
            self.lx_deterministic_until.remove(plugin_id);
            false
        } else {
            true
        }
    }

    fn lx_capability_banned(
        &mut self,
        plugin_id: &str,
        platform: &str,
        quality: &str,
        now_ms: u64,
    ) -> bool {
        self.lx_capability_until.retain(|_, until| now_ms <= *until);
        let platform_key = format!("{plugin_id}|{platform}");
        if self.lx_capability_until.contains_key(&platform_key) {
            return true;
        }
        if !quality.is_empty() {
            let quality_key = format!("{plugin_id}|{platform}|{quality}");
            if self.lx_capability_until.contains_key(&quality_key) {
                return true;
            }
        }
        false
    }

    /// musicUrl 前置短路：确定性或能力型负缓存窗口内跳过该插件/平台/档位。
    pub fn lx_negative_should_skip(
        &mut self,
        plugin_id: &str,
        platform: &str,
        quality: &str,
        now_ms: u64,
    ) -> bool {
        self.lx_deterministic_banned(plugin_id, now_ms)
            || self.lx_capability_banned(plugin_id, platform, quality, now_ms)
    }

    /// 记录一次 musicUrl 失败：命中确定性/能力型特征才写入 60s 负缓存。
    /// 返回是否写入（确定性或能力型任一命中）。
    pub fn lx_negative_record_failure(
        &mut self,
        plugin_id: &str,
        platform: &str,
        quality: &str,
        message: &str,
        now_ms: u64,
    ) -> bool {
        let mut recorded = false;
        if error_patterns::is_deterministic_failure(message)
            && !self.lx_deterministic_banned(plugin_id, now_ms)
        {
            let until = now_ms + failure_ledger::DETERMINISTIC_BAN_TTL_SECS * 1000;
            self.lx_deterministic_until
                .insert(plugin_id.to_string(), until);
            recorded = true;
        }
        if !platform.is_empty() {
            let key = if error_patterns::is_platform_banned(message) {
                format!("{plugin_id}|{platform}")
            } else if !quality.is_empty()
                && (error_patterns::is_unsupported_quality(message)
                    || message.to_lowercase().contains("无此音质"))
            {
                format!("{plugin_id}|{platform}|{quality}")
            } else {
                String::new()
            };
            if !key.is_empty() && !self.lx_capability_until.contains_key(&key) {
                let until = now_ms + failure_ledger::CAPABILITY_BAN_TTL_SECS * 1000;
                self.lx_capability_until.insert(key, until);
                recorded = true;
            }
        }
        recorded
    }

    /// 请求成功：仅解除插件级确定性失败冷却（能力型按平台/档位保留至到期）。
    pub fn lx_negative_clear(&mut self, plugin_id: &str) {
        self.lx_deterministic_until.remove(plugin_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_user_variables_shapes() {
        let raw = json!([
            { "key": "token", "type": "password", "default": "abc", "required": 1 },
            { "name": "选择", "type": "select", "options": ["a", { "value": "b" }], "label": "标签" },
            "skip",
            { "id": "" }
        ]);
        let out: Value =
            serde_json::from_str(&normalize_plugin_user_variables(&raw.to_string()).unwrap())
                .unwrap();
        let arr = out.as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["name"], "token");
        assert_eq!(arr[0]["type"], "password");
        assert_eq!(arr[0]["defaultValue"], "abc");
        assert_eq!(arr[0]["required"], true);
        assert_eq!(arr[1]["name"], "选择");
        assert_eq!(arr[1]["title"], "标签");
        assert_eq!(arr[1]["options"], json!(["a", "b"]));
        // 对象映射：标量值作为 defaultValue，对象值展开
        let obj = json!({ "apiKey": "k", "mode": { "type": "select", "options": ["x"] } });
        let out2: Value =
            serde_json::from_str(&normalize_plugin_user_variables(&obj.to_string()).unwrap())
                .unwrap();
        assert_eq!(out2[0]["name"], "apiKey");
        assert_eq!(out2[0]["defaultValue"], "k");
        assert_eq!(out2[1]["name"], "mode");
        assert_eq!(out2[1]["type"], "select");
    }

    #[test]
    fn extract_user_variables_from_script_bolts_and_nested() {
        let script = r#"const plugin = {
          platform: 'x',
          userVariables: [
            { key: 'cookie', title: 'Cookie', type: 'text', required: true },
            { name: "token", description: "密钥", hint: "输入", defaultValue: `a,b` },
          ],
          extra: [1, 2]
        };"#;
        let out: Value =
            serde_json::from_str(&extract_plugin_user_variables_from_script(script).unwrap())
                .unwrap();
        let arr = out.as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["name"], "cookie");
        assert_eq!(arr[0]["title"], "Cookie");
        assert_eq!(arr[0]["required"], true);
        assert_eq!(arr[1]["name"], "token");
        assert_eq!(arr[1]["description"], "密钥");
        assert_eq!(arr[1]["placeholder"], "输入");
        assert_eq!(arr[1]["defaultValue"], "a,b");
        // 无 userVariables 返回空数组
        assert_eq!(
            extract_plugin_user_variables_from_script("const x = 1;").unwrap(),
            "[]"
        );
    }

    #[test]
    fn parse_lx_script_info_fields_and_truncation() {
        let script = "/*\n * @name 测试音源\n * @version 1.2.3\n * @author 张三\n * @description 一个很长的描述\n * @homepage https://example.com/plugin.js\n */\nlx.on('request', fn);";
        let info: Value = serde_json::from_str(&parse_lx_script_info(script)).unwrap();
        assert_eq!(info["name"], "测试音源");
        assert_eq!(info["version"], "1.2.3");
        assert_eq!(info["author"], "张三");
        assert_eq!(info["description"], "一个很长的描述");
        assert_eq!(info["homepage"], "https://example.com/plugin.js");
        let long = format!("/*\n * @name {}\n */", "a".repeat(40));
        let info2: Value = serde_json::from_str(&parse_lx_script_info(&long)).unwrap();
        assert_eq!(info2["name"].as_str().unwrap().len(), 24);
        let empty: Value = serde_json::from_str(&parse_lx_script_info("// @name x")).unwrap();
        assert_eq!(empty["name"], "");
    }

    #[test]
    fn normalize_lx_music_url_variants() {
        assert_eq!(
            normalize_lx_music_url(r#"{"url":" https://a.example/x.mp3 "}"#),
            Some("https://a.example/x.mp3".to_string())
        );
        assert_eq!(
            normalize_lx_music_url(r#"{"link":"http://b.example/y"}"#),
            Some("http://b.example/y".to_string())
        );
        assert_eq!(
            normalize_lx_music_url(r#""{\"playUrl\":\"https://c.example/z\"}""#),
            Some("https://c.example/z".to_string())
        );
        assert_eq!(
            normalize_lx_music_url(r#""`https://d.example/w`""#),
            Some("https://d.example/w".to_string())
        );
        assert_eq!(normalize_lx_music_url(r#"{"url":""}"#), None);
        assert_eq!(normalize_lx_music_url(r#"{"url":"ftp://x"}"#), None);
        assert_eq!(normalize_lx_music_url("null"), None);
    }

    #[test]
    fn normalize_lx_lyric_response_fields_and_limits() {
        let response = json!({
            "rawLrc": "[00:01.00]hello",
            "translation": "译文",
            "romanization": "rom",
            "lxlyric": "[00:01.00]逐字",
            "enh_lrc": "es",
        });
        let out: Value =
            serde_json::from_str(&normalize_lx_lyric_response(&response.to_string()).unwrap())
                .unwrap();
        assert_eq!(out["lyric"], "[00:01.00]hello");
        assert_eq!(out["tlyric"], "译文");
        assert_eq!(out["rlyric"], "rom");
        assert_eq!(out["lxlyric"], "[00:01.00]逐字");
        assert_eq!(out["eslrc"], "es");
        assert_eq!(out["yrc"], "");
        // 缺字段报错
        assert!(normalize_lx_lyric_response(r#"{"foo":1}"#).is_err());
        // 非法对象报错
        assert!(normalize_lx_lyric_response("[]").is_err());
        // 超限报错
        let huge = json!({ "lyric": "a".repeat(51201) });
        assert!(normalize_lx_lyric_response(&huge.to_string()).is_err());
        // 译文超限截空不报错
        let huge_t = json!({ "lyric": "ok", "tlyric": "b".repeat(60000) });
        let out: Value =
            serde_json::from_str(&normalize_lx_lyric_response(&huge_t.to_string()).unwrap())
                .unwrap();
        assert!(out["tlyric"].is_null());
    }

    #[test]
    fn quality_inference_and_supported_qualities() {
        assert_eq!(
            infer_actual_quality_from_media_url("https://x/a.mp3?quality=flac&foo=1", Some("320k")),
            "flac"
        );
        assert_eq!(
            infer_actual_quality_from_media_url("https://x/a.mp3?br=128k", None),
            "128k"
        );
        assert_eq!(
            infer_actual_quality_from_media_url("https://x/a.mp3?level=high", None),
            "320k"
        );
        assert_eq!(
            infer_actual_quality_from_media_url("https://x/a.mp3", Some("128k")),
            "128k"
        );
        assert_eq!(
            infer_actual_quality_from_plugin_result(
                r#"{"quality":"super"}"#,
                "https://x/a.mp3?quality=128k",
                None
            ),
            "flac"
        );
        assert_eq!(
            infer_actual_quality_from_plugin_result(
                r#"{"quality":"unknown-q"}"#,
                "https://x/a.mp3?quality=320k",
                None
            ),
            "320k"
        );

        let supported: Value = serde_json::from_str(
            &normalize_supported_qualities(r#"["128k","standard","320k","spatial","128k","bad"]"#)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(supported, json!(["128k", "320k", "spatial"]));
        assert_eq!(normalize_supported_qualities(r#"{"a":1}"#).unwrap(), "null");
        assert_eq!(normalize_supported_qualities(r#"["bad"]"#).unwrap(), "null");

        assert_eq!(
            extract_only_supported_quality("当前仅支持 320k 音质"),
            "320k"
        );
        assert_eq!(extract_only_supported_quality("only supports flac"), "flac");
        assert_eq!(extract_only_supported_quality("仅支持 999k"), "");
        assert_eq!(extract_only_supported_quality("网络超时"), "");
    }

    #[test]
    fn error_classification_helpers() {
        assert!(is_action_not_supported("action not support"));
        assert!(is_action_not_supported("not supported for lyric"));
        assert!(!is_action_not_supported("ok"));
        assert!(is_unsupported_quality_error("不支持该音质: 192k"));
        assert!(!is_unsupported_quality_error("网络超时"));
        assert!(is_fatal_media_source_error("解密 playauth 失败"));
        assert!(is_fatal_media_source_error("HTTP 401"));
        assert!(!is_fatal_media_source_error("网络超时"));
    }

    #[test]
    fn lyric_format_detection() {
        assert_eq!(detect_lyric_format(""), "plain");
        assert_eq!(detect_lyric_format("<?xml version=\"1.0\"?>"), "ttml");
        assert_eq!(detect_lyric_format("[00:10.00]hello"), "lrc");
        assert_eq!(
            detect_lyric_format("[00:10.00]<00:00.40>a<00:01.00>b"),
            "eslrc"
        );
        assert_eq!(detect_lyric_format("[ti:歌]\n[al:专辑]\n歌词"), "lrc-a2");
        assert_eq!(detect_lyric_format("{\"lyric\":\"[0,100]a\"}"), "plain");
        assert_eq!(
            detect_lyric_format("{\"content\":\"x\",\"lyric\":\"y\"}"),
            "yrc"
        );
        assert_eq!(detect_lyric_format("[lqe:1]"), "lqe");
        assert_eq!(detect_lyric_format("[0,100](100,200,0)abc"), "krc");
        assert_eq!(
            detect_lyric_format("{\"startTime\":1,\"endTime\":2}"),
            "lys"
        );
        assert_eq!(detect_lyric_format("[00:01.00]<0>a\n[00:02.00]b"), "lyl");
    }

    #[test]
    fn kugou_url_clean_and_proxy_detection() {
        assert_eq!(
            clean_kugou_plugin_url("前缀 https://x.example/a.mp3?x=1\");"),
            "https://x.example/a.mp3?x=1"
        );
        assert_eq!(clean_kugou_plugin_url("no url here"), "");
        assert!(is_likely_kugou_proxy_api_url(
            "https://haitangw.cc/kg.php?type=1"
        ));
        assert!(is_likely_kugou_proxy_api_url("https://x.cc/kgqq/api.php"));
        assert!(!is_likely_kugou_proxy_api_url(
            "https://x.cc/other/audio.mp3"
        ));
    }

    #[test]
    fn adapt_kugou_media_item_quality_rewrite() {
        let item = json!({
            "id": "orig", "hash": "h1",
            "320hash": "h320", "sqhash": "hsq",
            "ResFileHash": "hres", "SQFileHash": "hsqfile",
            "qualities": { "flac": { "hash": "from-types" } }
        });
        let out: Value = serde_json::from_str(
            &adapt_kugou_media_item_for_quality(&item.to_string(), "320k").unwrap(),
        )
        .unwrap();
        assert_eq!(out["id"], "h320");
        assert_eq!(out["hash"], "h320");
        assert_eq!(out["320hash"], "h320");
        assert!(out.get("sqhash").is_none());
        assert!(out.get("ResFileHash").is_none());

        let out: Value = serde_json::from_str(
            &adapt_kugou_media_item_for_quality(&item.to_string(), "flac").unwrap(),
        )
        .unwrap();
        assert_eq!(out["hash"], "from-types");
        assert_eq!(out["sqhash"], "from-types");

        let extended: Value = serde_json::from_str(
            &adapt_kugou_media_item_for_quality(&item.to_string(), "hires").unwrap(),
        )
        .unwrap();
        assert_eq!(extended["hash"], "hres");
        assert_eq!(extended["ResFileHash"], "hres");
        assert_eq!(extended["sqhash"], "hres");

        // 128k 无对应 hash 时原样
        let item2 = json!({"id": "x", "hash": "h"});
        assert_eq!(
            adapt_kugou_media_item_for_quality(&item2.to_string(), "128k").unwrap(),
            item2.to_string()
        );

        // 非酷狗源不改写
        let adapted =
            adapt_baka_media_item_for_quality("网易云音乐 wy", &item.to_string(), "320k").unwrap();
        let same: Value = serde_json::from_str(&adapted).unwrap();
        assert_eq!(same["id"], "orig");
        let adapted =
            adapt_baka_media_item_for_quality("酷狗音乐 kg", &item.to_string(), "320k").unwrap();
        let changed: Value = serde_json::from_str(&adapted).unwrap();
        assert_eq!(changed["id"], "h320");
    }

    #[test]
    fn runtime_auth_ban_state_machine() {
        let mut state = RuntimePolicyState::new();
        // 能力型报错不计入鉴权熔断
        assert!(state
            .auth_record_failure("p", "卡密不支持该平台", 0)
            .is_none());
        assert!(state.auth_streak.is_empty());
        // 前 4 次只累计不熔断
        for i in 0..4u64 {
            let out = state
                .auth_record_failure("p", "API密钥无效", i)
                .expect("recorded");
            assert_eq!(out.streak, (i + 1) as u32);
            assert!(out.banned_until_ms.is_none());
            assert!(!state.auth_should_skip("p", i));
        }
        // 第 5 次 30s 熔断
        let out = state
            .auth_record_failure("p", "API密钥无效", 4)
            .expect("recorded");
        assert_eq!(out.streak, 5);
        assert_eq!(out.banned_until_ms, Some(4 + 30_000));
        assert!(state.auth_should_skip("p", 4));
        // 熔断窗口内不刷新截止时间
        assert!(state.auth_record_failure("p", "API密钥无效", 100).is_none());
        assert_eq!(state.auth_banned_until("p", 100), Some(4 + 30_000));
        // 过期后解除并重置计数
        assert!(!state.auth_should_skip("p", 4 + 30_001));
        assert_eq!(state.auth_streak.get("p"), Some(&0));
        // 成功记账归零 streak（保留未过期熔断截止）
        let mut state2 = RuntimePolicyState::new();
        state2.auth_record_failure("q", "HTTP 403", 0);
        state2.auth_record_success("q");
        assert_eq!(state2.auth_streak.get("q"), Some(&0));
    }

    #[test]
    fn runtime_lx_negative_cache_state_machine() {
        let mut state = RuntimePolicyState::new();
        // 非确定性/能力型失败不写入
        assert!(!state.lx_negative_record_failure("p", "wy", "320k", "网络超时", 0));
        assert!(!state.lx_negative_should_skip("p", "wy", "320k", 0));

        // 确定性失败：插件级 60s
        assert!(state.lx_negative_record_failure("p", "wy", "320k", "Block IP detected", 0));
        assert!(state.lx_negative_should_skip("p", "wy", "320k", 0));
        assert!(state.lx_negative_should_skip("p", "tx", "flac", 59_999));
        assert!(!state.lx_negative_should_skip("p", "wy", "320k", 60_001));
        // 成功解除确定性冷却
        assert!(state.lx_negative_record_failure("p", "wy", "320k", "Block IP detected", 1000));
        state.lx_negative_clear("p");
        assert!(!state.lx_negative_should_skip("p", "wy", "320k", 1000));

        // 能力型：平台级（不支持该平台）对该平台全部档位短路
        let mut state = RuntimePolicyState::new();
        assert!(state.lx_negative_record_failure("p", "kg", "320k", "卡密不支持该平台或音质", 0));
        assert!(state.lx_negative_should_skip("p", "kg", "flac", 1));
        assert!(!state.lx_negative_should_skip("p", "wy", "flac", 1));
        assert!(!state.lx_negative_should_skip("p", "kg", "320k", 60_001));
        // 档位级（不支持音质）仅同档短路
        let mut state = RuntimePolicyState::new();
        assert!(state.lx_negative_record_failure("p", "kg", "flac", "不支持该音质", 0));
        assert!(state.lx_negative_should_skip("p", "kg", "flac", 1));
        assert!(!state.lx_negative_should_skip("p", "kg", "320k", 1));
        // 成功只解除确定性冷却，能力型保留
        state.lx_negative_clear("p");
        assert!(state.lx_negative_should_skip("p", "kg", "flac", 1));
    }
}

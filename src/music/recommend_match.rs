//! 跨端日推 / 猜你喜欢纯规则单点实现：
//! - 发行时间秒级时间戳解析（插件原始字段 → UTC epoch 秒）
//! - 猜你喜欢可播源匹配（标题归一严格相等、时长 >=45s 过滤、歌手重合度择优）
//! 纯计算模块：不依赖网络、文件 IO、平台 API 或全局可变状态。

use serde_json::Value;

pub const GUESS_MIN_DURATION_MS: i64 = 45_000;
const MIN_VALID_TS: i64 = 315_532_800; // 1980-01-01 00:00:00 UTC
const MAX_VALID_TS: i64 = 4_102_444_800; // 2100-01-01 00:00:00 UTC

const RELEASE_KEYS: [&str; 8] = [
    "release_ts",
    "release_at",
    "publishTime",
    "publish_time",
    "releaseDate",
    "release_date",
    "date",
    "year",
];

/// Howard Hinnant days_from_civil：公历 y-m-d（UTC 零点）→ epoch 秒，纯整数运算零依赖。
fn civil_to_unix_seconds(year: i64, month: i64, day: i64) -> i64 {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return 0;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400
}

fn valid_epoch_seconds(ts: i64) -> i64 {
    if (MIN_VALID_TS..=MAX_VALID_TS).contains(&ts) {
        ts
    } else {
        0
    }
}

fn parse_date_prefix(text: &str) -> i64 {
    let t = text.trim();
    let (Some(prefix), Some(y_s), Some(m_s), Some(d_s)) =
        (t.get(..10), t.get(0..4), t.get(5..7), t.get(8..10))
    else {
        return 0;
    };
    let b = prefix.as_bytes();
    if b[4] != b'-' && b[4] != b'/' {
        return 0;
    }
    if b[7] != b'-' && b[7] != b'/' {
        return 0;
    }
    let (Ok(y), Ok(m), Ok(d)) = (y_s.parse::<i64>(), m_s.parse::<i64>(), d_s.parse::<i64>()) else {
        return 0;
    };
    if !(1980..=2100).contains(&y) {
        return 0;
    }
    civil_to_unix_seconds(y, m, d)
}

fn value_to_ts(v: &Value) -> i64 {
    if let Some(n) = v.as_i64() {
        return parse_numeric_ts(n);
    }
    if let Some(f) = v.as_f64() {
        return parse_numeric_ts(f as i64);
    }
    let Some(s) = v.as_str() else {
        return 0;
    };
    let s = s.trim();
    if s.is_empty() {
        return 0;
    }
    if s.len() == 4 && s.bytes().all(|c| c.is_ascii_digit()) {
        if let Ok(y) = s.parse::<i64>() {
            return valid_epoch_seconds(civil_to_unix_seconds(y, 1, 1));
        }
    }
    if s.bytes().all(|c| c.is_ascii_digit()) {
        if let Ok(n) = s.parse::<i64>() {
            return parse_numeric_ts(n);
        }
    }
    parse_date_prefix(s)
}

fn parse_numeric_ts(n: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    if (1900..=2100).contains(&n) {
        return valid_epoch_seconds(civil_to_unix_seconds(n, 1, 1));
    }
    let secs = if n > 100_000_000_000 { n / 1000 } else { n };
    valid_epoch_seconds(secs)
}

/// 从插件原始条目的常见字段解析发行时间秒级时间戳；无法解析返回 0。
pub fn extract_release_ts_seconds(value: &Value) -> i64 {
    let Some(obj) = value.as_object() else {
        return 0;
    };
    for key in RELEASE_KEYS {
        if let Some(v) = obj.get(key) {
            let ts = value_to_ts(v);
            if ts > 0 {
                return ts;
            }
        }
    }
    0
}

pub fn extract_release_ts_from_json(raw: &str) -> i64 {
    serde_json::from_str::<Value>(raw)
        .map(|v| extract_release_ts_seconds(&v))
        .unwrap_or(0)
}

pub fn extract_release_ts_batch_from_json(raw: &str) -> String {
    let out: Vec<i64> = match serde_json::from_str::<Value>(raw) {
        Ok(Value::Array(arr)) => arr.iter().map(extract_release_ts_seconds).collect(),
        _ => Vec::new(),
    };
    serde_json::to_string(&out).unwrap_or_else(|_| "[]".to_string())
}

/// 猜你喜欢标题/歌手归一化：去音频后缀、全角 ASCII 转半角、小写、保留字母数字与汉字。
pub fn normalize_guess_text(value: &str) -> String {
    let mut stripped = value.trim();
    loop {
        let lower = stripped.to_ascii_lowercase();
        let hit = [".mp3", ".flac", ".wav", ".m4a", ".aac", ".ogg", ".ape"]
            .iter()
            .any(|ext| lower.ends_with(ext));
        if !hit {
            break;
        }
        if let Some(dot) = stripped.rfind('.') {
            stripped = stripped[..dot].trim_end();
        } else {
            break;
        }
    }
    stripped
        .chars()
        .map(|c| {
            let u = c as u32;
            if (0xFF01..=0xFF5E).contains(&u) {
                char::from_u32(u - 0xFEE0).unwrap_or(c)
            } else {
                c
            }
        })
        .flat_map(|c| c.to_lowercase())
        .filter(|c| c.is_alphanumeric())
        .collect()
}

pub fn is_guess_duration_acceptable(duration_ms: i64) -> bool {
    duration_ms <= 0 || duration_ms >= GUESS_MIN_DURATION_MS
}

pub fn is_guess_title_match(target: &str, found: &str) -> bool {
    let a = normalize_guess_text(target);
    !a.is_empty() && a == normalize_guess_text(found)
}

fn split_artists(value: &str) -> Vec<String> {
    value
        .split(['、', ',', '/', '&', ';', '；'])
        .map(normalize_guess_text)
        .filter(|s| !s.is_empty())
        .collect()
}

fn artists_overlap(a: &[String], b: &[String]) -> bool {
    a.iter().any(|x| {
        b.iter()
            .any(|y| x == y || x.contains(y.as_str()) || y.contains(x.as_str()))
    })
}

pub fn is_guess_singer_close(target: &str, found: &str) -> bool {
    let ta = split_artists(target);
    let ca = split_artists(found);
    !ta.is_empty() && !ca.is_empty() && artists_overlap(&ta, &ca)
}

fn candidate_str<'a>(v: &'a Value, keys: &[&str]) -> &'a str {
    for k in keys {
        if let Some(s) = v.get(k).and_then(|x| x.as_str()) {
            if !s.trim().is_empty() {
                return s;
            }
        }
    }
    ""
}

/// 在插件搜索候选（JSON 数组 [{title, artist, duration_ms}]）中挑最佳可播匹配下标。
/// 规则：标题归一严格相等 + 时长 >=45s（未知时长放行）+ 双方歌手非空时需有交集；
/// 打分：精确同名歌手(3) > 部分重合歌手(2) > 无交集容忍(1)，同分取更靠前者。
/// 无匹配返回 -1。
pub fn pick_guess_match_index(target_title: &str, target_singer: &str, candidates: &Value) -> i64 {
    let target_norm = normalize_guess_text(target_title);
    let Some(arr) = candidates.as_array() else {
        return -1;
    };
    if target_norm.is_empty() || arr.is_empty() {
        return -1;
    }
    let target_artists = split_artists(target_singer);
    let mut best_index: i64 = -1;
    let mut best_score = -1i64;

    for (idx, item) in arr.iter().enumerate() {
        let title = candidate_str(item, &["title", "song_name", "name"]);
        if title.is_empty() || normalize_guess_text(title) != target_norm {
            continue;
        }
        let duration_ms = item
            .get("duration_ms")
            .and_then(|d| d.as_i64())
            .unwrap_or(0);
        if !is_guess_duration_acceptable(duration_ms) {
            continue;
        }
        let artist = candidate_str(item, &["artist", "singer"]);
        let candidate_artists = split_artists(artist);
        if !target_artists.is_empty() && candidate_artists.is_empty() {
            continue;
        }
        let exact = target_artists
            .iter()
            .any(|ta| candidate_artists.contains(ta));
        let overlap = artists_overlap(&target_artists, &candidate_artists);
        if !target_artists.is_empty() && !overlap {
            continue;
        }
        let artist_tier = if exact {
            3
        } else if overlap {
            2
        } else {
            1
        };
        let score = artist_tier * 10 + if duration_ms > 0 { 1 } else { 0 };
        if score > best_score {
            best_score = score;
            best_index = idx as i64;
        }
    }
    best_index
}

pub fn pick_guess_match_index_from_json(
    target_title: &str,
    target_singer: &str,
    candidates_json: &str,
) -> i64 {
    serde_json::from_str::<Value>(candidates_json)
        .map(|v| pick_guess_match_index(target_title, target_singer, &v))
        .unwrap_or(-1)
}

#[cfg(test)]
#[path = "recommend_match_tests.rs"]
mod tests;

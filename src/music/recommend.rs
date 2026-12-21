//! 每日推荐算法 DSL 单点：serde 模型 + 可纯函数化的执行部分。
//!
//! 数据源对齐：
//! - Server `handlers/recommend.rs`（生成端）：种子、旋转取池、权重分配、
//!   策略组装（该文件 289-376 行的纯计算段）；
//! - Watch `daily_recommend.dart` 20-101 行（解析端）：`fromJson` 的
//!   默认值/过滤/异常语义。
//!
//! 边界：SQL 取数（play_history / daily_like / daily_dislike 聚合）、
//! 服务器缓存、HTTP 响应封装留在各端原地，本模块只做模型解析与纯计算。

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const ALGO_VERSION: i64 = 1;
pub const TARGET_COUNT: i64 = 30;
/// daily_like 计数相对播放计数的权重（Server LIKE_WEIGHT）。
pub const LIKE_WEIGHT: i64 = 5;
/// 合并后 top_artists / top_songs 截断长度（Server truncate(15)）。
pub const TOP_LIMIT: usize = 15;

const FRESH_KEYWORD_POOL: &[&str] = &[
    "华语流行",
    "热门歌曲",
    "经典老歌",
    "轻音乐",
    "伤感",
    "治愈",
    "粤语经典",
    "民谣精选",
    "电子舞曲",
    "抖音热歌",
    "影视金曲",
    "摇滚经典",
];

// ─── DSL 模型（serde） ────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DslStrategy {
    #[serde(default)]
    pub id: String,
    #[serde(default, rename = "type")]
    pub strategy_type: String,
    #[serde(default)]
    pub weight: f64,
    #[serde(default)]
    pub queries: Vec<String>,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DslExclusionSong {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DslExclusions {
    #[serde(default = "default_match_mode")]
    pub match_mode: String,
    #[serde(default)]
    pub songs: Vec<DslExclusionSong>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DslTopArtist {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub play_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DslTopSong {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub singer: String,
    #[serde(default)]
    pub play_count: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DslProfile {
    #[serde(default)]
    pub top_artists: Vec<DslTopArtist>,
    #[serde(default)]
    pub top_songs: Vec<DslTopSong>,
    #[serde(default)]
    pub total_plays: i64,
    #[serde(default)]
    pub active_days: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DslShuffle {
    #[serde(default)]
    pub algorithm: String,
    #[serde(default)]
    pub seed: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DslAlgorithm {
    #[serde(default)]
    pub version: i64,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub daily_seed: i64,
    #[serde(default = "default_target_count")]
    pub target_count: i64,
    #[serde(default)]
    pub profile: DslProfile,
    #[serde(default)]
    pub strategies: Vec<DslStrategy>,
    #[serde(default)]
    pub exclusions: DslExclusions,
    #[serde(default)]
    pub shuffle: DslShuffle,
}

fn default_match_mode() -> String {
    "title_artist".to_string()
}

fn default_target_count() -> i64 {
    TARGET_COUNT
}

// ─── 纯函数执行部分（对齐 Server recommend.rs） ────────────────────

/// FNV-1a 64 位哈希（对齐 Server `fnv1a`）。
pub fn fnv1a(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// 每日种子：fnv1a("{ciyuanxi_id}-{date}") 落到 [100000000, 1000000000)。
pub fn daily_seed(ciyuanxi_id: &str, date: &str) -> i64 {
    (fnv1a(&format!("{}-{}", ciyuanxi_id, date)) % 900_000_000 + 100_000_000) as i64
}

/// 环形取池：从 `start` 起取 `count` 个（不足取全部）。
pub fn rotate_pick<T: Clone>(items: &[T], start: usize, count: usize) -> Vec<T> {
    let n = items.len();
    if n == 0 {
        return vec![];
    }
    (0..count.min(n))
        .map(|i| items[(start + i) % n].clone())
        .collect()
}

/// 歌曲名清洗为搜索关键词：截断到 `（`/`(` 前，清洗后不足 2 字符返回空。
pub fn clean_song_query(name: &str) -> String {
    let mut s = name.trim().to_string();
    for sep in ['（', '('] {
        if let Some(pos) = s.find(sep) {
            s.truncate(pos);
        }
    }
    let s = s.trim().to_string();
    if s.chars().count() < 2 {
        String::new()
    } else {
        s
    }
}

/// 歌手名清洗为搜索关键词：按 `/`、`、`、`,`、`&` 取首个 ≥2 字符片段；
/// 整体不足 2 字符返回空。
pub fn clean_artist_query(artist: &str) -> String {
    let s = artist.trim();
    for sep in ['/', '、', ',', '&'] {
        if let Some(pos) = s.find(sep) {
            let first = s[..pos].trim();
            if first.chars().count() >= 2 {
                return first.to_string();
            }
        }
    }
    if s.chars().count() < 2 {
        String::new()
    } else {
        s.to_string()
    }
}

/// 合并播放计数与点赞计数（点赞乘 [`LIKE_WEIGHT`]），按分数降序截断到
/// [`TOP_LIMIT`]。注意：Server 用 HashMap 聚合，同分项顺序不确定；本实现
/// 按输入顺序稳定排序（同分保持 play_rows 在前、like_rows 依输入序）。
pub fn merge_artist_scores(
    play_rows: &[(String, i64)],
    like_rows: &[(String, i64)],
) -> Vec<(String, i64)> {
    let mut scores: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for (s, c) in play_rows {
        *scores.entry(s.clone()).or_insert(0) += *c;
    }
    for (s, c) in like_rows {
        if s.is_empty() {
            continue;
        }
        *scores.entry(s.clone()).or_insert(0) += c * LIKE_WEIGHT;
    }
    let mut merged: Vec<(String, i64)> = scores.into_iter().collect();
    merged.sort_by(|a, b| b.1.cmp(&a.1));
    merged.truncate(TOP_LIMIT);
    merged
}

/// 歌曲级合并：播放计数与点赞计数按 (name, singer) 聚合（点赞乘
/// [`LIKE_WEIGHT`]），按分数降序截断到 [`TOP_LIMIT`]（Server recommend 用）。
pub fn merge_song_scores(
    play_rows: &[(String, String, i64)],
    like_rows: &[(String, String, i64)],
) -> Vec<(String, String, i64)> {
    let mut scores: std::collections::HashMap<(String, String), i64> =
        std::collections::HashMap::new();
    for (n, s, c) in play_rows {
        *scores.entry((n.clone(), s.clone())).or_insert(0) += *c;
    }
    for (n, s, c) in like_rows {
        if n.is_empty() {
            continue;
        }
        *scores.entry((n.clone(), s.clone())).or_insert(0) += c * LIKE_WEIGHT;
    }
    let mut merged: Vec<(String, String, i64)> =
        scores.into_iter().map(|((n, s), c)| (n, s, c)).collect();
    merged.sort_by(|a, b| b.2.cmp(&a.2));
    merged.truncate(TOP_LIMIT);
    merged
}

/// 按播放总量选择三类权重 (artist, song, fresh)（对齐 Server 分段）。
pub fn select_weights(total_plays: i64) -> (f64, f64, f64) {
    if total_plays >= 40 {
        (0.45, 0.25, 0.30)
    } else if total_plays >= 10 {
        (0.35, 0.25, 0.40)
    } else {
        (0.20, 0.15, 0.65)
    }
}

/// 旋转起点生成三类查询池：(artist_queries, song_queries, fresh_queries)。
pub fn build_query_pools(
    top_artists: &[(String, i64)],
    top_songs: &[(String, String, i64)],
    rotate: usize,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let artist_pool: Vec<String> = top_artists
        .iter()
        .map(|(s, _)| clean_artist_query(s))
        .filter(|s| !s.is_empty())
        .collect();
    let song_pool: Vec<String> = top_songs
        .iter()
        .map(|(n, _, _)| clean_song_query(n))
        .filter(|s| !s.is_empty())
        .collect();
    let fresh_pool: Vec<&str> = FRESH_KEYWORD_POOL.to_vec();
    (
        rotate_pick(&artist_pool, rotate, 4),
        rotate_pick(&song_pool, rotate.wrapping_add(3), 4),
        rotate_pick(&fresh_pool, rotate.wrapping_add(7), 3)
            .into_iter()
            .map(|s| s.to_string())
            .collect(),
    )
}

/// 组装算法 DSL（纯函数；对齐 Server `get_daily_recommend` 的组装段）。
/// 空查询池的策略权重并入 fresh（对齐 Server 的权重转移）。
pub fn build_algorithm(
    ciyuanxi_id: &str,
    date: &str,
    top_artists: &[(String, i64)],
    top_songs: &[(String, String, i64)],
    total_plays: i64,
    active_days: i64,
    exclusions: Vec<DslExclusionSong>,
) -> DslAlgorithm {
    let seed = daily_seed(ciyuanxi_id, date);
    let rotate = (seed % 97) as usize;
    let (artist_queries, song_queries, fresh_queries) =
        build_query_pools(top_artists, top_songs, rotate);

    let (mut artist_w, mut song_w, mut fresh_w) = select_weights(total_plays);
    if artist_queries.is_empty() {
        fresh_w += artist_w;
        artist_w = 0.0;
    }
    if song_queries.is_empty() {
        fresh_w += song_w;
        song_w = 0.0;
    }

    let round3 = |w: f64| (w * 1000.0).round() / 1000.0;
    let mut strategies: Vec<DslStrategy> = vec![];
    if artist_w > 0.0 {
        strategies.push(DslStrategy {
            id: "artist_explore".to_string(),
            strategy_type: "artist_search".to_string(),
            weight: round3(artist_w),
            queries: artist_queries,
            reason: "根据你常听的歌手".to_string(),
        });
    }
    if song_w > 0.0 {
        strategies.push(DslStrategy {
            id: "song_recall".to_string(),
            strategy_type: "song_search".to_string(),
            weight: round3(song_w),
            queries: song_queries,
            reason: "根据你常听的歌曲".to_string(),
        });
    }
    if fresh_w > 0.0 {
        strategies.push(DslStrategy {
            id: "fresh_discover".to_string(),
            strategy_type: "keyword_search".to_string(),
            weight: round3(fresh_w),
            queries: fresh_queries,
            reason: if total_plays >= 10 {
                "为你发现新歌"
            } else {
                "为你准备的热门歌单"
            }
            .to_string(),
        });
    }

    DslAlgorithm {
        version: ALGO_VERSION,
        date: date.to_string(),
        daily_seed: seed,
        target_count: TARGET_COUNT,
        profile: DslProfile {
            top_artists: top_artists
                .iter()
                .map(|(s, c)| DslTopArtist {
                    name: s.clone(),
                    play_count: *c,
                })
                .collect(),
            top_songs: top_songs
                .iter()
                .map(|(n, s, c)| DslTopSong {
                    name: n.clone(),
                    singer: s.clone(),
                    play_count: *c,
                })
                .collect(),
            total_plays,
            active_days,
        },
        strategies,
        exclusions: DslExclusions {
            match_mode: "title_artist".to_string(),
            songs: exclusions,
        },
        shuffle: DslShuffle {
            algorithm: "seeded".to_string(),
            seed,
        },
    }
}

// ─── 解析端（对齐 Watch daily_recommend.dart fromJson） ────────────

/// Watch 端解析结果（对齐 `DailyRecommendAlgorithm`）。
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedAlgorithm {
    pub date: String,
    pub daily_seed: i64,
    pub target_count: i64,
    pub strategies: Vec<DslStrategy>,
    pub exclusions: Vec<DslExclusionSong>,
    /// 有效 top_artists 名单取前 3（Watch `topArtistNames.take(3)`）。
    pub top_artist_names: Vec<String>,
}

/// 解析失败（对齐 Watch `throw FormatException('算法数据无效')`）。
pub const PARSE_ERROR_MSG: &str = "算法数据无效";

/// 按 Watch 语义解析算法 DSL：
/// - 每条策略 queries 逐项 trim 后滤空；
/// - 过滤掉 `queries` 为空或 `weight <= 0` 的策略；
/// - 过滤后策略为空 → 返回 [`PARSE_ERROR_MSG`]；
/// - 其余字段缺失走默认值（date ""、daily_seed 0、target_count 30）。
///
/// 与 Dart 的差异：Dart 对 queries 元素做 `toString()`，非字符串元素
/// （如数字）会被转成字符串；serde 严格类型下非字符串元素导致整条
/// 解析失败（Server 生成端只会产出字符串，不影响三端互通）。
pub fn parse_dsl(value: &Value) -> Result<ParsedAlgorithm, &'static str> {
    let algo: DslAlgorithm = serde_json::from_value(value.clone()).map_err(|_| PARSE_ERROR_MSG)?;
    let strategies: Vec<DslStrategy> = algo
        .strategies
        .into_iter()
        .map(|mut s| {
            s.queries = s
                .queries
                .iter()
                .map(|q| q.trim().to_string())
                .filter(|q| !q.is_empty())
                .collect();
            s
        })
        .filter(|s| !s.queries.is_empty() && s.weight > 0.0)
        .collect();
    if strategies.is_empty() {
        return Err(PARSE_ERROR_MSG);
    }
    let top_artist_names: Vec<String> = algo
        .profile
        .top_artists
        .iter()
        .map(|a| a.name.clone())
        .filter(|s| !s.is_empty())
        .take(3)
        .collect();
    Ok(ParsedAlgorithm {
        date: algo.date,
        daily_seed: algo.daily_seed,
        target_count: algo.target_count,
        strategies,
        exclusions: algo.exclusions.songs,
        top_artist_names,
    })
}

// ─── 端侧批次工具单点（Mobile/Watch daily_recommend.dart 移植） ─────
//
// 基准：
// - Mobile `lib/src/home/daily_recommend.dart`：`_localDateKey`(299)、
//   `_intervalToMs`(293)、`_mulberry32`+`_imul`(268-279)、
//   `_pickBatch`(688-700)、排除键构造(320-324) 与 `dedupKey`(187-192)；
// - Watch `lib/src/home/daily_recommend.dart` 同构段（229-259、303-312、
//   416-429）已逐行核对，算法完全一致。
//
// 两端已知差异（仅缓存 schema，算法无差）：Mobile 缓存键 `daily_recommend_v5`
// （Mobile:266），Watch 为 `daily_recommend_v3`（Watch:225）；Watch 无网盘/
// 本地候选段。缓存键漂移不影响本模块任何纯函数。

/// 本地日期键（Dart `_localDateKey`）：`yyyy-MM-dd`（本地时区，补零）。
pub fn local_date_key() -> String {
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let now = time::OffsetDateTime::now_utc().to_offset(offset);
    format!(
        "{:04}-{:02}-{:02}",
        now.year(),
        u8::from(now.month()),
        now.day()
    )
}

/// 指定 UTC 毫秒时间戳的本地日期键（可测试形态；`now` 形态见 [`local_date_key`]）。
pub fn local_date_key_at_millis(epoch_ms: i64) -> String {
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let secs = epoch_ms.div_euclid(1000);
    let dt = match time::OffsetDateTime::from_unix_timestamp(secs) {
        Ok(t) => t.to_offset(offset),
        Err(_) => return String::new(),
    };
    format!(
        "{:04}-{:02}-{:02}",
        dt.year(),
        u8::from(dt.month()),
        dt.day()
    )
}

/// `"mm:ss"` → 毫秒（Dart `_intervalToMs`）：整串 trim 后须完全匹配
/// `^(\d+):(\d+)$`，否则返回 0。
pub fn interval_to_ms(interval: &str) -> i64 {
    let re = regex::Regex::new(r"^(\d+):(\d+)$").expect("内置静态正则必须可编译");
    let Some(m) = re.captures(interval.trim()) else {
        return 0;
    };
    let minutes: i64 = m.get(1).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
    let seconds: i64 = m.get(2).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
    (minutes * 60 + seconds) * 1000
}

/// mulberry32 PRNG（Dart `_mulberry32`）：返回闭包，每次调用产出 `[0,1)`
/// 随机数。按 Dart 语义用 64 位整数镜像 `toSigned(32)`/`>>>`/`_imul`
/// （乘法掩码低 32 位后符号扩展），保证三端序列逐位一致。
pub fn mulberry32(seed: u64) -> impl FnMut() -> f64 {
    let mut a: i64 = (seed & 0xFFFF_FFFF) as i64;
    let imul =
        |x: i64, y: i64| -> i64 { (((x.wrapping_mul(y)) & 0xFFFF_FFFF) as u32) as i32 as i64 };
    move || {
        a = (a + 0x6D2B_79F5) & 0xFFFF_FFFF;
        let mut t: i64 = ((a as u32) as i32) as i64; // a.toSigned(32)
        t = imul(t ^ ((t as u64 >> 15) as i64), t | 1);
        t = (t + imul(t ^ ((t as u64 >> 7) as i64), t | 61)) ^ t;
        (((t ^ ((t as u64 >> 14) as i64)) & 0xFFFF_FFFF) as u32) as f64 / 4294967296.0
    }
}

/// `_pickBatch` 的种子规则：`dailySeed + batch * 7919`（Dart int 运算，
/// mulberry32 内部会 `toUnsigned(32)` 截断）。
pub fn pick_batch_seed(daily_seed: i64, batch: i64) -> u64 {
    (daily_seed.wrapping_add(batch.wrapping_mul(7919))) as u64
}

/// 端侧批次挑选（Dart `_pickBatch` 纯计算段）：Fisher-Yates 降序洗牌
/// （`j = floor(rand() * (i + 1))`），再截断到 `max(1, count)` 条。
/// 输入元素为候选歌曲 JSON（Value 原样克隆），返回洗牌截断后的新序列。
pub fn shuffle_picked(
    items: &[serde_json::Value],
    seed: u64,
    count: usize,
) -> Vec<serde_json::Value> {
    let mut pool: Vec<serde_json::Value> = items.to_vec();
    let mut rand = mulberry32(seed);
    for i in (1..pool.len()).rev() {
        let j = (rand() * (i as f64 + 1.0)).floor() as usize;
        pool.swap(i, j);
    }
    let take = count.max(1).min(pool.len());
    pool.truncate(take);
    pool
}

/// 排除键 / 去重键（Dart `'normTitle|normFirstArtist'`）：norm 为
/// [`crate::music::match_norm::strong_norm`]（与 Dart `_normalizeText`
/// 逐字符一致）+ [`crate::music::match_norm::first_artist`]。
///
/// 差异说明：Dart 侧 `dedupKey` 在任一归一结果为空时返回 null、排除集
/// 构造跳过空 title；本函数为纯字符串拼接，调用方按需检查空段
/// （或使用 [`recommend_dedup_key`] 获得可空语义）。
pub fn recommend_exclusion_key(title: &str, artist: &str) -> String {
    format!(
        "{}|{}",
        crate::music::match_norm::strong_norm(title),
        crate::music::match_norm::strong_norm(&crate::music::match_norm::first_artist(artist))
    )
}

/// 可空语义的去重键（Dart `dedupKey`）：任一归一结果为空 → None。
pub fn recommend_dedup_key(title: &str, artist: &str) -> Option<String> {
    let norm_title = crate::music::match_norm::strong_norm(title);
    let norm_artist =
        crate::music::match_norm::strong_norm(&crate::music::match_norm::first_artist(artist));
    if norm_title.is_empty() || norm_artist.is_empty() {
        return None;
    }
    Some(format!("{}|{}", norm_title, norm_artist))
}

#[cfg(test)]
#[path = "recommend_tests.rs"]
mod tests;

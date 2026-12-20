use super::*;
use serde_json::json;

#[test]
fn local_date_key_shape() {
    // 格式 yyyy-MM-dd 补零
    let key = local_date_key();
    let re = regex::Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap();
    assert!(re.is_match(&key), "bad key {key}");
    // 本地时区下的毫秒 → 日期（与本地 now 的键一致或跨日边缘差一天）
    let now_ms = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;
    let key2 = local_date_key_at_millis(now_ms);
    assert!(key == key2 || local_date_key() == key2);
}

#[test]
fn interval_to_ms_dart_cases() {
    assert_eq!(interval_to_ms("03:45"), 225_000);
    assert_eq!(interval_to_ms("4:05"), 245_000);
    assert_eq!(interval_to_ms(" 3:05 "), 185_000);
    assert_eq!(interval_to_ms(""), 0);
    assert_eq!(interval_to_ms("abc"), 0);
    assert_eq!(interval_to_ms("1:2:3"), 0); // 非完全匹配
    assert_eq!(interval_to_ms("12"), 0);
    assert_eq!(interval_to_ms("-1:05"), 0);
}

#[test]
fn mulberry32_deterministic_and_in_range() {
    let mut a = mulberry32(42);
    let mut b = mulberry32(42);
    for _ in 0..1000 {
        let (x, y) = (a(), b());
        assert_eq!(x, y);
        assert!((0.0..1.0).contains(&x));
    }
    // 独立闭包各自推进，互不影响
    let mut b2 = mulberry32(42);
    for _ in 0..5 {
        b2();
    }
    assert_ne!(a(), b2());
}

#[test]
fn shuffle_picked_pick_batch_semantics() {
    // 10 个候选、count=3：稳定且只取前 3
    let items: Vec<serde_json::Value> = (0..10).map(|i| json!({"i": i})).collect();
    let got = shuffle_picked(&items, pick_batch_seed(123_456_789, 0), 3);
    assert_eq!(got.len(), 3);
    assert_eq!(
        got,
        shuffle_picked(&items, pick_batch_seed(123_456_789, 0), 3)
    );
    // batch 变化 → 种子变化 → 顺序变化（概率上必不同于此规模）
    let next = shuffle_picked(&items, pick_batch_seed(123_456_789, 1), 3);
    assert_ne!(got, next);
    // count=0 → 仍取 1 条（Dart max(1, targetCount)）
    assert_eq!(shuffle_picked(&items, 1, 0).len(), 1);
    // count 超过池长 → 取全部
    assert_eq!(shuffle_picked(&items, 1, 99).len(), 10);
    // 空池 → 空
    assert!(shuffle_picked(&[], 1, 3).is_empty());
    // 结果为原池的一个排列（元素原样，无字段篡改）
    let full = shuffle_picked(&items, 1, 10);
    let mut sorted_a = full.clone();
    let mut sorted_b = items.clone();
    let key = |v: &serde_json::Value| v["i"].as_i64().unwrap();
    sorted_a.sort_by_key(key);
    sorted_b.sort_by_key(key);
    assert_eq!(sorted_a, sorted_b);
}

#[test]
fn exclusion_key_matches_match_norm() {
    use crate::music::match_norm::{first_artist, strong_norm};
    // dedupKey：'normTitle|normFirstArtist'
    assert_eq!(
        recommend_exclusion_key("晴天 (Live)", "周杰伦 / 费玉清"),
        format!(
            "{}|{}",
            strong_norm("晴天"),
            strong_norm(&first_artist("周杰伦 / 费玉清"))
        )
    );
    assert_eq!(
        recommend_exclusion_key("晴天 (Live)", "周杰伦 / 费玉清"),
        "晴天|周杰伦"
    );
    assert_eq!(recommend_exclusion_key("A・B～C!", "X、Y"), "abc|x");
    // 可空语义（Dart dedupKey null 分支）
    assert_eq!(recommend_dedup_key("(Live)", ""), None);
    assert_eq!(recommend_dedup_key("", "周杰伦"), None);
    assert!(recommend_dedup_key("晴天", "周杰伦").is_some());
}

#[test]
fn seed_matches_server_formula() {
    // fnv1a("u1-2026-01-01") 的结果由公式决定，这里校验公式区间与稳定性
    let s1 = daily_seed("u1", "2026-01-01");
    assert!((100_000_000..1_000_000_000).contains(&s1));
    assert_eq!(s1, daily_seed("u1", "2026-01-01"));
    assert_ne!(s1, daily_seed("u2", "2026-01-01"));
    // 直接对照 Server fnv1a 公式
    let h = fnv1a("u1-2026-01-01");
    assert_eq!(s1, (h % 900_000_000 + 100_000_000) as i64);
}

#[test]
fn rotate_pick_wraps() {
    let items = vec!["a", "b", "c"];
    assert_eq!(rotate_pick(&items, 0, 2), vec!["a", "b"]);
    assert_eq!(rotate_pick(&items, 2, 4), vec!["c", "a", "b"]);
    let empty: Vec<&str> = vec![];
    assert!(rotate_pick(&empty, 0, 3).is_empty());
}

#[test]
fn song_query_cleaning() {
    assert_eq!(clean_song_query(" 晴天 (Live) "), "晴天");
    assert_eq!(clean_song_query("晴天（周杰伦）"), "晴天");
    assert_eq!(clean_song_query("爱"), ""); // 不足 2 字符
    assert_eq!(clean_song_query(""), "");
    assert_eq!(clean_song_query("ABC"), "ABC");
}

#[test]
fn artist_query_cleaning() {
    assert_eq!(clean_artist_query("周杰伦/费玉清"), "周杰伦");
    // 首段不足 2 字符且无其余分隔符 → 对齐 Server 返回整串
    assert_eq!(clean_artist_query("A/周杰伦"), "A/周杰伦");
    assert_eq!(clean_artist_query("周杰伦、林俊杰"), "周杰伦");
    assert_eq!(clean_artist_query("AB&CD"), "AB");
    assert_eq!(clean_artist_query(" 周杰伦 "), "周杰伦");
    assert_eq!(clean_artist_query("周"), "");
}

#[test]
fn merge_scores_weight_and_sort() {
    let play = vec![("A".to_string(), 3i64), ("B".to_string(), 2)];
    let like = vec![("B".to_string(), 4i64), ("".to_string(), 9)];
    // A=3, B=2+4*5=22
    let got = merge_artist_scores(&play, &like);
    assert_eq!(got, vec![("B".to_string(), 22), ("A".to_string(), 3)]);
}

#[test]
fn merge_scores_truncate() {
    let play: Vec<(String, i64)> = (0..20).map(|i| (format!("s{i:02}"), i)).collect();
    let got = merge_artist_scores(&play, &[]);
    assert_eq!(got.len(), TOP_LIMIT);
    assert_eq!(got[0].1, 19);
}

#[test]
fn merge_song_scores_weight_sort_and_truncate() {
    let play = vec![
        ("晴天".to_string(), "周杰伦".to_string(), 3i64),
        ("七里香".to_string(), "周杰伦".to_string(), 2),
    ];
    let like = vec![("七里香".to_string(), "周杰伦".to_string(), 4i64)];
    // 晴天=3，七里香=2+4*5=22
    let got = merge_song_scores(&play, &like);
    assert_eq!(
        got,
        vec![
            ("七里香".to_string(), "周杰伦".to_string(), 22),
            ("晴天".to_string(), "周杰伦".to_string(), 3)
        ]
    );
    let many: Vec<(String, String, i64)> = (0..20)
        .map(|i| (format!("s{i:02}"), "x".to_string(), i))
        .collect();
    assert_eq!(merge_song_scores(&many, &[]).len(), TOP_LIMIT);
}

#[test]
fn weights_branches() {
    assert_eq!(select_weights(40), (0.45, 0.25, 0.30));
    assert_eq!(select_weights(10), (0.35, 0.25, 0.40));
    assert_eq!(select_weights(0), (0.20, 0.15, 0.65));
    assert_eq!(select_weights(9), (0.20, 0.15, 0.65));
}

#[test]
fn build_matches_server_shape() {
    // 空用户（无听歌历史）：fresh 独占全部权重
    let algo = build_algorithm("u1", "2026-01-01", &[], &[], 0, 0, vec![]);
    assert_eq!(algo.version, 1);
    assert_eq!(algo.date, "2026-01-01");
    assert_eq!(algo.target_count, 30);
    assert_eq!(algo.shuffle.algorithm, "seeded");
    assert_eq!(algo.shuffle.seed, algo.daily_seed);
    assert_eq!(algo.exclusions.match_mode, "title_artist");
    // 权重全部并入 fresh：0.20+0.15+0.65 = 1.0
    assert_eq!(algo.strategies.len(), 1);
    let fresh = &algo.strategies[0];
    assert_eq!(fresh.id, "fresh_discover");
    assert_eq!(fresh.strategy_type, "keyword_search");
    assert!((fresh.weight - 1.0).abs() < 1e-9);
    assert_eq!(fresh.reason, "为你准备的热门歌单");
    assert_eq!(fresh.queries.len(), 3);
    // 序列化后与 Server json! 结构键一致
    let v = serde_json::to_value(&algo).unwrap();
    for key in [
        "version",
        "date",
        "daily_seed",
        "target_count",
        "profile",
        "strategies",
        "exclusions",
        "shuffle",
    ] {
        assert!(v.get(key).is_some(), "missing key {key}");
    }
    let s = &v["strategies"][0];
    for key in ["id", "type", "weight", "queries", "reason"] {
        assert!(s.get(key).is_some(), "missing strategy key {key}");
    }
}

#[test]
fn build_reason_by_plays() {
    let artists = vec![("周杰伦".to_string(), 50i64)];
    let algo = build_algorithm("u1", "2026-01-01", &artists, &[], 45, 3, vec![]);
    // total_plays >= 40：artist 0.45 / fresh 0.30+0.25（song 池空并入）
    assert_eq!(algo.strategies.len(), 2);
    assert_eq!(algo.strategies[0].id, "artist_explore");
    assert!((algo.strategies[0].weight - 0.45).abs() < 1e-9);
    assert_eq!(algo.strategies[0].queries, vec!["周杰伦"]);
    let fresh = algo
        .strategies
        .iter()
        .find(|s| s.id == "fresh_discover")
        .unwrap();
    assert!((fresh.weight - 0.55).abs() < 1e-9);
    assert_eq!(fresh.reason, "为你发现新歌");
    // total_plays 在 [10, 40)：fresh reason 仍为新歌
    let algo = build_algorithm("u1", "2026-01-01", &artists, &[], 12, 3, vec![]);
    let fresh = algo
        .strategies
        .iter()
        .find(|s| s.id == "fresh_discover")
        .unwrap();
    assert_eq!(fresh.reason, "为你发现新歌");
}

#[test]
fn build_empty_pool_weight_transfer() {
    // 歌手名清洗后全部为空 → artist 权重并入 fresh
    let artists = vec![("周".to_string(), 50i64)]; // 清洗后为空
    let algo = build_algorithm("u1", "2026-01-01", &artists, &[], 45, 3, vec![]);
    assert!(!algo.strategies.iter().any(|s| s.id == "artist_explore"));
    let fresh = algo
        .strategies
        .iter()
        .find(|s| s.id == "fresh_discover")
        .unwrap();
    // artist 0.45 并入 + song 池空 0.25 并入 → 1.0
    assert!((fresh.weight - 1.0).abs() < 1e-9);
}

#[test]
fn parse_dsl_watch_alignment() {
    let raw = json!({
        "version": 1,
        "date": "2026-01-01",
        "daily_seed": 123456789,
        "target_count": 30,
        "profile": {
            "top_artists": [
                {"name": "周杰伦", "play_count": 10},
                {"name": "", "play_count": 5},
                {"name": "林俊杰", "play_count": 3},
                {"name": "五月天", "play_count": 2},
                {"name": "陈奕迅", "play_count": 1},
            ],
            "top_songs": [],
            "total_plays": 45,
            "active_days": 3,
        },
        "strategies": [
            {"id": "a", "type": "artist_search", "weight": 0.45,
             "queries": [" 周杰伦 ", "", "  "], "reason": "r1"},
            {"id": "b", "type": "song_search", "weight": 0,
             "queries": ["x"], "reason": "r2"},
            {"id": "c", "type": "keyword_search", "weight": 0.30,
             "queries": ["热门歌曲"], "reason": "r3"},
        ],
        "exclusions": {"match_mode": "title_artist",
                       "songs": [{"title": "晴天", "artist": "周杰伦"}]},
        "shuffle": {"algorithm": "seeded", "seed": 123456789},
    });
    let parsed = parse_dsl(&raw).unwrap();
    // 策略 b（weight=0）被过滤；a 的空 queries 被 trim 滤空
    assert_eq!(parsed.strategies.len(), 2);
    assert_eq!(parsed.strategies[0].id, "a");
    assert_eq!(parsed.strategies[0].queries, vec!["周杰伦"]);
    // top_artist_names 过滤空名后取前 3
    assert_eq!(parsed.top_artist_names, vec!["周杰伦", "林俊杰", "五月天"]);
    assert_eq!(parsed.exclusions.len(), 1);
    assert_eq!(parsed.exclusions[0].title, "晴天");
    assert_eq!(parsed.daily_seed, 123456789);
    assert_eq!(parsed.date, "2026-01-01");
}

#[test]
fn parse_dsl_defaults() {
    // 字段缺失走默认值（Watch ?? 语义）
    let raw = json!({
        "strategies": [{"id": "a", "type": "keyword_search",
                        "weight": 0.5, "queries": ["热门歌曲"]}],
    });
    let parsed = parse_dsl(&raw).unwrap();
    assert_eq!(parsed.date, "");
    assert_eq!(parsed.daily_seed, 0);
    assert_eq!(parsed.target_count, 30); // Watch ?? 30
    assert!(parsed.exclusions.is_empty());
    assert!(parsed.top_artist_names.is_empty());
}

#[test]
fn parse_dsl_rejects_empty_strategies() {
    // 全部策略被过滤 → 对齐 Watch FormatException
    let raw = json!({
        "strategies": [{"id": "a", "type": "x", "weight": 0, "queries": ["q"]}],
    });
    assert_eq!(parse_dsl(&raw).unwrap_err(), PARSE_ERROR_MSG);
    // 空 queries 策略
    let raw = json!({
        "strategies": [{"id": "a", "type": "x", "weight": 1, "queries": ["  "]}],
    });
    assert_eq!(parse_dsl(&raw).unwrap_err(), PARSE_ERROR_MSG);
}

#[test]
fn parse_dsl_rejects_bad_shape() {
    assert_eq!(
        parse_dsl(&json!({"strategies": "oops"})).unwrap_err(),
        PARSE_ERROR_MSG
    );
    assert_eq!(
        parse_dsl(&json!("not an object")).unwrap_err(),
        PARSE_ERROR_MSG
    );
}

#[test]
fn roundtrip_build_then_parse() {
    // Core 生成的 DSL 可被 Core 解析端按 Watch 语义解析
    let artists = vec![("周杰伦".to_string(), 30i64)];
    let songs = vec![("晴天 (Live)".to_string(), "周杰伦".to_string(), 8i64)];
    let algo = build_algorithm(
        "u1",
        "2026-02-03",
        &artists,
        &songs,
        45,
        5,
        vec![DslExclusionSong {
            title: "晴天".into(),
            artist: "周杰伦".into(),
        }],
    );
    let v = serde_json::to_value(&algo).unwrap();
    let parsed = parse_dsl(&v).unwrap();
    assert_eq!(parsed.strategies.len(), 3);
    assert_eq!(parsed.top_artist_names, vec!["周杰伦"]);
    assert_eq!(parsed.exclusions.len(), 1);
    assert_eq!(parsed.target_count, 30);
}

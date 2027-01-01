use super::*;
use serde_json::json;

#[test]
fn release_ts_handles_ms_seconds_year_and_dates() {
    assert_eq!(
        extract_release_ts_seconds(&json!({"publishTime": 1765000000000_i64})),
        1_765_000_000
    );
    assert_eq!(
        extract_release_ts_seconds(&json!({"publishTime": 1_765_000_000_i64})),
        1_765_000_000
    );
    assert_eq!(
        extract_release_ts_seconds(&json!({"releaseDate": "2026-12-01"})),
        civil_to_unix_seconds(2026, 12, 1)
    );
    assert_eq!(
        extract_release_ts_seconds(&json!({"year": 2025})),
        civil_to_unix_seconds(2025, 1, 1)
    );
    assert_eq!(extract_release_ts_seconds(&json!({})), 0);
    assert_eq!(extract_release_ts_seconds(&json!("not a map")), 0);
    assert_eq!(extract_release_ts_seconds(&json!({"publishTime": -5})), 0);
    // 非 ASCII 与非法 UTF-8 边界文本不得 panic，安全返回 0
    assert_eq!(
        extract_release_ts_seconds(&json!({"date": "2026-12-月"})),
        0
    );
    assert_eq!(
        extract_release_ts_seconds(&json!({"date": "中文测试字符串abc"})),
        0
    );
    assert_eq!(
        extract_release_ts_batch_from_json(&format!(
            "[{},{},{{}}]",
            json!({"year": 2024}),
            json!({"publishTime": 1765000000_i64})
        )),
        format!(
            "[{},{},0]",
            civil_to_unix_seconds(2024, 1, 1),
            1_765_000_000
        )
    );
}

#[test]
fn guess_text_normalizes_width_extension_and_punctuation() {
    assert_eq!(
        normalize_guess_text(" 晴天.MP3 "),
        normalize_guess_text("晴天")
    );
    assert_eq!(normalize_guess_text("Ｌove Story"), "lovestory");
    assert_eq!(normalize_guess_text("稻香 (Live)"), "稻香live");
    assert!(is_guess_title_match("晴天.flac", "晴天"));
    assert!(!is_guess_title_match("晴天", "晴天 Live 完整版"));
}

#[test]
fn guess_duration_and_singer_close_rules() {
    assert!(is_guess_duration_acceptable(0));
    assert!(is_guess_duration_acceptable(-1));
    assert!(!is_guess_duration_acceptable(44_999));
    assert!(is_guess_duration_acceptable(45_000));
    assert!(is_guess_singer_close("周杰伦", "周杰伦 / 费玉清"));
    assert!(!is_guess_singer_close("周杰伦", "张学友"));
}

#[test]
fn pick_guess_match_prefers_exact_artist_and_filters_wrong_artist_or_short_clip() {
    let candidates = json!([
        {"title": "晴天 (Live)", "artist": "周杰伦", "duration_ms": 240_000},
        {"title": "晴天", "artist": "翻唱歌手", "duration_ms": 240_000},
        {"title": "晴天", "artist": "周杰伦", "duration_ms": 20_000},
        {"title": "晴天", "artist": "周杰伦 / 费玉清", "duration_ms": 269_000}
    ]);
    // 4 条都 title 归一='晴天'，周杰伦/费玉清精确含周杰伦得分最高
    assert_eq!(pick_guess_match_index("晴天", "周杰伦", &candidates), 3);
    assert_eq!(
        pick_guess_match_index_from_json("晴天", "周杰伦", &candidates.to_string()),
        3
    );

    let exact_vs_partial = json!([
        {"title": "稻香", "artist": "周杰伦翻唱团", "duration_ms": 240_000},
        {"title": "稻香", "artist": "周杰伦", "duration_ms": 223_000}
    ]);
    assert_eq!(
        pick_guess_match_index("稻香", "周杰伦", &exact_vs_partial),
        1
    );

    assert_eq!(
        pick_guess_match_index_from_json(
            "晴天",
            "周杰伦",
            r#"[{"title":"晴天","artist":"翻唱歌手"}]"#
        ),
        -1
    );
    assert_eq!(
        pick_guess_match_index_from_json("晴天", "周杰伦", "not-json"),
        -1
    );
}

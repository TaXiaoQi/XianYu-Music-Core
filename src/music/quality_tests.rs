use super::*;

#[test]
fn ladder_order() {
    let ladder = quality_ladder();
    assert_eq!(ladder.len(), 14);
    assert_eq!(ladder[0], "mgg");
    assert_eq!(ladder[4], "flac");
    assert_eq!(ladder[13], "master");
    // 严格递增检查关键节点
    assert!(ladder.iter().position(|&x| x == "320k") < ladder.iter().position(|&x| x == "flac"));
    assert!(ladder.iter().position(|&x| x == "hires") < ladder.iter().position(|&x| x == "master"));
}

#[test]
fn alias_hits() {
    assert_eq!(normalize_quality_key("96k"), Some("mgg"));
    assert_eq!(normalize_quality_key("galaxy916"), Some("atmos_pro"));
    assert_eq!(normalize_quality_key("atmospro"), Some("atmos_pro"));
    assert_eq!(normalize_quality_key("Atmos+"), Some("atmos_plus"));
    assert_eq!(normalize_quality_key("galaxy51"), Some("atmos_plus"));
    assert_eq!(normalize_quality_key("hi-res"), Some("hires"));
    assert_eq!(normalize_quality_key("super"), Some("flac"));
    assert_eq!(normalize_quality_key("exhigh"), Some("320k"));
    assert_eq!(normalize_quality_key("  FLAC24BIT "), Some("flac24bit"));
    assert_eq!(normalize_quality_key("24-BIT"), Some("flac24bit"));
    // Dart 同样不识别 "flac24-bit"（别名表无此键）
    assert_eq!(normalize_quality_key("FLAC24-BIT"), None);
    assert_eq!(normalize_quality_key("unknown"), None);
    assert_eq!(normalize_quality_key("   "), None);
}

#[test]
fn plugin_string_mapping() {
    assert_eq!(quality_key_to_plugin_string("mgg"), "96k");
    assert_eq!(quality_key_to_plugin_string("flac"), "flac");
    assert_eq!(quality_key_to_plugin_string("atmos_pro"), "atmos_pro");
}

#[test]
fn lossless_boundary() {
    assert!(!is_lossless("320k"));
    assert!(is_lossless("flac"));
    assert!(is_lossless("dts"));
    assert!(is_lossless("master"));
    assert!(!is_lossless("unknown"));
}

#[test]
fn mf_quality_mapping() {
    assert_eq!(quality_key_to_mf_quality("mgg"), "low");
    assert_eq!(quality_key_to_mf_quality("192k"), "low");
    assert_eq!(quality_key_to_mf_quality("320k"), "standard");
    assert_eq!(quality_key_to_mf_quality("flac"), "high");
    assert_eq!(quality_key_to_mf_quality("flac24bit"), "super");
    assert_eq!(quality_key_to_mf_quality("atmos_pro"), "super");
    assert_eq!(quality_key_to_mf_quality("master"), "super");
    assert_eq!(quality_key_to_mf_quality("unknown"), "standard");
}

#[test]
fn baka_legacy_mapping() {
    assert_eq!(baka_to_mf_quality("mgg"), Some("low"));
    assert_eq!(baka_to_mf_quality("128k"), Some("low"));
    assert_eq!(baka_to_mf_quality("192k"), Some("standard"));
    assert_eq!(baka_to_mf_quality("320k"), Some("high"));
    assert_eq!(baka_to_mf_quality("dts"), Some("super"));
    assert_eq!(baka_to_mf_quality("atmos_pro"), Some("super"));
    assert_eq!(baka_to_mf_quality("vinyl"), Some("super"));
    assert_eq!(baka_to_mf_quality("master"), Some("super"));
    assert_eq!(baka_to_mf_quality("unknown"), None);
}

#[test]
fn candidates_pause() {
    // pause 本体只含 preferred（declared 非空时）
    assert_eq!(
        quality_candidates("flac", QualityFallbackPolicy::Pause, &["flac"]),
        vec!["flac".to_string()]
    );
    // declared 为空时仍会补一个相邻档位（对齐 Watch 实现）
    assert_eq!(
        quality_candidates("flac", QualityFallbackPolicy::Pause, &[]),
        vec!["flac".to_string(), "320k".to_string()]
    );
}

#[test]
fn candidates_higher() {
    assert_eq!(
        quality_candidates("192k", QualityFallbackPolicy::Higher, &[]),
        vec![
            "192k",
            "320k",
            "flac",
            "flac24bit",
            "hires",
            "vinyl",
            "dolby",
            "dts",
            "atmos",
            "atmos_plus",
            "atmos_pro",
            "master"
        ]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>()
    );
    // declared 过滤命中：192k 起向高遍历后按声明键过滤
    assert_eq!(
        quality_candidates("192k", QualityFallbackPolicy::Higher, &["320k", "flac"]),
        vec!["320k".to_string(), "flac".to_string()]
    );
    // 过滤后为空 → 保留原序列（对齐 Dart）
    assert_eq!(
        quality_candidates("flac", QualityFallbackPolicy::Higher, &["320k"]),
        vec![
            "flac",
            "flac24bit",
            "hires",
            "vinyl",
            "dolby",
            "dts",
            "atmos",
            "atmos_plus",
            "atmos_pro",
            "master"
        ]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>()
    );
}

#[test]
fn candidates_lower() {
    let got = quality_candidates("flac", QualityFallbackPolicy::Lower, &[]);
    assert_eq!(got[0], "flac");
    // Lower：从 flac 沿倒序梯子遍历（flac→320k→…→mgg）；
    // declared 为空时补低一档 320k，已在序列中去重。
    let expected = ["flac", "320k", "192k", "128k", "mgg"];
    assert_eq!(
        got,
        expected.iter().map(|s| s.to_string()).collect::<Vec<_>>()
    );
}

#[test]
fn candidates_declared_filter() {
    let got = quality_candidates(
        "320k",
        QualityFallbackPolicy::Higher,
        &["320k", "flac24bit"],
    );
    assert_eq!(got, vec!["320k".to_string(), "flac24bit".to_string()]);
    // 过滤后为空 → 保留原序列
    let got = quality_candidates("320k", QualityFallbackPolicy::Higher, &["nosuch"]);
    assert_eq!(got[0], "320k");
    assert!(got.len() > 1);
}

#[test]
fn candidates_unknown_preferred() {
    assert_eq!(
        quality_candidates("weird", QualityFallbackPolicy::Lower, &[]),
        vec!["weird".to_string()]
    );
}

#[test]
fn mf_candidates() {
    assert_eq!(
        mf_quality_candidates("flac", QualityFallbackPolicy::Pause),
        vec!["high"]
    );
    assert_eq!(
        mf_quality_candidates("192k", QualityFallbackPolicy::Lower),
        vec!["low", "standard", "high", "super"]
    );
    assert_eq!(
        mf_quality_candidates("mgg", QualityFallbackPolicy::Higher),
        vec!["low", "standard", "high", "super"]
    );
}

#[test]
fn policy_parse() {
    assert_eq!(
        QualityFallbackPolicy::parse("higher"),
        QualityFallbackPolicy::Higher
    );
    assert_eq!(
        QualityFallbackPolicy::parse("pause"),
        QualityFallbackPolicy::Pause
    );
    assert_eq!(
        QualityFallbackPolicy::parse("lower"),
        QualityFallbackPolicy::Lower
    );
    assert_eq!(
        QualityFallbackPolicy::parse(""),
        QualityFallbackPolicy::Lower
    );
}

#[test]
fn mf_native_pause() {
    // pause + declared 为空 → take(1)：只含 preferred 本身（super 被裁掉）
    assert_eq!(
        mf_native_candidates("flac", QualityFallbackPolicy::Pause, &[]),
        vec!["flac".to_string()]
    );
    // pause + declared 命中：无损档 flac 后插入 super（对齐 Dart add 闭包）
    assert_eq!(
        mf_native_candidates("flac", QualityFallbackPolicy::Pause, &["flac", "super"]),
        vec!["flac".to_string(), "super".to_string()]
    );
}

#[test]
fn mf_native_lower_full_chain() {
    // mgg 向低遍历 = 全梯子倒序；mgg→96k 转换；declared 为空 → take(1)
    assert_eq!(
        mf_native_candidates("mgg", QualityFallbackPolicy::Lower, &[]),
        vec!["96k".to_string()]
    );
    // declared 含归一键：96k 归一为 mgg 后命中
    assert_eq!(
        mf_native_candidates("mgg", QualityFallbackPolicy::Lower, &["mgg"]),
        vec!["96k".to_string()]
    );
}

#[test]
fn mf_native_higher_declared_filter() {
    // 192k 起向高遍历，declared = ["flac"]：flac 命中；
    // 插入的 "super" 经归一为 "flac" 也命中（Dart declaredKeys 存归一键）
    assert_eq!(
        mf_native_candidates("192k", QualityFallbackPolicy::Higher, &["flac"]),
        vec!["flac".to_string(), "super".to_string()]
    );
    // 96k 场景：mgg 起向高，declared 含 96k 的归一键 mgg
    assert_eq!(
        mf_native_candidates("mgg", QualityFallbackPolicy::Higher, &["mgg", "128k"]),
        vec!["96k".to_string(), "128k".to_string()]
    );
}

#[test]
fn mf_native_declared_no_match_fallback() {
    // declared 过滤后为空 → 保留原序列 take(1)（对齐 Dart line 165）
    assert_eq!(
        mf_native_candidates("320k", QualityFallbackPolicy::Higher, &["nosuch"]),
        vec!["320k".to_string()]
    );
}

#[test]
fn mf_native_unknown_key_not_in_ladder() {
    // 与 Dart 对照：Dart 表同样没有 spatial（不在 fallback 梯子/别名表内），
    // normalize 未识别键返回 null → 过滤不命中 → 回退 take(1)。
    // Core 与 Dart 行为一致：normalize_quality_key("spatial") == None。
    assert_eq!(normalize_quality_key("spatial"), None);
    assert_eq!(
        mf_native_candidates("flac", QualityFallbackPolicy::Higher, &["spatial", "flac"]),
        vec!["flac".to_string(), "super".to_string()]
    );
}

#[test]
fn mf_native_unknown_preferred() {
    // preferred 不在梯子内：只含 preferred 本身（且非无损、不插 super）
    assert_eq!(
        mf_native_candidates("weird", QualityFallbackPolicy::Lower, &[]),
        vec!["weird".to_string()]
    );
}

#[test]
fn mf_native_lossless_super_insertion_order() {
    // Higher + declared 全量声明：每个无损档后紧跟 super，且不重复插入
    let got = mf_native_candidates(
        "320k",
        QualityFallbackPolicy::Higher,
        &[
            "320k",
            "flac",
            "super",
            "flac24bit",
            "hires",
            "vinyl",
            "dolby",
            "dts",
            "atmos",
            "atmos_plus",
            "atmos_pro",
            "master",
        ],
    );
    let expected = [
        "320k",
        "flac",
        "super",
        "flac24bit",
        "hires",
        "vinyl",
        "dolby",
        "dts",
        "atmos",
        "atmos_plus",
        "atmos_pro",
        "master",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect::<Vec<_>>();
    assert_eq!(got, expected);
}

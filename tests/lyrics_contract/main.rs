// 行为回归测试：输入与断言与重构前保持一致，仅随模块拆分调整引用路径。

// 桌面歌词契约测试移植（core/tests/lyrics_contract.rs）：输入与断言与桌面端
// tests.rs 保持一致，API 走 core 公开入口——契约失败的测试即两条管线的行为差异清单。

use xianyu_core::music::lyrics::{
    build_structured_lyrics_payload, parse_raw_lyrics as dissect_source,
    score_romanized_latin_text as romanized_likeness, ParsedLineSourceFormat,
    ENHANCED_TRAILING_WORD_DURATION_MS as A2_TAIL_WORD_SPAN_MS,
};

#[test]
fn plugin_lrc_with_inline_angle_words_produces_display_words() {
    // am 等插件把逐字统一转成 lrc 返回：词级尖括号时间戳内嵌在 lyric 文本里
    let payload = build_structured_lyrics_payload(
        [
            "[00:23.59]<00:23.75>塞<00:23.80>纳<00:24.61>啡",
            "[00:30.00]第二句",
        ]
        .join("\n"),
    );

    let first = payload.display_lines.first().expect("应有解析行");
    let words = first.words.as_deref().unwrap_or_default();
    assert!(
        words.len() >= 3,
        "内嵌词级尖括号的行应产出逐字 words，实际 words={words:?} line={first:?}"
    );
}

#[test]
fn credit_variant_lines_at_head_are_not_duet() {
    let payload = build_structured_lyrics_payload(
        [
            "[00:01.000]词/曲：某某某",
            "[00:02.000]主唱：某某某",
            "[00:03.000]第一句歌词",
            "[00:04.000]第二句歌词",
        ]
        .join("\n"),
    );

    assert!(
        payload.display_lines.iter().all(|line| !line.is_duet),
        "开头 credit 变体不应被标注为对唱行: {:?}",
        payload
            .display_lines
            .iter()
            .filter(|l| l.is_duet)
            .map(|l| &l.text)
            .collect::<Vec<_>>()
    );
}

#[test]
fn real_duet_speaker_prefixes_are_still_annotated() {
    let payload = build_structured_lyrics_payload(
        [
            "[00:01.000]A:第一句",
            "[00:02.000]B:第二句",
            "[00:03.000]A:第三句",
            "[00:04.000]B:第四句",
        ]
        .join("\n"),
    );

    assert!(
        payload.display_lines.iter().any(|line| line.is_duet),
        "真对唱歌词应有对唱行标注"
    );
}

#[test]
fn by_variant_credits_at_head_are_not_duet() {
    let payload = build_structured_lyrics_payload(
        [
            "[00:01.000]Lyrics by: 某某某",
            "[00:02.000]Music by: 某某某",
            "[00:03.000]第一句歌词",
            "[00:04.000]第二句歌词",
        ]
        .join("\n"),
    );

    assert!(
        payload.display_lines.iter().all(|line| !line.is_duet),
        "开头 by 类 credit 不应被标注为对唱行: {:?}",
        payload
            .display_lines
            .iter()
            .filter(|l| l.is_duet)
            .map(|l| &l.text)
            .collect::<Vec<_>>()
    );
}

#[test]
fn head_only_prefix_block_is_not_duet() {
    let payload = build_structured_lyrics_payload(
        [
            "[00:01.000]A: 某某某",
            "[00:02.000]B: 某某某",
            "[00:03.000]第一句歌词",
            "[00:04.000]第二句歌词",
        ]
        .join("\n"),
    );

    assert!(
        payload.display_lines.iter().all(|line| !line.is_duet),
        "仅出现在开头的前缀块不应被标注为对唱行: {:?}",
        payload
            .display_lines
            .iter()
            .filter(|l| l.is_duet)
            .map(|l| &l.text)
            .collect::<Vec<_>>()
    );
}

#[test]
fn instrument_credits_at_head_are_excluded_from_duet() {
    let payload = build_structured_lyrics_payload(
        [
            "[00:01.000]吉他：某某某",
            "[00:02.000]贝斯：某某某",
            "[00:03.000]A:第一句",
            "[00:04.000]第二句",
            "[00:05.000]B:第三句",
        ]
        .join("\n"),
    );

    let credit_lines = ["吉他：某某某", "贝斯：某某某"];
    for line in &payload.display_lines {
        if credit_lines.contains(&line.text.as_str()) {
            assert!(!line.is_duet, "乐器 credit 行不应被标注为对唱行: {line:?}");
        }
    }
    assert!(
        payload
            .display_lines
            .iter()
            .any(|l| l.is_duet && l.text == "第一句"),
        "真对唱行仍应标注 is_duet: {:?}",
        payload.display_lines
    );
}

#[test]
fn parses_inline_timestamp_lrc_into_word_timed_lines() {
    let parsed = dissect_source(
        "[00:00.000]如[00:00.375]果[00:00.750]当[00:01.125]时[00:01.500] [00:01.875]-[00:02.250] [00:02.625]许[00:03.000]嵩[00:03.375]",
    );

    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].text, "如果当时 - 许嵩");
}

#[test]
fn kg_enhanced_lrc_keeps_words_through_display_payload() {
    // LX 直连 kg 链路最终产物：convertLxLyricToEnhancedLrc 输出的 A2 格式
    let payload = build_structured_lyrics_payload(
        "[00:18.000]<00:18.000>那阵子<00:18.500>我们的感情<00:20.000>出了一些问题<00:25.000>\n"
            .to_string(),
    );

    assert_eq!(payload.display_lines.len(), 1);
    let words = payload.display_lines[0]
        .words
        .as_ref()
        .unwrap_or_else(|| panic!("词级时间戳应保留到 display_lines.words"));
    assert_eq!(words.len(), 3);
    assert_eq!(words[0].text, "那阵子");
    assert!((words[0].start - 18.0).abs() < 0.01);
    assert!((words[1].end - 20.0).abs() < 0.01);
}

#[test]
fn hard_role_rules_keep_single_line_as_main() {
    let payload = build_structured_lyrics_payload("[00:01.000]Hello darling".to_string());

    assert_eq!(payload.display_lines.len(), 1);
    assert_eq!(payload.display_lines[0].text, "Hello darling");
    assert_eq!(payload.display_lines[0].translation, "");
    assert_eq!(payload.display_lines[0].romaji, "");
}

#[test]
fn hard_role_rules_treat_han_only_line_as_translation_for_two_lines() {
    let payload = build_structured_lyrics_payload(
        ["[00:01.000]你知道你爱我", "[00:01.000]You know you love me"].join("\n"),
    );

    assert_eq!(payload.display_lines.len(), 1);
    assert_eq!(payload.display_lines[0].text, "You know you love me");
    assert_eq!(payload.display_lines[0].translation, "你知道你爱我");
    assert_eq!(payload.display_lines[0].romaji, "");
}

#[test]
fn hard_role_rules_treat_mixed_han_latin_as_translation_for_two_lines() {
    let payload = build_structured_lyrics_payload(
        ["[00:01.000]你好 darling", "[00:01.000]hello darling"].join("\n"),
    );

    assert_eq!(payload.display_lines.len(), 1);
    assert_eq!(payload.display_lines[0].text, "hello darling");
    assert_eq!(payload.display_lines[0].translation, "你好 darling");
    assert_eq!(payload.display_lines[0].romaji, "");
}

#[test]
fn hard_role_rules_fall_back_to_first_main_second_translation_for_two_lines() {
    let payload = build_structured_lyrics_payload(
        [
            "[00:01.000]first latin line",
            "[00:01.000]second latin line",
        ]
        .join("\n"),
    );

    assert_eq!(payload.display_lines.len(), 1);
    assert_eq!(payload.display_lines[0].text, "first latin line");
    assert_eq!(payload.display_lines[0].translation, "second latin line");
    assert_eq!(payload.display_lines[0].romaji, "");
}

#[test]
fn hard_role_rules_use_fixed_roman_main_translation_order_for_three_lines() {
    let payload = build_structured_lyrics_payload(
        [
            "[00:01.000]wa su re ta ku na i ko to",
            "[00:01.000]忘れたくないこと",
            "[00:01.000]我不愿遗忘",
        ]
        .join("\n"),
    );

    assert_eq!(payload.display_lines.len(), 1);
    assert_eq!(payload.display_lines[0].text, "忘れたくないこと");
    assert_eq!(payload.display_lines[0].translation, "我不愿遗忘");
    assert_eq!(payload.display_lines[0].romaji, "wa su re ta ku na i ko to");
}

#[test]
fn keeps_japanese_main_when_romaji_comes_first() {
    let payload = build_structured_lyrics_payload(
        [
            "[01:01.072]<01:01.072>wa <01:01.336>su <01:01.633>re <01:01.863>ta <01:02.103>ku <01:02.352>na <01:02.577>i <01:02.823>ko <01:03.159>to <01:03.553>",
            "[01:01.072]<01:01.072>忘<01:01.633>れ<01:01.863>た<01:02.103>く<01:02.352>な<01:02.577>い<01:02.823>こ<01:03.159>と<01:03.553>",
            "[01:01.072]<01:01.072>我不愿遗忘<01:03.790>",
        ]
        .join("\n"),
    );

    assert_eq!(payload.display_lines.len(), 1);
    assert_eq!(payload.display_lines[0].text, "忘れたくないこと");
    assert_eq!(payload.display_lines[0].translation, "我不愿遗忘");
    assert_eq!(payload.display_lines[0].romaji, "wa su re ta ku na i ko to");
}

#[test]
fn prefers_lx_converted_enhanced_lrc_as_word_timed_source() {
    let parsed = dissect_source(
        [
            "[00:10.000]<00:10.000>其<00:10.300>实<00:10.600>",
            "[00:12.000]<00:12.000>天<00:12.400>外<00:12.800>",
        ]
        .join("\n")
        .as_str(),
    );

    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].source_format, ParsedLineSourceFormat::EnhancedLrc);
    assert_eq!(parsed[0].text, "其实");
    assert_eq!(
        parsed[0]
            .words
            .as_ref()
            .map(|words| words
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>())
            .unwrap_or_default(),
        vec!["其", "实"]
    );
}

#[test]
fn structured_payload_keeps_words_for_lx_converted_enhanced_lrc() {
    let payload = build_structured_lyrics_payload(
        [
            "[00:10.000]<00:10.000>其<00:10.300>实<00:10.600>",
            "[00:12.000]<00:12.000>天<00:12.400>外<00:12.800>",
        ]
        .join("\n"),
    );

    assert_eq!(payload.display_lines.len(), 2);
    assert_eq!(payload.display_lines[0].text, "其实");
    assert_eq!(
        payload.display_lines[0]
            .words
            .as_ref()
            .map(|words| words
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>())
            .unwrap_or_default(),
        vec!["其", "实"]
    );
}

#[test]
fn parses_joox_trailing_text_after_last_timestamp() {
    let parsed = dissect_source(
        [
            "[00:00.728]<00:01.456>租<00:03.450>購<00:03.980> - <00:04.510>薛<00:06.148>之<00:07.597>謙<00:08.292>",
            "[00:07.564]<00:15.128>詞",
        ]
        .join("\n")
        .as_str(),
    );

    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].text, "租購 - 薛之謙");
    assert_eq!(parsed[1].text, "詞");
    assert_eq!(parsed[1].source_format, ParsedLineSourceFormat::EnhancedLrc);
    let words = parsed[1].words.as_ref().unwrap();
    assert_eq!(words.len(), 1);
    assert_eq!(words[0].text, "詞");
    assert_eq!(words[0].start_ms, 15128);
    assert_eq!(words[0].end_ms, 15128 + A2_TAIL_WORD_SPAN_MS);
}

#[test]
fn parses_yrc_fixture_into_word_timed_lines() {
    let parsed = dissect_source(include_str!(
        "../../src/music/fixtures/lyrics/if_back_then.yrc"
    ));

    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].source_format, ParsedLineSourceFormat::Yrc);
    assert_eq!(parsed[0].text, "如果当时 - 许嵩");
    assert_eq!(
        parsed[0]
            .words
            .as_ref()
            .map(|words| words
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>())
            .unwrap_or_default(),
        vec!["如", "果", "当", "时", " ", "-", " ", "许", "嵩"]
    );
    assert_eq!(parsed[1].text, "词：许嵩");
}

#[test]
fn parses_qrc_fixture_into_word_timed_lines() {
    let parsed = dissect_source(include_str!("../../src/music/fixtures/lyrics/baby.qrc"));

    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].source_format, ParsedLineSourceFormat::Qrc);
    assert_eq!(parsed[0].text, "You know you love me I know you care");
    assert_eq!(
        parsed[0]
            .words
            .as_ref()
            .map(|words| words
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>())
            .unwrap_or_default(),
        vec!["You ", "know ", "you ", "love ", "me", " I ", "know ", "you ", "care",]
    );
    assert_eq!(parsed[1].text, "你知道你爱我 我知道你在意");
}

#[test]
fn parses_qq_real_qrc_fixture() {
    // Baka QQ 插件解密产物（天外来物真实 QRC XML）：桌面 QRC 解析
    // 对 QQ 实际 XML 结构的兼容性回归（移动端同源 fixture）
    let parsed = dissect_source(include_str!("../../src/music/fixtures/lyrics/qq_real.qrc"));

    assert!(
        !parsed.is_empty(),
        "QQ 真实 QRC XML 应解析出歌词行，实际 0 行"
    );
    assert_eq!(parsed[0].source_format, ParsedLineSourceFormat::Qrc);
    assert!(
        parsed.iter().all(|line| !line.text.trim().is_empty()),
        "解析行不应有空文本"
    );
}

#[test]
fn parses_qq_qrc_mixed_with_translation_lrc() {
    // 宿主取词链把解密 QRC XML 与插件译文 LRC 拼成一份 lyricsRaw
    // （同移动端组合方式）：应走 Qrc 逐字解析而不是降级 Lrc 行级
    let raw = format!(
        "{}\n[00:21.50]这是译文第一行\n[00:45.00]这是译文第二行",
        include_str!("../../src/music/fixtures/lyrics/qq_real.qrc")
    );
    let parsed = dissect_source(&raw);

    assert!(
        !parsed.is_empty(),
        "QRC XML + 译文 LRC 混合文本应解析出歌词行，实际 0 行"
    );
    assert_eq!(
        parsed[0].source_format,
        ParsedLineSourceFormat::Qrc,
        "混合文本应走 Qrc 逐字分支，实际走了 {:?}",
        parsed[0].source_format
    );
    assert!(
        parsed[0]
            .words
            .as_ref()
            .map(|w| !w.is_empty())
            .unwrap_or(false),
        "Qrc 行应保留逐字 words"
    );
    // 译文 LRC 行应按时间戳关联到对应行的 translated_text，而不是丢失/混入正文
    let with_translation = parsed.iter().find(|line| {
        line.translated_text
            .as_deref()
            .map(|t| !t.trim().is_empty())
            .unwrap_or(false)
    });
    assert!(
        with_translation.is_some(),
        "译文 LRC 应关联出 translated_text，实际全部为空；行数={}，前3行文本={:?}",
        parsed.len(),
        parsed
            .iter()
            .take(3)
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn parses_lys_fixture_into_word_timed_lines() {
    let parsed = dissect_source(include_str!(
        "../../src/music/fixtures/lyrics/from_that_day.lys"
    ));

    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].source_format, ParsedLineSourceFormat::Lys);
    assert_eq!(parsed[0].text, "その日から何もかも");
    assert_eq!(
        parsed[0]
            .words
            .as_ref()
            .map(|words| words
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>())
            .unwrap_or_default(),
        vec!["そ", "の日から", "何もかも"]
    );
    assert_eq!(parsed[1].text, "忘れたくないこと");
}

mod semantic_cases;

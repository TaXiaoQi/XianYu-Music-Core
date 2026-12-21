use super::*;

pub fn strip_xml_tags(raw: &str) -> String {
    let re = XML_TAG_RE.get_or_init(|| Regex::new(r"(?s)<[^>]+>").expect("内置静态正则必须可编译"));
    sanitize_line_text(re.replace_all(raw, "").as_ref())
}

pub fn parse_ttml(raw: &str) -> Vec<ParsedLine> {
    let paragraph_re = TTML_PARAGRAPH_RE.get_or_init(|| {
        Regex::new(r#"(?s)<p\b([^>]*)>(.*?)</p>"#).expect("内置静态正则必须可编译")
    });
    let begin_re = TTML_BEGIN_RE
        .get_or_init(|| Regex::new(r#"(?i)\bbegin="([^"]+)""#).expect("内置静态正则必须可编译"));
    let end_re = TTML_END_RE
        .get_or_init(|| Regex::new(r#"(?i)\bend="([^"]+)""#).expect("内置静态正则必须可编译"));
    let span_re = TTML_SPAN_RE.get_or_init(|| {
        Regex::new(r#"(?s)<span\b([^>]*)>(.*?)</span>"#).expect("内置静态正则必须可编译")
    });
    let role_re = TTML_ROLE_RE
        .get_or_init(|| Regex::new(r#"(?i)\bttm:role="([^"]+)""#).expect("内置静态正则必须可编译"));

    let mut lines = Vec::new();

    for (index, captures) in paragraph_re.captures_iter(raw).enumerate() {
        let attrs = captures
            .get(1)
            .map(|value| value.as_str())
            .unwrap_or_default();
        let body = captures
            .get(2)
            .map(|value| value.as_str())
            .unwrap_or_default();
        let begin = begin_re
            .captures(attrs)
            .and_then(|caps| caps.get(1).map(|value| value.as_str().to_string()))
            .and_then(|value| parse_ttml_clock_to_ms(&value));
        let Some(start_ms) = begin else {
            continue;
        };
        let end_ms = end_re
            .captures(attrs)
            .and_then(|caps| caps.get(1).map(|value| value.as_str().to_string()))
            .and_then(|value| parse_ttml_clock_to_ms(&value))
            .unwrap_or(start_ms.saturating_add(5000));

        let mut translation_text = None;
        let mut roman_text = None;
        for span in span_re.captures_iter(body) {
            let span_attrs = span.get(1).map(|value| value.as_str()).unwrap_or_default();
            let span_body = span.get(2).map(|value| value.as_str()).unwrap_or_default();
            let role = role_re
                .captures(span_attrs)
                .and_then(|caps| caps.get(1).map(|value| value.as_str().to_lowercase()));
            let content = strip_xml_tags(span_body);

            if !content.is_empty() {
                match role.as_deref() {
                    Some("x-translation") | Some("translation") => {
                        translation_text = Some(content);
                    }
                    Some("x-roman")
                    | Some("roman")
                    | Some("romanization")
                    | Some("transliteration") => {
                        roman_text = Some(content);
                    }
                    _ => {}
                }
            }
        }

        let mut main_body = body.to_string();
        for span in span_re.captures_iter(body) {
            if let Some(full) = span.get(0) {
                let replacement = match role_re
                    .captures(span.get(1).map(|value| value.as_str()).unwrap_or_default())
                    .and_then(|caps| caps.get(1).map(|value| value.as_str().to_lowercase()))
                    .as_deref()
                {
                    Some("x-translation")
                    | Some("translation")
                    | Some("x-roman")
                    | Some("roman")
                    | Some("romanization")
                    | Some("transliteration") => String::new(),
                    _ => {
                        strip_xml_tags(span.get(2).map(|value| value.as_str()).unwrap_or_default())
                    }
                };
                main_body = main_body.replacen(full.as_str(), &replacement, 1);
            }
        }

        let (explicit_role, text) = detect_explicit_role(&strip_xml_tags(&main_body));
        if text.is_empty() && translation_text.is_none() && roman_text.is_none() {
            continue;
        }

        lines.push(ParsedLine {
            start_ms,
            end_ms,
            text,
            words: None,
            translated_text: translation_text,
            roman_text,
            source_format: ParsedLineSourceFormat::Ttml,
            source_index: index as f64,
            explicit_role,
            speaker: None,
            is_bg: false,
            is_duet: false,
            is_duet_partner: false,
        });
    }

    lines
}

pub fn parse_manual_lrc_like(raw: &str) -> Vec<ParsedLine> {
    let mut lines = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(parsed) = parse_enhanced_lrc_line(trimmed, index) {
            lines.push(parsed);
            continue;
        }

        lines.extend(parse_plain_lrc_line(trimmed, index));
    }

    finalize_lrc_blank_lines(lines)
}

/// 把主歌词 XML 尾部的译文 LRC 行按时间戳就近关联到主行 translated_text
/// （QQ/Baka 链路：解密 QRC XML + 插件译文 LRC 拼成一份 raw）。仅填空位不
/// 覆盖已有翻译；时间差超过 2s 视为对不上、丢弃。
pub fn attach_lrc_translation_lines(lines: &mut [ParsedLine], tail: &str) {
    let translation_lines = parse_manual_lrc_like(tail);
    if translation_lines.is_empty() || lines.is_empty() {
        return;
    }
    for translation in &translation_lines {
        let text = translation.text.trim();
        if text.is_empty() {
            continue;
        }
        let mut best: Option<(usize, i64)> = None;
        for (index, line) in lines.iter().enumerate() {
            let delta = (line.start_ms as i64 - translation.start_ms as i64).abs();
            if delta > 2000 {
                continue;
            }
            if best
                .map(|(_, best_delta)| delta < best_delta)
                .unwrap_or(true)
            {
                best = Some((index, delta));
            }
        }
        if let Some((index, _)) = best {
            let line = &mut lines[index];
            let is_empty = line
                .translated_text
                .as_deref()
                .map(str::trim)
                .map(str::is_empty)
                .unwrap_or(true);
            if is_empty {
                line.translated_text = Some(text.to_string());
            }
        }
    }
}

pub fn collect_candidate(
    candidates: &mut Vec<ParserCandidate>,
    source: ParsedLineSourceFormat,
    mut lines: Vec<ParsedLine>,
) {
    if lines.is_empty() {
        return;
    }

    normalize_end_times(&mut lines);
    let candidate_source = if lines
        .iter()
        .any(|line| line.source_format == ParsedLineSourceFormat::EnhancedLrc)
    {
        // parse_manual_lrc_like 可以同时解析普通 LRC 与 LX 构建出的 Enhanced LRC。
        // 只要其中包含逐字 Enhanced LRC 行，候选排序就应按 EnhancedLrc 优先级参与竞争，
        // 否则可能被 eslrc/lrc 候选抢走，导致前端拿不到稳定的 words。
        ParsedLineSourceFormat::EnhancedLrc
    } else {
        source
    };
    candidates.push(ParserCandidate {
        source: candidate_source,
        lines,
    });
}

pub fn parse_raw_lyrics(raw: &str) -> Vec<ParsedLine> {
    let normalized = preprocess_lyrics_text(raw);

    let mut candidates = Vec::new();

    if normalized.contains("<tt") {
        collect_candidate(
            &mut candidates,
            ParsedLineSourceFormat::Ttml,
            parse_ttml(&normalized),
        );
    }

    let lower = normalized.to_ascii_lowercase();
    if lower.contains("[lyricify quick export]") || lower.contains("[type:lyricifylines]") {
        collect_candidate(
            &mut candidates,
            ParsedLineSourceFormat::Lrc,
            parse_lqe_like(&normalized),
        );
    }

    let compact_hex = normalized.split_whitespace().collect::<String>();
    if compact_hex.len() > 64
        && compact_hex.len() % 2 == 0
        && compact_hex.chars().all(|ch| ch.is_ascii_hexdigit())
    {
        collect_candidate(
            &mut candidates,
            ParsedLineSourceFormat::Qrc,
            parse_qrc(&decrypt_qrc_hex(&compact_hex))
                .iter()
                .enumerate()
                .filter_map(|(index, line)| {
                    prepare_source_line(line, ParsedLineSourceFormat::Qrc, index)
                })
                .collect(),
        );
    }

    collect_candidate(
        &mut candidates,
        ParsedLineSourceFormat::Yrc,
        parse_netease_json_word_lrc(&normalized),
    );

    collect_candidate(
        &mut candidates,
        ParsedLineSourceFormat::Yrc,
        parse_yrc(&normalized)
            .iter()
            .enumerate()
            .filter_map(|(index, line)| {
                prepare_source_line(line, ParsedLineSourceFormat::Yrc, index)
            })
            .collect(),
    );

    let mut qrc_candidate = parse_qrc(&normalized)
        .iter()
        .enumerate()
        .filter_map(|(index, line)| prepare_source_line(line, ParsedLineSourceFormat::Qrc, index))
        .collect::<Vec<_>>();
    // Baka/插件链路把解密 QRC XML 与插件译文 LRC 拼成一份 raw（同桌面组合）。
    // parse_qrc 只消费 XML，尾部译文 LRC 会被静默丢弃——这里按时间戳把译文
    // 行关联回主行 translated_text（±2s 内就近），译文解析复用行级 LRC 解析
    if !qrc_candidate.is_empty() {
        if let Some(end) = normalized.find("</QrcInfos>") {
            let tail = &normalized[end + "</QrcInfos>".len()..];
            attach_lrc_translation_lines(&mut qrc_candidate, tail);
        }
    }
    collect_candidate(&mut candidates, ParsedLineSourceFormat::Qrc, qrc_candidate);

    collect_candidate(
        &mut candidates,
        ParsedLineSourceFormat::Lys,
        parse_lys(&normalized)
            .iter()
            .enumerate()
            .filter_map(|(index, line)| {
                prepare_source_line(line, ParsedLineSourceFormat::Lys, index)
            })
            .collect(),
    );

    collect_candidate(
        &mut candidates,
        ParsedLineSourceFormat::Eslrc,
        parse_eslrc(&normalize_eslrc_source(&normalized))
            .iter()
            .enumerate()
            .filter_map(|(index, line)| {
                prepare_source_line(line, ParsedLineSourceFormat::Eslrc, index)
            })
            .collect(),
    );

    collect_candidate(
        &mut candidates,
        ParsedLineSourceFormat::Lrc,
        parse_manual_lrc_like(&normalized),
    );

    candidates.sort_by(compare_parser_candidates);
    let mut lines = candidates
        .into_iter()
        .next()
        .map(|candidate| candidate.lines)
        .unwrap_or_default();

    // 若没有任何带时间戳的候选，兜底按纯文本逐行合成均匀时间戳，保证歌词仍可展示。
    if lines.is_empty() {
        lines = synthesize_plain_text_lines(&normalized);
    }

    annotate_line_vocals(&mut lines);
    apply_lyrics_offset(&mut lines, extract_lyrics_meta(&normalized).offset_ms);
    lines
}

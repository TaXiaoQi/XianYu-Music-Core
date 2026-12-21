use super::*;

pub fn is_latin_char(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || matches!(
            ch as u32,
            0x00C0..=0x00FF | 0x0100..=0x017F | 0x0180..=0x024F | 0x1E00..=0x1EFF
        )
}

pub fn is_kana_char(ch: char) -> bool {
    matches!(ch as u32, 0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F)
}

pub fn is_hangul_char(ch: char) -> bool {
    matches!(ch as u32, 0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F)
}

pub fn is_han_char(ch: char) -> bool {
    matches!(ch as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

pub fn resolve_dominant_script(
    latin_count: u32,
    han_count: u32,
    kana_count: u32,
    hangul_count: u32,
) -> DominantScript {
    let total = latin_count + han_count + kana_count + hangul_count;
    if total == 0 {
        return DominantScript::Other;
    }

    let mut counts = vec![
        (DominantScript::Latin, latin_count),
        (DominantScript::Han, han_count),
        (DominantScript::Kana, kana_count),
        (DominantScript::Hangul, hangul_count),
    ];
    counts.sort_by(|left, right| right.1.cmp(&left.1));

    let dominant = counts[0].0.clone();
    let dominant_count = counts[0].1;
    let secondary_count = counts.get(1).map(|item| item.1).unwrap_or(0);

    if secondary_count > 0 && (dominant_count as f64 / total as f64) < 0.7 {
        return DominantScript::Mixed;
    }

    dominant
}

pub fn get_line_script_profile(text: &str) -> LineScriptProfile {
    let mut latin_count = 0;
    let mut han_count = 0;
    let mut kana_count = 0;
    let mut hangul_count = 0;

    for ch in text.chars() {
        if is_latin_char(ch) {
            latin_count += 1;
        } else if is_kana_char(ch) {
            kana_count += 1;
        } else if is_hangul_char(ch) {
            hangul_count += 1;
        } else if is_han_char(ch) {
            han_count += 1;
        }
    }

    let dominant_script = resolve_dominant_script(latin_count, han_count, kana_count, hangul_count);

    LineScriptProfile {
        latin_count,
        han_count,
        kana_count,
        hangul_count,
        dominant_script,
    }
}

pub fn is_japanese_like(profile: &LineScriptProfile) -> bool {
    profile.kana_count > 0 && profile.hangul_count == 0
}

pub fn same_script_family(left: &DominantScript, right: &DominantScript) -> bool {
    let family = |script: &DominantScript| match script {
        DominantScript::Latin => "latin",
        DominantScript::Han | DominantScript::Kana | DominantScript::Mixed => "cjk",
        DominantScript::Hangul => "hangul",
        DominantScript::Other => "other",
    };

    family(left) == family(right)
}

pub fn track_has_japanese_like_lines(track: &LyricTrack) -> bool {
    track
        .lines
        .iter()
        .any(|line| is_japanese_like(&line.script_profile))
}

pub fn map_track_source_format(source_format: &ParsedLineSourceFormat) -> LyricTrackSourceFormat {
    match source_format {
        ParsedLineSourceFormat::Lrc => LyricTrackSourceFormat::Lrc,
        ParsedLineSourceFormat::EnhancedLrc => LyricTrackSourceFormat::EnhancedLrc,
        ParsedLineSourceFormat::Eslrc => LyricTrackSourceFormat::Eslrc,
        ParsedLineSourceFormat::Yrc => LyricTrackSourceFormat::Yrc,
        ParsedLineSourceFormat::Qrc => LyricTrackSourceFormat::Qrc,
        ParsedLineSourceFormat::Lys => LyricTrackSourceFormat::Lys,
        ParsedLineSourceFormat::Ttml => LyricTrackSourceFormat::Ttml,
    }
}

pub fn compare_source_index(left: f64, right: f64) -> Ordering {
    left.partial_cmp(&right).unwrap_or(Ordering::Equal)
}

pub fn sort_parsed_lines(lines: &mut [ParsedLine]) {
    lines.sort_by(|left, right| {
        left.start_ms
            .cmp(&right.start_ms)
            .then_with(|| compare_source_index(left.source_index, right.source_index))
            .then_with(|| left.end_ms.cmp(&right.end_ms))
    });
}

/// 收尾规整（对齐桌面端 normalize_row_ends）：行结束时间不得早于行开始；
/// LRC 默认 5s 结束与下一行起点取大者；显式给出的结束时间（LQE/LYL 等）原样保留。
pub fn normalize_end_times(lines: &mut [ParsedLine]) {
    sort_parsed_lines(lines);

    for index in 0..lines.len() {
        let current_start = lines[index].start_ms;
        let next_start = lines.get(index + 1).map(|line| line.start_ms);
        let natural_end = next_start.unwrap_or(current_start.saturating_add(5000));
        if lines[index].source_format == ParsedLineSourceFormat::Lrc
            && lines[index].end_ms == current_start.saturating_add(5000)
        {
            lines[index].end_ms = lines[index].end_ms.max(current_start.max(natural_end));
        } else if lines[index].end_ms <= current_start {
            lines[index].end_ms = natural_end.max(current_start);
        }
    }
}

pub fn parser_priority(source_format: &ParsedLineSourceFormat) -> i32 {
    match source_format {
        ParsedLineSourceFormat::EnhancedLrc => 6,
        ParsedLineSourceFormat::Ttml => 5,
        ParsedLineSourceFormat::Yrc => 4,
        ParsedLineSourceFormat::Qrc => 3,
        ParsedLineSourceFormat::Lys => 2,
        ParsedLineSourceFormat::Eslrc => 1,
        ParsedLineSourceFormat::Lrc => 0,
    }
}

pub fn score_prepared_lines(lines: &[ParsedLine]) -> i32 {
    lines.iter().fold(0, |score, line| {
        score
            + if line
                .words
                .as_ref()
                .map(|words| !words.is_empty())
                .unwrap_or(false)
            {
                2
            } else {
                0
            }
            + if line
                .translated_text
                .as_ref()
                .map(|text| !text.is_empty())
                .unwrap_or(false)
            {
                1
            } else {
                0
            }
            + if line
                .roman_text
                .as_ref()
                .map(|text| !text.is_empty())
                .unwrap_or(false)
            {
                1
            } else {
                0
            }
    })
}

pub fn compare_parser_candidates(left: &ParserCandidate, right: &ParserCandidate) -> Ordering {
    score_prepared_lines(&right.lines)
        .cmp(&score_prepared_lines(&left.lines))
        .then_with(|| right.lines.len().cmp(&left.lines.len()))
        .then_with(|| parser_priority(&right.source).cmp(&parser_priority(&left.source)))
}

pub fn detect_explicit_role(text: &str) -> (Option<ExplicitLineRole>, String) {
    let trimmed = sanitize_line_text(text);
    if trimmed.is_empty() {
        return (None, trimmed);
    }

    let lowered = trimmed.to_lowercase();
    let translation_prefixes = [
        "[tr]",
        "[trans]",
        "[translation]",
        "翻译:",
        "翻译：",
        "译文:",
        "译文：",
        "【翻译】",
        "【译文】",
    ];
    for prefix in translation_prefixes {
        if lowered.starts_with(&prefix.to_lowercase()) {
            let normalized = sanitize_line_text(&trimmed[prefix.len()..]);
            return (Some(ExplicitLineRole::Translation), normalized);
        }
    }

    let roman_prefixes = [
        "[roma]",
        "[romaji]",
        "[roman]",
        "罗马音:",
        "罗马音：",
        "罗马字:",
        "罗马字：",
        "音译:",
        "音译：",
        "【罗马音】",
        "【罗马字】",
        "【音译】",
    ];
    for prefix in roman_prefixes {
        if lowered.starts_with(&prefix.to_lowercase()) {
            let normalized = sanitize_line_text(&trimmed[prefix.len()..]);
            return (Some(ExplicitLineRole::Roman), normalized);
        }
    }

    (None, trimmed)
}

pub fn to_safe_ms(value: u64, fallback: u32) -> u32 {
    value
        .try_into()
        .ok()
        .filter(|value| *value <= 60_039_999)
        .unwrap_or(fallback)
}

pub fn prepare_source_line(
    line: &SourceLine,
    source_format: ParsedLineSourceFormat,
    source_index: usize,
) -> Option<ParsedLine> {
    let fallback_start_ms = to_safe_ms(line.start_time, 0);
    let fallback_end_ms = to_safe_ms(
        line.end_time,
        fallback_start_ms
            .saturating_add(500)
            .max(fallback_start_ms + 80),
    )
    .max(fallback_start_ms);

    let mut words = line
        .words
        .iter()
        .filter_map(|word| {
            let text = sanitize_word_text(word.word.as_str());
            if text.is_empty() {
                return None;
            }

            let start_ms = to_safe_ms(word.start_time, fallback_start_ms);
            let end_ms = to_safe_ms(word.end_time, fallback_end_ms).max(start_ms);

            Some(ParsedWord {
                text,
                start_ms,
                end_ms,
                roman_text: None,
            })
        })
        .collect::<Vec<_>>();
    words.sort_by(|left, right| left.start_ms.cmp(&right.start_ms));

    let raw_text_source = if !line.words.is_empty() {
        line.words
            .iter()
            .map(|word| word.word.as_str())
            .collect::<String>()
    } else {
        words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<String>()
    };
    let raw_text = sanitize_line_text(&raw_text_source);
    let (explicit_role, text) = detect_explicit_role(&raw_text);
    let translated_text = sanitize_line_text(line.translated_lyric.as_str());
    let roman_text = sanitize_line_text(line.roman_lyric.as_str());

    if text.is_empty() && translated_text.is_empty() && roman_text.is_empty() && words.is_empty() {
        return None;
    }
    // 纯分隔行（///、--- 之类）没有信息量，直接丢弃（对齐桌面端）。
    let divider_only = text.chars().all(|c| {
        c == '/' || c == '\\' || c == '_' || c == '-' || c == '—' || c == '–' || c.is_whitespace()
    });
    if divider_only && translated_text.is_empty() && roman_text.is_empty() {
        return None;
    }

    let first_word_start_ms = words
        .first()
        .map(|word| word.start_ms)
        .unwrap_or(fallback_start_ms);
    let last_word_end_ms = words
        .last()
        .map(|word| word.end_ms)
        .unwrap_or(fallback_end_ms);

    Some(ParsedLine {
        start_ms: to_safe_ms(line.start_time, first_word_start_ms),
        end_ms: to_safe_ms(line.end_time, last_word_end_ms)
            .max(first_word_start_ms)
            .max(last_word_end_ms),
        text,
        words: if words.is_empty() { None } else { Some(words) },
        translated_text: if translated_text.is_empty() {
            None
        } else {
            Some(translated_text)
        },
        roman_text: if roman_text.is_empty() {
            None
        } else {
            Some(roman_text)
        },
        source_format,
        source_index: source_index as f64,
        explicit_role,
        speaker: None,
        is_bg: false,
        is_duet: false,
        is_duet_partner: false,
    })
}

pub fn collect_markers(text: &str, open: char, close: char) -> Vec<(usize, usize, u32)> {
    let mut result = Vec::new();
    let mut index = 0usize;

    while index < text.len() {
        if text[index..].starts_with(open) {
            if let Some(relative_end) = text[index + open.len_utf8()..].find(close) {
                let end = index + open.len_utf8() + relative_end;
                let raw = &text[index + open.len_utf8()..end];
                if let Some(timestamp) = parse_timestamp_to_ms(raw) {
                    result.push((index, end + close.len_utf8(), timestamp));
                    index = end + close.len_utf8();
                    continue;
                }
            }
        }

        if let Some(ch) = text[index..].chars().next() {
            index += ch.len_utf8();
        } else {
            break;
        }
    }

    result
}

pub fn parse_inline_square_timed_line(line: &str, source_index: usize) -> Option<ParsedLine> {
    let markers = collect_markers(line, '[', ']');
    if markers.len() < 2 {
        return None;
    }

    let words = markers
        .windows(2)
        .filter_map(|window| {
            let (_, current_end, current_start_ms) = window[0];
            let (next_start, _, next_start_ms) = window[1];
            let segment = &line[current_end..next_start];
            if segment.is_empty() {
                return None;
            }

            let text = sanitize_word_text(segment);
            if text.is_empty() {
                return None;
            }

            Some(ParsedWord {
                text,
                start_ms: current_start_ms,
                end_ms: next_start_ms.max(current_start_ms),
                roman_text: None,
            })
        })
        .collect::<Vec<_>>();

    if words.is_empty() {
        return None;
    }

    let text = sanitize_line_text(
        &words
            .iter()
            .map(|word| word.text.clone())
            .collect::<String>(),
    );
    if text.is_empty() {
        return None;
    }

    let (explicit_role, normalized_text) = detect_explicit_role(&text);
    let first_start = words.first()?.start_ms;
    let last_end = markers.last().map(|marker| marker.2).unwrap_or(first_start);

    Some(ParsedLine {
        start_ms: first_start,
        end_ms: last_end.max(first_start),
        text: normalized_text,
        words: Some(words),
        translated_text: None,
        roman_text: None,
        source_format: ParsedLineSourceFormat::Eslrc,
        source_index: source_index as f64,
        explicit_role,
        speaker: None,
        is_bg: false,
        is_duet: false,
        is_duet_partner: false,
    })
}

/// `[t]词(s,d)词(s,d)`：圆括号内为相对行首的相对起点与时长（对齐桌面端
/// line_from_paren_word_marks，桌面端归入 Eslrc 逐字源）。
pub fn parse_paren_word_marks_line(line: &str, source_index: usize) -> Option<ParsedLine> {
    static PAREN_WORD_RE: OnceLock<Regex> = OnceLock::new();
    let re = PAREN_WORD_RE.get_or_init(|| {
        Regex::new(r"([^()]*)\((\d+),(\d+)(?:,\d+)?\)").expect("内置静态正则必须可编译")
    });

    let marks = collect_markers(line, '[', ']');
    let (_, body_from, line_start) = *marks.first()?;
    let body = &line[body_from..];
    if !body.contains('(') || !body.contains(')') {
        return None;
    }

    let mut words = Vec::new();
    for caps in re.captures_iter(body) {
        let text = sanitize_word_text(&caps[1]);
        if text.is_empty() {
            continue;
        }
        let relative_start: u32 = caps[2].parse().unwrap_or(0);
        let duration: u32 = caps[3].parse().unwrap_or(0);
        let start_ms = line_start.saturating_add(relative_start);
        words.push(ParsedWord {
            text,
            start_ms,
            end_ms: start_ms.saturating_add(duration),
            roman_text: None,
        });
    }
    if words.is_empty() {
        return None;
    }

    let joined = sanitize_line_text(
        &words
            .iter()
            .map(|word| word.text.clone())
            .collect::<String>(),
    );
    if joined.is_empty() {
        return None;
    }
    let (explicit_role, text) = detect_explicit_role(&joined);
    let head_start = words.first()?.start_ms;
    let tail_ms = words.last().map(|word| word.end_ms).unwrap_or(head_start);

    Some(ParsedLine {
        start_ms: head_start,
        end_ms: tail_ms.max(head_start),
        text,
        words: Some(words),
        translated_text: None,
        roman_text: None,
        source_format: ParsedLineSourceFormat::Eslrc,
        source_index: source_index as f64,
        explicit_role,
        speaker: None,
        is_bg: false,
        is_duet: false,
        is_duet_partner: false,
    })
}

/// 判定词内尖括号时间是否为相对行首的偏移（与桌面端同规则）：
/// 首词几乎为 0，或全部词时间远小于行起点时视为相对偏移。
pub fn should_use_relative_angle_word_time(line_start_ms: u32, word_times: &[u32]) -> bool {
    if line_start_ms == 0 || word_times.is_empty() {
        return false;
    }
    let first = word_times[0];
    let last = *word_times
        .last()
        .expect("word_times non-empty checked above");
    first <= 10 || (first + 500 < line_start_ms && last < line_start_ms + 500)
}

pub fn parse_enhanced_lrc_line(line: &str, source_index: usize) -> Option<ParsedLine> {
    let leading = collect_markers(line, '[', ']');
    let (_, body_start, line_start_ms) = *leading.first()?;
    let body = &line[body_start..];
    let mut markers = collect_markers(body, '<', '>');
    if markers.is_empty() {
        return None;
    }

    // lrc-a2（anime 等源）的词内尖括号时间可能是相对行首的偏移（如 <00:00.16>），
    // 误当绝对时间会把整行词时间塌缩到歌曲开头，导致歌词整体错位。
    // 与桌面端同规则：词时间远小于行起点时按相对偏移加回行起点。
    let word_times = markers.iter().map(|marker| marker.2).collect::<Vec<_>>();
    if should_use_relative_angle_word_time(line_start_ms, &word_times) {
        for marker in markers.iter_mut() {
            marker.2 = marker.2.saturating_add(line_start_ms);
        }
    }

    if !body[..markers[0].0].trim().is_empty() {
        return None;
    }

    let mut words = Vec::new();
    for window in markers.windows(2) {
        let (_, current_end, current_start_ms) = window[0];
        let (next_start, _, next_start_ms) = window[1];
        let segment = &body[current_end..next_start];
        if segment.is_empty() {
            continue;
        }

        let text = sanitize_word_text(segment);
        if text.is_empty() {
            continue;
        }

        words.push(ParsedWord {
            text,
            start_ms: current_start_ms,
            end_ms: next_start_ms.max(current_start_ms),
            roman_text: None,
        });
    }

    // kw/wy 等源转换的 Enhanced LRC 末 marker 之后仍带最后一个词的文本
    // （如 …<00:24.52>咖<00:24.61>啡），windows(2) 覆盖不到它，须单独补收。
    if let Some((_, last_marker_end, last_start_ms)) = markers.last().copied() {
        let trailing_text = sanitize_word_text(&body[last_marker_end..]);
        if !trailing_text.is_empty() {
            words.push(ParsedWord {
                text: trailing_text,
                start_ms: last_start_ms,
                end_ms: last_start_ms + ENHANCED_TRAILING_WORD_DURATION_MS,
                roman_text: None,
            });
        }
    }

    if words.is_empty() {
        return None;
    }

    let text = sanitize_line_text(
        &words
            .iter()
            .map(|word| word.text.clone())
            .collect::<String>(),
    );
    let (explicit_role, normalized_text) = detect_explicit_role(&text);
    let last_word_end = words
        .last()
        .map(|word| word.end_ms)
        .unwrap_or(line_start_ms);
    let end_ms = markers
        .last()
        .map(|marker| marker.2)
        .unwrap_or(line_start_ms)
        .max(last_word_end);

    Some(ParsedLine {
        start_ms: line_start_ms,
        end_ms: end_ms.max(line_start_ms),
        text: normalized_text,
        words: Some(words),
        translated_text: None,
        roman_text: None,
        source_format: ParsedLineSourceFormat::EnhancedLrc,
        source_index: source_index as f64,
        explicit_role,
        speaker: None,
        is_bg: false,
        is_duet: false,
        is_duet_partner: false,
    })
}

pub fn parse_plain_lrc_line(line: &str, source_index: usize) -> Vec<ParsedLine> {
    let markers = collect_markers(line, '[', ']');
    if markers.is_empty() {
        return Vec::new();
    }

    let mut leading = Vec::new();
    let mut current_expected = 0usize;
    for marker in &markers {
        if marker.0 != current_expected {
            break;
        }
        leading.push(*marker);
        current_expected = marker.1;
    }

    if leading.is_empty() {
        return Vec::new();
    }

    let body = &line[current_expected..];
    if body.contains('<') && body.contains('>') {
        if let Some(parsed) = parse_enhanced_lrc_line(line, source_index) {
            return vec![parsed];
        }
    }

    if body.contains('[') && body.contains(']') {
        if let Some(parsed) = parse_inline_square_timed_line(line, source_index) {
            return vec![parsed];
        }
    }
    if body.contains('(') && body.contains(')') {
        if let Some(parsed) = parse_paren_word_marks_line(line, source_index) {
            return vec![parsed];
        }
    }

    let (explicit_role, normalized_text) = detect_explicit_role(body);
    if normalized_text.is_empty() {
        // 空文本时间行（间奏占位）保留给 finalize_lrc_blank_lines 作为收尾标记，
        // 其 start == end，由收尾逻辑决定是否顶到上一行结束时间（对齐桌面端）。
        return leading
            .into_iter()
            .enumerate()
            .map(|(offset, (_, _, start_ms))| ParsedLine {
                start_ms,
                end_ms: start_ms,
                text: String::new(),
                words: None,
                translated_text: None,
                roman_text: None,
                source_format: ParsedLineSourceFormat::Lrc,
                source_index: source_index as f64 + (offset as f64 * 0.001),
                explicit_role: None,
                speaker: None,
                is_bg: false,
                is_duet: false,
                is_duet_partner: false,
            })
            .collect();
    }

    leading
        .into_iter()
        .enumerate()
        .map(|(offset, (_, _, start_ms))| ParsedLine {
            start_ms,
            end_ms: start_ms.saturating_add(5000),
            text: normalized_text.clone(),
            words: None,
            translated_text: None,
            roman_text: None,
            source_format: ParsedLineSourceFormat::Lrc,
            source_index: source_index as f64 + (offset as f64 * 0.001),
            explicit_role: explicit_role.clone(),
            speaker: None,
            is_bg: false,
            is_duet: false,
            is_duet_partner: false,
        })
        .collect()
}

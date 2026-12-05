// lyric_line.rs - 逐字时间标签 → 增强型 LRC 歌词行归一（单点实现）。
//
// 基准：Desktop src/services/domain/pluginLyricsBuilder.ts 与 lxLyricsBuilder.ts。
// 两个 TS 构建器的逐字转换引擎逐行一致，仅有两处有意差异（见下「两端差异」），
// 本模块以模式参数单点化；行级输出均为 `[mm:ss.mmm]<mm:ss.mmm>字…` 增强行。
//
// 两端差异矩阵（TS 原文对照）：
// 1) kuwo 模式逐字起点：lxLyricsBuilder `wordStartMs += lineStartMs ?? 0`
//    （逐字时间叠加行起始时间）；pluginLyricsBuilder 不叠加（裸八进制解码值）。
// 2) 分隔占位行：lxLyricsBuilder 跳过纯分隔线（仅含 / \ _ - — – 的行）；
//    pluginLyricsBuilder 保留。
// 其余（LRC_LINE_TIMESTAMP_PATTERN、`<start,duration>` 逐字正则、kuwo 八进制
// 偏移探测、行归一选择评分、KRC `(start,duration)` 双模式评分）两端逐字一致。
// 两份 TS 均无行去重规则（原文无），保持一致不引入。

use regex::Regex;
use std::sync::OnceLock;

/// 归一后的歌词行：行起始毫秒 + 行文本（保留行内 `<mm:ss.mmm>` 逐字标记）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
}

/// `[mm:ss(.frac)]` 行时间戳：`^\[(\d+:\d{2}(?:\.\d+)?)](.*)$`
fn lrc_line_timestamp_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\[(\d+:\d{2}(?:\.\d+)?)\](.*)$").unwrap())
}

/// 行内增强时间戳 `<\d+:\d{2}(?:\.\d+)?>`
fn enhanced_timestamp_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<\d+:\d{2}(?:\.\d+)?>").unwrap())
}

/// lx/kuwo 逐字标记 `<(-?\d+),(-?\d+)(?:,-?\d+)?>`
fn lx_word_time_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<(-?\d+),(-?\d+)(?:,-?\d+)?>").unwrap())
}

/// 酷狗 krc 行头 `^\[(\d+),(\d+)](.*)$`
fn krc_line_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\[(\d+),(\d+)\](.*)$").unwrap())
}

/// 酷狗 krc 逐字标记 `\((-?\d+),(-?\d+)(?:,-?\d+)?\)`
fn krc_word_time_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\((-?\d+),(-?\d+)(?:,-?\d+)?\)").unwrap())
}

/// kuwo 偏移标签 `^\[kuwo:\s*(\S+)\s*]`（大小写不敏感）
fn kuwo_tag_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^\[kuwo:\s*(\S+)\s*\]").unwrap())
}

/// 纯分隔占位行（仅 / \ _ - — – 与空白）
fn separator_line_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*[/\\_\-—–]+\s*$").unwrap())
}

/// krc 形态探测：任一行含 `[n,d]` 行头且同行有 `(a,b)` 逐字标记。
pub fn is_kugou_krc_like(content: &str) -> bool {
    let line_re = krc_line_pattern();
    let word_re = krc_word_time_pattern();
    for line in content.lines() {
        let line = line.trim();
        if let Some(m) = line_re.captures(line) {
            if word_re.is_match(&m[3]) {
                return true;
            }
        }
    }
    false
}

/// "mm:ss(.frac)" → 毫秒。秒 ≥60 视为非法（对齐 TS parseTimestampToMs）。
fn parse_timestamp_to_ms(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    let (min, rest) = raw.split_once(':')?;
    let (sec, frac) = match rest.split_once('.') {
        Some((s, f)) => (s, f),
        None => (rest, ""),
    };
    if sec.len() != 2 || !sec.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !min.bytes().all(|b| b.is_ascii_digit()) || min.is_empty() {
        return None;
    }
    // TS：frac.padEnd(3,'0').slice(0,3)，多余位截断、不足位补零。
    let mut frac3 = frac.chars().take(3).collect::<String>();
    while frac3.len() < 3 {
        frac3.push('0');
    }
    if !frac3.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let minutes: i64 = min.parse().ok()?;
    let seconds: i64 = sec.parse().ok()?;
    if seconds >= 60 {
        return None;
    }
    let millis: i64 = if frac3.is_empty() { 0 } else { frac3.parse().ok()? };
    Some(minutes * 60_000 + seconds * 1000 + millis)
}

/// 毫秒 → "mm:ss.mmm"（分钟两位起，可超长；负值钳 0）。
fn ms_to_timestamp(ms: i64) -> String {
    let safe = ms.max(0);
    let minutes = safe / 60_000;
    let seconds = (safe / 1000) % 60;
    let millis = safe % 1000;
    format!("{minutes:02}:{seconds:02}.{millis:03}")
}

#[derive(Debug, Clone, Copy)]
struct WordTimeEntry {
    /// 标记起始字节偏移（body 内）。
    index: usize,
    /// 标记结束字节偏移。
    end_index: usize,
    start_ms: i64,
    end_ms: i64,
}

/// 逐字时间归一：非负起点、单调不减、end ≥ start（对齐 normalizeEntriesForEnhanced）。
fn normalize_entries(entries: &[WordTimeEntry]) -> Vec<WordTimeEntry> {
    let mut previous_start = 0i64;
    entries
        .iter()
        .enumerate()
        .map(|(index, e)| {
            let start_ms = if index == 0 {
                e.start_ms.max(0)
            } else {
                e.start_ms.max(previous_start)
            };
            let end_ms = e.end_ms.max(start_ms);
            previous_start = start_ms;
            WordTimeEntry { index: e.index, end_index: e.end_index, start_ms, end_ms }
        })
        .collect()
}

/// 增强行体构造：首个标记前有正文时保留前缀尾巴，否则按标记切分逐字文本，
/// 行尾补最后一个字的结束时间戳（对齐 buildEnhancedBody）。
fn build_enhanced_body(body: &str, entries: &[WordTimeEntry]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut converted = String::new();
    let first = entries[0];
    let has_text_before_first = body[..first.index].trim().len() > 0;
    if has_text_before_first {
        let mut last_end = 0usize;
        for e in entries {
            let text = &body[last_end..e.index];
            if !text.is_empty() {
                converted.push_str(&format!("<{}>", ms_to_timestamp(e.start_ms)));
                converted.push_str(text);
            }
            last_end = e.end_index;
        }
        let tail = &body[last_end..];
        if !tail.is_empty() {
            converted.push_str(tail);
        }
    } else {
        for (i, e) in entries.iter().enumerate() {
            let text_start = e.end_index;
            let text_end = entries.get(i + 1).map(|n| n.index).unwrap_or(body.len());
            let text = &body[text_start..text_end];
            if !text.is_empty() {
                converted.push_str(&format!("<{}>", ms_to_timestamp(e.start_ms)));
                converted.push_str(text);
            }
        }
    }
    converted.push_str(&format!(
        "<{}>",
        ms_to_timestamp(entries[entries.len() - 1].end_ms)
    ));
    converted
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WtMode {
    /// 行内相对：wordStart = lineStart + a。
    Relative,
    /// 酷我八进制解码：wordStart = |floor((a+b)/(off1*2))| (+ lineStart，仅 lx 语义)。
    Kuwo,
}

#[derive(Debug, Clone)]
struct WtCandidate {
    entries: Vec<WordTimeEntry>,
    score: i64,
}

/// lx/kuwo 逐字候选构造 + 评分（无效/回退/负起点惩罚 + 行距离），对齐
/// buildWordTimeCandidate。`kuwo_adds_line_start` 为两端差异点 1 的开关。
fn build_wt_candidate(
    word_times: &[(usize, usize, i64, i64)],
    line_start_ms: Option<i64>,
    mode: WtMode,
    kuwo_offset: i64,
    kuwo_offset2: i64,
    kuwo_adds_line_start: bool,
) -> Option<WtCandidate> {
    if mode == WtMode::Relative && line_start_ms.is_none() {
        return None;
    }
    if mode == WtMode::Kuwo && (kuwo_offset <= 0 || kuwo_offset2 <= 0) {
        return None;
    }
    let mut entries: Vec<WordTimeEntry> = Vec::new();
    let mut invalid_count = 0i64;
    let mut backward_count = 0i64;
    let mut previous_start: Option<i64> = None;

    for &(index, end_index, a, b) in word_times {
        let (word_start_ms, word_end_ms) = match mode {
            WtMode::Kuwo => {
                let base = ((a + b) as f64 / (kuwo_offset * 2) as f64)
                    .floor()
                    .abs() as i64;
                let start = base
                    + if kuwo_adds_line_start { line_start_ms.unwrap_or(0) } else { 0 };
                let end = ((a - b) as f64 / (kuwo_offset2 * 2) as f64)
                    .floor()
                    .abs() as i64
                    + start;
                (start, end)
            }
            WtMode::Relative => {
                let start = line_start_ms.unwrap_or(0) + a;
                (start, start + b)
            }
        };
        if word_end_ms < word_start_ms {
            invalid_count += 1;
        }
        if let Some(prev) = previous_start {
            if word_start_ms < prev {
                backward_count += 1;
            }
        }
        previous_start = Some(word_start_ms);
        entries.push(WordTimeEntry { index, end_index, start_ms: word_start_ms, end_ms: word_end_ms });
    }

    if entries.is_empty() {
        return None;
    }
    let first_start = entries[0].start_ms;
    let line_distance = match line_start_ms {
        Some(ls) => (first_start - ls).abs(),
        None => 0,
    };
    let negative_penalty = if entries.iter().any(|e| e.start_ms < 0) { 100_000 } else { 0 };
    let score = invalid_count * 1_000_000
        + backward_count * 100_000
        + negative_penalty
        + line_distance;
    Some(WtCandidate { entries: normalize_entries(&entries), score })
}

/// 双候选择优（TS 顺序 [relative, kuwo]，stable sort ⇒ 同分保留 relative）。
fn select_wt_entries(
    word_times: &[(usize, usize, i64, i64)],
    line_start_ms: Option<i64>,
    force_kuwo: bool,
    kuwo_offset: i64,
    kuwo_offset2: i64,
    kuwo_adds_line_start: bool,
) -> Vec<WordTimeEntry> {
    let kuwo = build_wt_candidate(word_times, line_start_ms, WtMode::Kuwo, kuwo_offset, kuwo_offset2, kuwo_adds_line_start);
    let relative = build_wt_candidate(word_times, line_start_ms, WtMode::Relative, kuwo_offset, kuwo_offset2, kuwo_adds_line_start);
    if force_kuwo || line_start_ms.is_none() {
        return match (kuwo, relative) {
            (Some(k), _) => k.entries,
            (None, Some(r)) => r.entries,
            (None, None) => Vec::new(),
        };
    }
    let mut best: Vec<(i64, Vec<WordTimeEntry>)> = Vec::new();
    // TS 顺序 [relative, kuwo]：同分保留先入的 relative（stable）。
    if let Some(rel) = relative {
        best.push((rel.score, rel.entries));
    }
    if let Some(k) = kuwo {
        best.push((k.score, k.entries));
    }
    best.sort_by_key(|(s, _)| *s);
    best.into_iter().next().map(|(_, e)| e).unwrap_or_default()
}

/// JS parseInt(content, 8) 近似：跳过前导空白后取连续八进制数字（TS parseInt
/// 在首个非法字符处截断；kuwo 标签实为纯数字串，超长/非法输入按 0 处理）。
fn parse_octal_prefix(s: &str) -> i64 {
    let t = s.trim_start_matches(|c: char| c.is_whitespace());
    let digits: String = t.chars().take_while(|c| ('0'..='7').contains(c)).collect();
    if digits.is_empty() {
        return 0;
    }
    i64::from_str_radix(&digits, 8).unwrap_or(0)
}

/// lx/kuwo 逐字歌词 → 增强型 LRC。`adds_line_start`：
/// - false = pluginLyricsBuilder 语义（转插件的 lxlyric 字段）；
/// - true  = lxLyricsBuilder 语义（LX 主链路，kuwo 逐字叠加行起始时间）。
fn convert_lx_lyric_impl(lxlyric: &str, adds_line_start: bool) -> String {
    let lines: Vec<&str> = split_lines(lxlyric);
    let mut result: Vec<String> = Vec::new();
    let mut converted_count = 0usize;

    // 全文扫描 kuwo 偏移标签（后者覆盖前者，对齐 TS 顺序覆盖语义）。
    let mut kuwo_offset = 1i64;
    let mut kuwo_offset2 = 1i64;
    let mut has_kuwo_tag = false;
    for raw in &lines {
        if let Some(m) = kuwo_tag_pattern().captures(raw.trim()) {
            has_kuwo_tag = true;
            let content = m[1].split("][").next().unwrap_or("");
            let value = parse_octal_prefix(content);
            kuwo_offset = (value / 10).max(1);
            kuwo_offset2 = (value % 10).max(1);
        }
    }
    // 无标签时按数值探测：a<-500 或 b<-500 判为酷我源（:200-210）。
    let is_kuwo_source = has_kuwo_tag || lines.iter().any(|l| {
        lx_word_time_pattern()
            .captures_iter(l)
            .any(|c| c[1].parse::<i64>().unwrap_or(0) < -500 || c[2].parse::<i64>().unwrap_or(0) < -500)
    });

    for raw in &lines {
        let line = raw.trim();
        if line.is_empty() || kuwo_tag_pattern().is_match(line) {
            continue;
        }
        // 差异点 2：lx 主链路跳过纯分隔占位行。
        if adds_line_start {
            let body_only = lrc_line_timestamp_pattern()
                .captures(line)
                .map(|c| c[2].trim().to_string())
                .unwrap_or_else(|| line.to_string());
            if separator_line_pattern().is_match(&body_only) {
                continue;
            }
        }
        // 已是增强行（无逐字标记）原样保留。
        if enhanced_timestamp_pattern().is_match(line) && !lx_word_time_pattern().is_match(line) {
            result.push(line.to_string());
            converted_count += 1;
            continue;
        }
        let line_match = lrc_line_timestamp_pattern().captures(line);
        let line_start_str = line_match.as_ref().map(|c| c[1].to_string());
        let line_start_ms = line_start_str.as_deref().and_then(parse_timestamp_to_ms);
        let body: &str = line_match.as_ref().map(|c| &c[2]).unwrap_or(line);
        let word_times: Vec<(usize, usize, i64, i64)> = lx_word_time_pattern()
            .captures_iter(body)
            .map(|c| {
                (
                    c.get(0).unwrap().start(),
                    c.get(0).unwrap().end(),
                    c[1].parse::<i64>().unwrap_or(0),
                    c[2].parse::<i64>().unwrap_or(0),
                )
            })
            .collect();

        if word_times.is_empty() {
            if line_start_str.is_some() && line_start_ms.is_some() {
                result.push(line.to_string());
            }
            continue;
        }
        let entries = select_wt_entries(
            &word_times,
            line_start_ms,
            is_kuwo_source,
            kuwo_offset,
            kuwo_offset2,
            adds_line_start,
        );
        if entries.is_empty() {
            continue;
        }
        let converted_body = build_enhanced_body(body, &entries);
        if converted_body.is_empty() {
            continue;
        }
        let final_start = if line_start_str.is_some() && line_start_ms.is_some() {
            ms_to_timestamp(line_start_ms.unwrap())
        } else {
            ms_to_timestamp(entries[0].start_ms)
        };
        result.push(format!("[{final_start}]{converted_body}"));
        converted_count += 1;
    }

    if converted_count > 0 {
        result.join("\n")
    } else {
        String::new()
    }
}

/// 插件 lxlyric 字段转换（pluginLyricsBuilder 语义：kuwo 不叠加行起始时间、
/// 不跳分隔行）。
pub fn convert_plugin_lx_lyric(lxlyric: &str) -> String {
    convert_lx_lyric_impl(lxlyric, false)
}

/// LX 主链路 lxlyric 转换（lxLyricsBuilder 语义：kuwo 叠加行起始时间、
/// 跳分隔占位行）。
pub fn convert_lx_lyric(lxlyric: &str) -> String {
    convert_lx_lyric_impl(lxlyric, true)
}

/// 酷狗 krc（`[start,duration](a,b)逐字`）→ 增强型 LRC（absolute/relative
/// 双模式评分择优，对齐 convertKugouKrcToEnhancedLrc）。
pub fn convert_kugou_krc(krc: &str) -> String {
    let lines: Vec<&str> = split_lines(krc);
    let mut result: Vec<String> = Vec::new();
    let mut converted_count = 0usize;

    for raw in &lines {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some(lm) = krc_line_pattern().captures(line) else {
            continue;
        };
        let line_start_ms: i64 = lm[1].parse().unwrap_or(0);
        let line_dur_ms: i64 = lm[2].parse().unwrap_or(0);
        let body: &str = &lm[3];
        if body.is_empty() {
            continue;
        }
        let markers: Vec<(usize, usize, i64, i64)> = krc_word_time_pattern()
            .captures_iter(body)
            .map(|c| {
                (
                    c.get(0).unwrap().start(),
                    c.get(0).unwrap().end(),
                    c[1].parse::<i64>().unwrap_or(0),
                    c[2].parse::<i64>().unwrap_or(0),
                )
            })
            .collect();
        if markers.is_empty() {
            continue;
        }

        let absolute = build_krc_word_times(&markers, line_start_ms, true);
        if absolute.is_empty() {
            continue;
        }
        let relative = build_krc_word_times(&markers, line_start_ms, false);
        let absolute_score =
            score_krc_mode(true, &markers, &absolute, line_start_ms, line_dur_ms);
        let relative_score =
            score_krc_mode(false, &markers, &relative, line_start_ms, line_dur_ms);
        // TS：absoluteScore >= relativeScore ? absolute : relative。
        let chosen = if absolute_score >= relative_score { absolute } else { relative };

        let converted_body = build_enhanced_body(body, &chosen);
        if converted_body.is_empty() {
            continue;
        }
        result.push(format!("[{}]{converted_body}", ms_to_timestamp(line_start_ms)));
        converted_count += 1;
    }

    if converted_count > 0 {
        result.join("\n")
    } else {
        String::new()
    }
}

/// krc 逐字条目构造（absolute：offset 即绝对时间；relative：叠加行起始）。
fn build_krc_word_times(
    markers: &[(usize, usize, i64, i64)],
    line_start_ms: i64,
    absolute: bool,
) -> Vec<WordTimeEntry> {
    let mut entries = Vec::new();
    let mut previous_start = i64::MIN;
    for &(index, end_index, offset, duration) in markers {
        let base = if absolute { offset } else { line_start_ms + offset };
        let start_ms = base.max(previous_start);
        let end_ms = start_ms.max(base + duration.max(0));
        previous_start = start_ms;
        entries.push(WordTimeEntry { index, end_index, start_ms, end_ms });
    }
    entries
}

/// krc 模式评分（越界/回退/前置惩罚 + 首标记距离），对齐 scoreKrcMode。
fn score_krc_mode(
    absolute: bool,
    markers: &[(usize, usize, i64, i64)],
    times: &[WordTimeEntry],
    line_start_ms: i64,
    line_dur_ms: i64,
) -> i64 {
    let mut score = 0i64;
    let mut previous_start = i64::MIN;
    let mut backward = 0i64;
    let mut before_line_start = 0i64;
    let mut beyond_window = 0i64;
    for e in times {
        if e.start_ms < previous_start {
            backward += 1;
        }
        previous_start = e.start_ms;
        if e.start_ms < line_start_ms {
            before_line_start += 1;
        }
        if e.start_ms > line_start_ms + line_dur_ms {
            beyond_window += 1;
        }
    }
    score -= before_line_start * 1_000_000;
    score -= beyond_window * 50_000;
    score -= backward * 10_000;
    if let Some(&(_, _, first_offset, _)) = markers.first() {
        score -= if absolute {
            (first_offset - line_start_ms).abs()
        } else {
            first_offset.abs()
        };
    }
    score
}

/// 兼容 \r\n 与 \n 的行切分（TS split(/\r?\n/)）。
fn split_lines(s: &str) -> Vec<&str> {
    s.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect()
}

/// 逐字歌词 → 归一歌词行（行级 API）。
///
/// `source_hint`：`"kugou"`/`"krc"` → krc 转换；`"kuwo"`/`"lx"` → LX 主链路
/// 语义（kuwo 叠加行起始、跳分隔行）；`"plugin"` → 插件语义；空串/未知按
/// 内容自动探测（krc 形态优先，否则插件语义）。
pub fn build_lrc_lines(raw_lyrics: &str, source_hint: &str) -> Vec<LyricLine> {
    let hint = source_hint.trim().to_ascii_lowercase();
    let enhanced = match hint.as_str() {
        "kugou" | "krc" => convert_kugou_krc(raw_lyrics),
        "kuwo" | "lx" => convert_lx_lyric(raw_lyrics),
        "plugin" => convert_plugin_lx_lyric(raw_lyrics),
        _ => {
            if is_kugou_krc_like(raw_lyrics) {
                convert_kugou_krc(raw_lyrics)
            } else {
                convert_plugin_lx_lyric(raw_lyrics)
            }
        }
    };
    if enhanced.is_empty() {
        return Vec::new();
    }
    split_lines(&enhanced)
        .into_iter()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let cap = lrc_line_timestamp_pattern().captures(line)?;
            let time_ms = parse_timestamp_to_ms(&cap[1])?;
            Some(LyricLine { time_ms: time_ms.max(0) as u64, text: cap[2].to_string() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_roundtrip() {
        assert_eq!(parse_timestamp_to_ms("01:02.500"), Some(62_500));
        assert_eq!(parse_timestamp_to_ms("01:02.5"), Some(62_500));
        assert_eq!(parse_timestamp_to_ms("01:02.5678"), Some(62_567)); // 第 4 位截断
        assert_eq!(parse_timestamp_to_ms("01:02"), Some(62_000));
        assert_eq!(parse_timestamp_to_ms("01:60.000"), None); // 秒 ≥60 非法
        assert_eq!(parse_timestamp_to_ms("01:2.000"), None); // 秒须两位
        assert_eq!(ms_to_timestamp(62_500), "01:02.500");
        assert_eq!(ms_to_timestamp(0), "00:00.000");
        assert_eq!(ms_to_timestamp(-5), "00:00.000");
        assert_eq!(ms_to_timestamp(3_723_456), "62:03.456");
    }

    #[test]
    fn lx_relative_word_times() {
        // 相对模式：start=lineStart+a，end=start+b；文本跟在标记之后。
        let out = convert_plugin_lx_lyric("[01:02.500]<0,100>hello");
        assert_eq!(out, "[01:02.500]<01:02.500>hello<01:02.600>");
        // 无逐字标记的纯 LRC 行：TS 原文该分支 push 但不 convertedCount++，
        // 整体 convertedCount==0 → 返回空串（保持一致）。
        let out = convert_plugin_lx_lyric("[00:01.000]纯文本\n无时间行");
        assert_eq!(out, "");
        // 已是增强行原样透传。
        let out = convert_plugin_lx_lyric("[00:01.000]<00:01.000>a<00:01.200>");
        assert_eq!(out, "[00:01.000]<00:01.000>a<00:01.200>");
        // 全部行均不可转换 → 空串（convertedCount==0）。
        assert_eq!(convert_plugin_lx_lyric("随便写写"), "");
    }

    #[test]
    fn kuwo_octal_offsets() {
        // [kuwo: 44] → 八进制 36 → offset=3、offset2=6；
        // kuwo 模式（插件语义，不叠加行起始）：
        // start=|floor((3+9)/6)|=2 → 00:00.002；end=|floor(-6/12)|=floor(-0.5)=-1→abs 1 → 00:00.003。
        let src = "[kuwo: 44]\n[00:10.000]<3,9>ab";
        let out = convert_plugin_lx_lyric(src);
        assert_eq!(out, "[00:10.000]<00:00.002>ab<00:00.003>");
        // lx 主链路语义：叠加行起始 10000 → 10002。
        let out = convert_lx_lyric(src);
        assert_eq!(out, "[00:10.000]<00:10.002>ab<00:10.003>");
        // 无标签时 a<-500 数值探测判为 kuwo（offset 1/1）：
        // start=|floor((-1000+200)/2)|=400；end=|floor(-1200/2)|+400=1000。
        let src = "[00:10.000]<-1000,200>x";
        assert_eq!(convert_plugin_lx_lyric(src), "[00:10.000]<00:00.400>x<00:01.000>");
    }

    #[test]
    fn lx_skips_separator_lines() {
        // 差异点 2：lx 主链路跳过纯分隔行，插件语义保留。
        let src = "[00:01.000]<0,100>a\n[00:02.000]/——/";
        assert_eq!(convert_lx_lyric(src).lines().count(), 1);
        let src2 = "[00:01.000]<0,100>a";
        assert_eq!(
            convert_plugin_lx_lyric(src2),
            "[00:01.000]<00:01.000>a<00:01.100>"
        );
    }

    #[test]
    fn kugou_krc_absolute_preferred_when_markers_match_line() {
        // 首标记 0 与行起始差 1000ms；relative 同值 → 同分取 absolute。
        let out = convert_kugou_krc("[1000,500](0,100)a(100,200)b");
        assert_eq!(
            out,
            "[00:01.000]<00:01.000>a<00:01.100>b<00:01.300>"
        );
        // 非法行 / 无逐字行跳过。
        assert_eq!(convert_kugou_krc("[1000,500]无标记\n垃圾行"), "");
        assert!(!is_kugou_krc_like("[00:01.000]普通 LRC"));
        assert!(is_kugou_krc_like("[1000,500](0,100)a"));
    }

    #[test]
    fn kugou_krc_relative_wins_when_absolute_drifts() {
        // 负首标记 → absolute 起点越行首被重罚，relative（行起始+offset）胜出。
        let out = convert_kugou_krc("[1000,500](-1000,100)a(-900,100)b");
        assert_eq!(
            out,
            "[00:01.000]<00:00.000>a<00:00.100>b<00:00.200>"
        );
    }

    #[test]
    fn build_lrc_lines_routing_and_parsing() {
        let krc = "[1000,500](0,100)a(100,200)b";
        let lines = build_lrc_lines(krc, "kugou");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].time_ms, 1000);
        assert_eq!(lines[0].text, "<00:01.000>a<00:01.100>b<00:01.300>");
        // 自动探测：krc 形态无需 hint。
        assert_eq!(build_lrc_lines(krc, ""), lines);
        // lx hint 路由 LX 语义。
        let lines = build_lrc_lines("[00:10.000]<0,50>嗯", "lx");
        assert_eq!(lines[0].time_ms, 10_000);
        assert_eq!(lines[0].text, "<00:10.000>嗯<00:10.050>");
        // 无可转换内容 → 空。
        assert!(build_lrc_lines("乱七八糟", "lx").is_empty());
    }

    #[test]
    fn entry_candidate_scoring() {
        // 无 kuwo 标签时双候选仍同场竞争：负起点令 relative 记 1M 无效分，
        // kuwo(offset 1/1) 胜出——e1 start=|floor(-150/2)|=75 end=|floor(-50/2)|+75=100；
        // e2 start=|floor(15/2)|=7 回退钳前值 75、end=|floor(5/2)|+7=9 归一钳 start=75。
        let out = convert_plugin_lx_lyric("[00:00.000]<-100,-50>a<10,5>b");
        assert_eq!(out, "[00:00.000]<00:00.075>a<00:00.075>b<00:00.075>");
    }
}

use super::*;

// ==================== 演唱者/和声标注（移植自桌面端 BakaMusic 体系） ====================
pub static CREDIT_LINE_RE: OnceLock<Regex> = OnceLock::new();
pub static NON_SPEAKER_LABEL_RE: OnceLock<Regex> = OnceLock::new();
pub static SPEAKER_PREFIX_RE: OnceLock<Regex> = OnceLock::new();
pub static PARENTHETICAL_VOCAL_RE: OnceLock<Regex> = OnceLock::new();
pub static LQE_LIKE_MARKER_RE: OnceLock<Regex> = OnceLock::new();

/// 制作信息行（作词/作曲/编曲/演唱/混音等），不是可演唱歌词，应排除出主歌词。
pub fn is_credit_line(text: &str) -> bool {
    let re = CREDIT_LINE_RE.get_or_init(|| {
        // 自桌面端 vocal.rs 收敛下沉：覆盖「词/曲」组合变体、主唱/翻译/字幕/
        // 乐器等名单变体，前缀后允许少量缓冲字符（如「作词者：」「原曲：xxx」）
        Regex::new(r"(?i)^(?:(?:作)?词|(?:作)?詞|曲|作曲|编曲|編曲|词曲|詞曲|(?:作)?[词詞]\s*[/、&＆]\s*曲|原唱|演唱|主唱|领唱|領唱|和音|和声|和聲|歌手|歌词|歌詞|制作|製作|出品|发行|發行|策划|策劃|统筹|統籌|监制|監製|导演|導演|混音|母带|母帶|录音|錄音|翻译|翻譯|譯|字幕|后期|後期|压制|壓制|来源|來源|出处|封面|美工|鸣谢|鳴謝|感谢|感謝|宣传|宣傳|赞助|贊助|吉他|贝斯|貝斯|贝司|貝司|鼓|键盘|鍵盤|钢琴|鋼琴|提琴|二胡|琵琶|古筝|古箏|笛子|箫|簫|口琴|萨克斯|薩克斯|小号|小號|长笛|長笛|竖琴|豎琴|lyrics?|lyricist|compos(?:er|ed)|music|arrang(?:er|ement|ed)|produc(?:er|ed|tion)|mix(?:ed|ing)?|master(?:ed|ing)?|record(?:ed|ing)?|vocal(?:s|ist)?|guitar|bass|drums?|piano|keyboard|violin|cello|viola|strings|brass|flute|trumpet|sax(?:ophone)?|translator|subtitle|cover|artwork|design|copyright|staff|pv|mv|movie|video|animation|illustration|illustrator|thanks|written|wrote)[^:：\r\n]{0,4}\s*[:：]").expect("内置静态正则必须可编译")
    });
    re.is_match(text.trim())
}

/// 检测演唱者标签前缀（`A:`、`男:`、`v1:` 等），返回 (演唱者名, 去除前缀后的文本)。
/// 排除制作信息行与 `http:` 等非演唱者标签。
pub fn detect_speaker_prefix(text: &str) -> (Option<String>, String) {
    let trimmed = text.trim();
    if trimmed.is_empty() || is_credit_line(trimmed) {
        return (None, trimmed.to_string());
    }

    let re = SPEAKER_PREFIX_RE.get_or_init(|| {
        Regex::new(r"^\s*([^:：\r\n]{1,24}?)\s*[:：]\s*").expect("内置静态正则必须可编译")
    });
    let Some(caps) = re.captures(trimmed) else {
        return (None, trimmed.to_string());
    };
    let name = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
    if name.is_empty() || name.eq_ignore_ascii_case("http") || name.eq_ignore_ascii_case("https") {
        return (None, trimmed.to_string());
    }

    let non_speaker = NON_SPEAKER_LABEL_RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:作词|作詞|作曲|填词|填詞|制作|出品|发行|發行|策划|策劃|监制|監製|混音|母带|母帶|录音|錄音|和声|和聲|翻唱|原曲|歌名|歌曲|专辑|專輯|标题|標題|调教|調教|调声|調聲|曲绘|曲繪|曲絵|绘图|繪圖|画师|畫師|视频|視頻|映像|动画|動畫|演唱|主唱|领唱|領唱|和音|歌词|歌詞|词曲|詞曲|原唱|翻译|翻譯|譯|字幕|后期|後期|压制|壓制|来源|來源|出处|封面|美工|鸣谢|鳴謝|感谢|感謝|宣传|宣傳|赞助|贊助|吉他|贝斯|貝斯|贝司|貝司|鼓|键盘|鍵盤|钢琴|鋼琴|提琴|二胡|琵琶|古筝|古箏|笛子|箫|簫|口琴|萨克斯|薩克斯|小号|小號|长笛|長笛|竖琴|豎琴|artist|album|title|producer|mix|master(?:ing)?|staff|pv|mv|movie|video|animation|illustration|illustrator|lyrics?|lyricist|composer|music|arranger|vocal(?:s|ist)?|guitar|bass|drums?|piano|keyboard|violin|cello|viola|strings|brass|flute|trumpet|sax(?:ophone)?|translator|subtitle|cover|artwork|design|copyright|thanks)$").expect("内置静态正则必须可编译")
    });
    if non_speaker.is_match(name) {
        return (None, trimmed.to_string());
    }

    let consumed = caps.get(0).map(|m| m.len()).unwrap_or(0);
    let rest = trimmed[consumed..].trim().to_string();
    (Some(name.to_string()), rest)
}

/// 整行被 `()` 或 `[]` 整体包裹 → 背景和声行，返回去除包裹后的文本。
pub fn strip_whole_wrapped(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let inner = if trimmed.starts_with('(') && trimmed.ends_with(')') {
        &trimmed[1..trimmed.len() - 1]
    } else if trimmed.starts_with('[') && trimmed.ends_with(']') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        return None;
    };
    let inner = inner.trim();
    if inner.is_empty() {
        return None;
    }
    Some(inner.to_string())
}

pub fn contains_kana(text: &str) -> bool {
    text.chars().any(is_kana_char)
}

pub fn contains_hangul(text: &str) -> bool {
    text.chars().any(is_hangul_char)
}

/// 判断括号内容是否为和声段（含明确和声标记，或为短内容且非已知标签）。
pub fn is_vocal_parenthetical(content: &str) -> bool {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_lowercase();
    if lower.contains("和声")
        || lower.contains("伴唱")
        || lower.contains("合唱")
        || lower.contains("合声")
        || lower.contains("backup")
        || lower.contains("background")
        || lower.contains("harmony")
    {
        return true;
    }
    let known_labels = [
        "翻译",
        "译文",
        "注音",
        "罗马音",
        "罗马字",
        "音译",
        "旁白",
        "独白",
        "对白",
        "白",
        "男",
        "女",
        "合",
        "主",
        "伴",
        "os",
        "intro",
        "outro",
        "间奏",
        "前奏",
        "尾奏",
    ];
    if trimmed.chars().count() <= 6 && !known_labels.contains(&lower.as_str()) {
        return true;
    }
    false
}

/// 拆分主行内嵌的括号和声：`主唱 啦啦啦 (和声 哦哦哦)` → (主唱 啦啦啦, 和声 哦哦哦)。
/// 假名/谚文括号通常是注音，跳过。
pub fn split_parenthetical_vocal(text: &str) -> Option<(String, String)> {
    let re = PARENTHETICAL_VOCAL_RE
        .get_or_init(|| Regex::new(r"[（(]([^()（）\r\n]+)[)）]").expect("内置静态正则必须可编译"));
    let mut main_parts = Vec::new();
    let mut duet_parts = Vec::new();
    let mut last_end = 0usize;
    let mut found = false;

    for caps in re.captures_iter(text) {
        let full = caps.get(0).expect("regex capture group 0 exists");
        let content = caps
            .get(1)
            .expect("regex capture group 1 exists")
            .as_str()
            .trim();
        if content.is_empty() {
            continue;
        }
        if !is_vocal_parenthetical(content) {
            continue;
        }
        if contains_kana(content) || contains_hangul(content) {
            continue;
        }
        found = true;
        main_parts.push(&text[last_end..full.start()]);
        duet_parts.push(content);
        last_end = full.end();
    }
    if !found {
        return None;
    }
    main_parts.push(&text[last_end..]);

    let main_text = main_parts
        .concat()
        .replace('\u{a0}', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let duet_text = duet_parts.join(" ");
    if main_text.trim().is_empty() || duet_text.trim().is_empty() {
        return None;
    }
    Some((main_text, duet_text))
}

/// 判断歌词是否呈现对唱/和声证据：
/// 说话人前缀 >= 2 处且不破坏「前缀只在行首块出现」的豁免，或出现 >= 2 种不同的和声括注。
/// 近似 BakaMusic 的"双歌手"门控——无对唱证据时不拆分括号与说话人前缀，避免误伤普通歌词。
pub fn has_duet_vocal_evidence(lines: &[ParsedLine]) -> bool {
    let mut speaker_count = 0usize;
    let mut plain_row_seen = false;
    let mut prefix_after_plain = false;
    let mut vocal_contents = HashSet::new();
    let re = PARENTHETICAL_VOCAL_RE
        .get_or_init(|| Regex::new(r"[（(]([^()（）\r\n]+)[)）]").expect("内置静态正则必须可编译"));
    for line in lines {
        if line.is_bg {
            continue;
        }
        let (speaker, _) = detect_speaker_prefix(&line.text);
        if speaker.is_some() {
            speaker_count += 1;
            if plain_row_seen {
                prefix_after_plain = true;
            }
        } else if !line.text.trim().is_empty() {
            plain_row_seen = true;
        }
        for caps in re.captures_iter(&line.text) {
            let content = caps
                .get(1)
                .expect("regex capture group 1 exists")
                .as_str()
                .trim();
            if is_vocal_parenthetical(content)
                && !contains_kana(content)
                && !contains_hangul(content)
            {
                vocal_contents.insert(content.to_string());
            }
        }
    }
    (speaker_count >= 2 && (!plain_row_seen || prefix_after_plain)) || vocal_contents.len() >= 2
}

/// 对解析出的行做演唱者/和声标注：
/// 1) 整行括号包裹 → 背景和声行（剥壳）；
/// 2) 有对唱证据时，说话人前缀落位；
/// 3) 有对唱证据时，把行内「主唱 (和声)」拆成主行 + 伴唱搭档行。
pub fn annotate_line_vocals(lines: &mut Vec<ParsedLine>) {
    for line in lines.iter_mut() {
        if let Some(inner) = strip_whole_wrapped(&line.text) {
            line.is_bg = true;
            line.text = inner;
        }
    }

    if !has_duet_vocal_evidence(lines) {
        return;
    }
    for line in lines.iter_mut() {
        let (speaker, rest) = detect_speaker_prefix(&line.text);
        if let Some(speaker) = speaker {
            line.speaker = Some(speaker);
            line.text = rest;
            line.is_duet = true;
        }
    }

    let mut split = Vec::with_capacity(lines.len());
    for mut line in lines.drain(..) {
        if !line.is_bg {
            if let Some((main_text, duet_text)) = split_parenthetical_vocal(&line.text) {
                line.text = main_text;
                let mut partner = line.clone();
                partner.text = duet_text;
                partner.is_bg = true;
                partner.is_duet_partner = true;
                partner.is_duet = false;
                partner.speaker = None;
                split.push(line);
                split.push(partner);
                continue;
            }
        }
        split.push(line);
    }
    *lines = split;
}

/// 解析 LRC 头部元数据标签：`[offset:±ms]`、`[ti:标题]`、`[ar:歌手]`、`[al:专辑]`、
/// `[by:编辑者]`、`[re:制作]`、`[ve:版本]`。`offset` 为正表示歌词整体延后，负表示提前。
pub fn extract_lyrics_meta(raw: &str) -> LyricsMeta {
    let mut meta = LyricsMeta::default();
    for line in raw.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('[') {
            continue;
        }
        let Some(close) = trimmed.find(']') else {
            continue;
        };
        let tag = &trimmed[1..close];
        let value = trimmed[close + 1..].trim();
        let lower = tag.to_ascii_lowercase();
        if let Some(offset) = lower.strip_prefix("offset:") {
            if let Ok(ms) = offset.trim().parse::<i64>() {
                meta.offset_ms = ms;
            }
        } else if let Some(title) = lower.strip_prefix("ti:") {
            if !title.trim().is_empty() {
                meta.title = Some(value.to_string());
            }
        } else if let Some(artist) = lower.strip_prefix("ar:") {
            if !artist.trim().is_empty() {
                meta.artist = Some(value.to_string());
            }
        } else if let Some(album) = lower.strip_prefix("al:") {
            if !album.trim().is_empty() {
                meta.album = Some(value.to_string());
            }
        } else if let Some(by) = lower.strip_prefix("by:") {
            if !by.trim().is_empty() {
                meta.by = Some(value.to_string());
            }
        } else if let Some(re) = lower.strip_prefix("re:") {
            if !re.trim().is_empty() {
                meta.re = Some(value.to_string());
            }
        } else if let Some(ve) = lower.strip_prefix("ve:") {
            if !ve.trim().is_empty() {
                meta.ve = Some(value.to_string());
            }
        }
    }
    meta
}

/// 对解析出的行应用 `[offset:]` 时间偏移（含逐字词时间）。
pub fn apply_lyrics_offset(lines: &mut [ParsedLine], offset_ms: i64) {
    if offset_ms == 0 {
        return;
    }
    for line in lines.iter_mut() {
        line.start_ms = (line.start_ms as i64 + offset_ms).max(0) as u32;
        line.end_ms = (line.end_ms as i64 + offset_ms).max(0) as u32;
        if let Some(words) = &mut line.words {
            for word in words.iter_mut() {
                word.start_ms = (word.start_ms as i64 + offset_ms).max(0) as u32;
                word.end_ms = (word.end_ms as i64 + offset_ms).max(0) as u32;
            }
        }
    }
}

/// LRC 里的空时间行可能是上一句的收尾标记，也可能只是音源用来和翻译、罗马音
/// 逐行对齐的占位。只有后面确实接着一段静默（≥4s）时才当作收尾采信，否则上一句
/// 会在还在演唱时就被截断淡出。空行本身不进入渲染。
pub fn finalize_lrc_blank_lines(lines: Vec<ParsedLine>) -> Vec<ParsedLine> {
    const BLANK_LINE_INTERLUDE_MS: u32 = 4000;
    let mut meaningful: Vec<ParsedLine> = Vec::with_capacity(lines.len());
    for (index, line) in lines.iter().enumerate() {
        if !line.text.trim().is_empty() {
            meaningful.push(line.clone());
            continue;
        }
        let Some(previous) = meaningful.last_mut() else {
            continue;
        };
        // 上一句已有显式结束时间（非 LRC 默认 start+5000）则跳过
        if previous.end_ms != previous.start_ms.saturating_add(5000) {
            continue;
        }
        if line.start_ms <= previous.start_ms {
            continue;
        }
        let next_lyric = lines[index + 1..]
            .iter()
            .find(|candidate| !candidate.text.trim().is_empty());
        if let Some(next) = next_lyric {
            if next.start_ms.saturating_sub(line.start_ms) < BLANK_LINE_INTERLUDE_MS {
                continue;
            }
        }
        previous.end_ms = line.start_ms;
    }
    meaningful
}

/// 解析前的文本预处理：统一换行、解码 HTML 实体、还原转义换行、过滤注释行。
pub fn preprocess_lyrics_text(raw: &str) -> String {
    let mut normalized = raw
        .replace('\u{FEFF}', "")
        .replace("\r\n", "\n")
        .replace('\r', "\n");

    normalized = crate::music::lyric_fetcher::decode_html_entities(&normalized);

    // 部分来源（如 JSON 内嵌歌词）会把多行用字面量 \n 拼在单行里，还原为真实换行。
    normalized = normalized.replace("\\n", "\n");

    // 过滤注释行：以 //、#、; 开头且不含时间戳的行属于注释/说明，直接丢弃。
    // # 开头的十六进制颜色（如 #ffffff）不视为注释。
    let mut filtered = String::with_capacity(normalized.len());
    for line in normalized.split('\n') {
        let trimmed = line.trim_start();
        let is_hex_color = trimmed.strip_prefix('#').is_some_and(|rest| {
            (rest.len() == 3 || rest.len() == 6) && rest.chars().all(|c| c.is_ascii_hexdigit())
        });
        let is_comment = trimmed.starts_with("//")
            || (trimmed.starts_with('#') && !is_hex_color && !trimmed.contains('['))
            || (trimmed.starts_with(';') && !trimmed.contains('['));
        if is_comment {
            continue;
        }
        filtered.push_str(line);
        filtered.push('\n');
    }
    filtered
}

/// 纯文本兜底：无任何时间戳时，按非空文本行合成均匀时间戳（每行 3 秒）。
pub fn synthesize_plain_text_lines(raw: &str) -> Vec<ParsedLine> {
    let mut lines = Vec::new();
    let mut start_ms = 0u32;
    for (index, line) in raw.lines().enumerate() {
        let trimmed = sanitize_line_text(line);
        if trimmed.is_empty() {
            continue;
        }
        let (explicit_role, text) = detect_explicit_role(&trimmed);
        if text.is_empty() {
            continue;
        }
        lines.push(ParsedLine {
            start_ms,
            end_ms: start_ms.saturating_add(3000),
            text,
            words: None,
            translated_text: None,
            roman_text: None,
            source_format: ParsedLineSourceFormat::Lrc,
            source_index: index as f64,
            explicit_role,
            speaker: None,
            is_bg: false,
            is_duet: false,
            is_duet_partner: false,
        });
        start_ms = start_ms.saturating_add(3000);
    }
    lines
}

/// 网易云逐字歌词 JSON 格式：`[{"t":1234,"c":[{"tx":"你"},{"tx":"好"}]}, ...]`。
/// 每行含 `t`（起始毫秒）、`c`（逐字数组，`tx` 为文本），部分行带 `x`（结束毫秒）。
pub fn parse_netease_json_word_lrc(raw: &str) -> Vec<ParsedLine> {
    let value: serde_json::Value = match serde_json::from_str(raw.trim()) {
        Ok(value) => value,
        Err(_) => return Vec::new(),
    };
    let serde_json::Value::Array(lines) = value else {
        return Vec::new();
    };

    let mut result = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(start_ms) = line.get("t").and_then(|v| v.as_i64()) else {
            continue;
        };
        let Some(chars) = line.get("c").and_then(|v| v.as_array()) else {
            continue;
        };
        if chars.is_empty() {
            continue;
        }

        let mut words = Vec::new();
        let mut text = String::new();
        for char_obj in chars {
            let Some(tx) = char_obj.get("tx").and_then(|v| v.as_str()) else {
                continue;
            };
            if tx.is_empty() {
                continue;
            }
            text.push_str(tx);
            words.push(ParsedWord {
                text: tx.to_string(),
                start_ms: start_ms.max(0) as u32,
                end_ms: start_ms.max(0) as u32,
                roman_text: None,
            });
        }
        if text.trim().is_empty() {
            continue;
        }
        text = words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<String>();

        let end_ms = line
            .get("x")
            .and_then(|v| v.as_i64())
            .map(|v| v.max(0) as u32)
            .unwrap_or(start_ms.max(0) as u32);
        let (explicit_role, normalized_text) = detect_explicit_role(&text);
        result.push(ParsedLine {
            start_ms: start_ms.max(0) as u32,
            end_ms: end_ms.max(start_ms.max(0) as u32),
            text: normalized_text,
            words: Some(words),
            translated_text: None,
            roman_text: None,
            source_format: ParsedLineSourceFormat::Yrc,
            source_index: index as f64,
            explicit_role,
            speaker: None,
            is_bg: false,
            is_duet: false,
            is_duet_partner: false,
        });
    }
    result
}

/// Lyricify Quick Export（LQE）与 LyricifyLines（LYL）共用行格式：`[start,end,type]text`。
/// start/end 为毫秒，type 为演唱者类型（0 主唱、1 背景等）。头部行（如 `[Lyricify Quick Export]`）不含数字参数，自动跳过。
pub fn parse_lqe_like(raw: &str) -> Vec<ParsedLine> {
    let marker_re = LQE_LIKE_MARKER_RE.get_or_init(|| {
        Regex::new(r"^\[(\d+),(\d+)(?:,(\d+))?\]").expect("内置静态正则必须可编译")
    });
    let mut result = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        let Some(caps) = marker_re.captures(trimmed) else {
            continue;
        };
        let full = caps.get(0).expect("regex capture group 0 exists");
        let Some(start) = caps.get(1).and_then(|s| s.as_str().parse::<i64>().ok()) else {
            continue;
        };
        let Some(end) = caps.get(2).and_then(|s| s.as_str().parse::<i64>().ok()) else {
            continue;
        };
        let _vocal_type: i64 = caps
            .get(3)
            .and_then(|s| s.as_str().parse().ok())
            .unwrap_or(0);
        let text = trimmed[full.end()..].trim();
        if text.is_empty() {
            continue;
        }

        let start_ms = start.max(0) as u32;
        let end_ms = end.max(start) as u32;
        let (explicit_role, normalized_text) = detect_explicit_role(text);
        result.push(ParsedLine {
            start_ms,
            end_ms: end_ms.max(start_ms),
            text: normalized_text,
            words: None,
            translated_text: None,
            roman_text: None,
            source_format: ParsedLineSourceFormat::Lrc,
            source_index: index as f64,
            explicit_role,
            speaker: None,
            is_bg: false,
            is_duet: false,
            is_duet_partner: false,
        });
    }
    result
}

pub fn consume_square_timestamp_block(source: &str) -> Option<(usize, String)> {
    if !source.starts_with('[') {
        return None;
    }

    let end = source.find(']')?;
    let block = &source[..=end];
    parse_timestamp_to_ms(&source[1..end])?;
    Some((end + 1, block.to_string()))
}

pub fn normalize_eslrc_source(source: &str) -> String {
    source
        .lines()
        .map(|line| {
            let mut normalized = String::with_capacity(line.len());
            let mut index = 0usize;

            while index < line.len() {
                let slice = &line[index..];
                if slice.starts_with('[') {
                    let mut cursor = index;
                    let mut blocks = Vec::new();

                    while cursor < line.len() {
                        let Some((consumed, block)) =
                            consume_square_timestamp_block(&line[cursor..])
                        else {
                            break;
                        };
                        blocks.push(block);
                        cursor += consumed;
                    }

                    if blocks.len() > 1 {
                        let next_char = line[cursor..].chars().next();
                        if matches!(next_char, Some(ch) if ch != '[' && ch != ']') {
                            for (block_index, block) in blocks.iter().enumerate() {
                                normalized.push_str(block);
                                if block_index + 1 != blocks.len() {
                                    normalized.push('\u{2063}');
                                }
                            }
                            index = cursor;
                            continue;
                        }
                    }
                }

                if let Some(ch) = slice.chars().next() {
                    normalized.push(ch);
                    index += ch.len_utf8();
                } else {
                    break;
                }
            }

            normalized
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn parse_timestamp_to_ms(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    let mut parts = trimmed.split(':');
    let minutes = parts.next()?.parse::<u32>().ok()?;
    let seconds_part = parts.next()?;
    if parts.next().is_some() {
        return None;
    }

    let mut second_parts = seconds_part.split('.');
    let seconds = second_parts.next()?.parse::<u32>().ok()?;
    if seconds >= 60 {
        return None;
    }

    let milliseconds = second_parts
        .next()
        .and_then(|fraction| {
            let mut padded = fraction.to_string();
            while padded.len() < 3 {
                padded.push('0');
            }
            padded
                .chars()
                .take(3)
                .collect::<String>()
                .parse::<u32>()
                .ok()
        })
        .unwrap_or(0);

    Some(minutes * 60_000 + seconds * 1_000 + milliseconds)
}

pub fn parse_ttml_clock_to_ms(raw: &str) -> Option<u32> {
    if let Some(milliseconds) = raw.strip_suffix("ms") {
        return milliseconds.trim().parse::<u32>().ok();
    }

    if let Some(seconds) = raw.strip_suffix('s') {
        let parsed = seconds.trim().parse::<f64>().ok()?;
        return Some((parsed * 1000.0).round().max(0.0) as u32);
    }

    if raw.contains(':') {
        return parse_timestamp_to_ms(raw);
    }

    None
}

#[path = "parse_script.rs"]
mod script;
use script::*;
pub use script::*;

#[path = "parse_ttml.rs"]
mod ttml;
use ttml::*;
pub use ttml::*;

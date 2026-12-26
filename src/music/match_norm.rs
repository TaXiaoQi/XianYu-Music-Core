//! 歌名/歌手匹配归一化（三类规则单点实现）。
//!
//! 移植自移动端 Dart：
//! - 强归一（去除括号段与常见标点）：Mobile `lib/src/player/player_provider.dart:1341`
//!   `_normSongText` 与 `lib/src/home/daily_recommend.dart:281` `_normalizeText`
//!   两份逐字符一致，统一为本模块 `strong_norm`。
//! - 歌手主唱拆分：两处 `_firstArtistOf`/`_firstArtist`（按 `/`、`、`、`,`、`&` 拆分取首）。
//! - 松归一（仅去空白与常见分隔符）：`player_provider.dart:1433` `_matchOnlineTitle`
//!   与 `lib/pages/recognize/recognize_page.dart:199` `_normTitle`（字符集一致）。
//! - 简单归一：仅 trim + lowercase（如 `download_provider.dart:577` `_normForMatch`
//!   的去空白变体不在此收编——该处刻意不去括号内容，防止"歌名 (DJ版)"跨版本错配，
//!   见 `simple_norm` 文档与差异报告）。

/// 强归一：小写 + 删除整段括号内容（全角/半角圆括号、方括号、【】）+ 删除空白与常见标点。
///
/// 与两份 Dart 基准逐字符一致：
/// 1. `toLowerCase()`；
/// 2. 删除 `[（(【[]...[）)】\]]` 括号对（含括号本身）；
/// 3. 删除空白、`' ’ \` · ・ ~ ～ ! ！ ? ？ . 。 , ， 、`；
/// 4. trim。
pub fn strong_norm(text: &str) -> String {
    // 等价于原「小写 → 去括号对 `[（(【\[][^）)】\]]*[）)】\]]` → 去空白与标点」三步，
    // 但只分配一次小写串与一次输出串，单遍扫描完成（消除每次 Regex::new 编译开销）。
    #[inline]
    fn is_open(c: char) -> bool {
        matches!(c, '（' | '(' | '【' | '[')
    }
    #[inline]
    fn is_close(c: char) -> bool {
        matches!(c, '）' | ')' | '】' | ']')
    }
    #[inline]
    fn is_punct_or_ws(c: char) -> bool {
        // 正则 `\s` 匹配 Unicode White_Space，与 char::is_whitespace 一致。
        c.is_whitespace()
            || matches!(
                c,
                '\'' | '’' | '`' | '·' | '・' | '~' | '～' | '!' | '！' | '?' | '？' | '.' | '。'
                    | ',' | '，' | '、'
            )
    }

    let lower = text.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut chars = lower.char_indices().peekable();
    let mut close_exhausted = false;
    while let Some((_, c)) = chars.next() {
        if is_open(c) && !close_exhausted {
            // 查找后续第一个闭合符：找到则连同中间内容整段丢弃；找不到（未闭合）则保留该开括号。
            let saved = chars.clone();
            let mut found = false;
            for (_, nc) in chars.by_ref() {
                if is_close(nc) {
                    found = true;
                    break;
                }
            }
            if found {
                continue;
            }
            close_exhausted = true;
            chars = saved;
        }
        if !is_punct_or_ws(c) {
            out.push(c);
        }
    }
    out
}

/// 取主唱：按 `/`、`、`、`,`、`&` 拆分，返回首段 trim 结果。
pub fn first_artist(artist: &str) -> String {
    let first = artist
        .split(['/', '、', ',', '&'])
        .next()
        .unwrap_or("")
        .trim();
    first.to_string()
}

/// 松归一：小写 + 删除空白与常见分隔/标点字符
/// （空格、`-`、`_`、全半角圆/方括号、`.`、`、`、`，`、`,`、`·`、`/`、`\`、`+`、`&`）。
///
/// 与 `player_provider.dart:1433` `_matchOnlineTitle` 及
/// `recognize_page.dart:199` `_normTitle` 字符集一致。
pub fn loose_norm(text: &str) -> String {
    // 等价于 `[\s\-_（）()【】\[\].、，,·/\\+&]` 全量删除，单次预分配 + 字符过滤。
    let mut out = String::with_capacity(text.len());
    for c in text.to_lowercase().chars() {
        let drop = c.is_whitespace()
            || matches!(
                c,
                '-' | '_'
                    | '（'
                    | '）'
                    | '('
                    | ')'
                    | '【'
                    | '】'
                    | '['
                    | ']'
                    | '.'
                    | '、'
                    | '，'
                    | ','
                    | '·'
                    | '/'
                    | '\\'
                    | '+'
                    | '&'
            );
        if !drop {
            out.push(c);
        }
    }
    out
}

/// 松匹配：两串松归一后相等，或双方长度均 ≥3 且互为包含。
/// 任一归一后为空 → false（recognize 版语义；比 player_provider 版更严格且安全）。
pub fn loose_contains(a: &str, b: &str) -> bool {
    let na = loose_norm(a);
    let nb = loose_norm(b);
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    if na == nb {
        return true;
    }
    if na.chars().count() >= 3 && nb.chars().count() >= 3 {
        return na.contains(&nb) || nb.contains(&na);
    }
    false
}

/// 简单归一：仅 trim + lowercase。
///
/// 注意不收编 `download_provider.dart:577` 的去所有空白变体（`\s+` 删除）：
/// 该处刻意保留括号与内部空格以免下载命中检查跨录音版本错配，属于另一语义，
/// 需要时由调用方自行组合 `simple_norm` + 去空白。
pub fn simple_norm(text: &str) -> String {
    text.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strong_norm_strips_brackets_and_punct() {
        assert_eq!(strong_norm("晴天 (Live)"), strong_norm("晴天"));
        assert_eq!(strong_norm("晴天"), "晴天");
        assert_eq!(strong_norm("Song【特别版】!"), "song");
        assert_eq!(strong_norm("A・B～C"), "abc");
        assert_eq!(strong_norm("  Hello, World! "), "helloworld");
        // 未闭合括号不删除
        assert_eq!(strong_norm("歌名 (DJ版"), "歌名(dj版");
    }

    #[test]
    fn first_artist_splits_on_separators() {
        assert_eq!(first_artist("周杰伦 / 费玉清"), "周杰伦");
        assert_eq!(first_artist("A、B&C,D"), "A");
        assert_eq!(first_artist("  Solo  "), "Solo");
        assert_eq!(first_artist(""), "");
    }

    #[test]
    fn loose_norm_removes_separators() {
        assert_eq!(loose_norm("Hello - World_V2"), "helloworldv2");
        assert_eq!(loose_norm("歌名（Remix）"), "歌名remix");
        assert_eq!(loose_norm("A/B\\C+D&E"), "abcde");
    }

    #[test]
    fn loose_contains_rules() {
        assert!(loose_contains("Hello - World", "hello world"));
        assert!(loose_contains(
            "海阔天空（超级至尊 Live 加强版）",
            "海阔天空"
        ));
        assert!(!loose_contains("晴天（Live）", "晴天")); // 双方 <3 字：仅相等才匹配
        assert!(loose_contains("ab", "ab")); // 相等即可，即使短
        assert!(!loose_contains("ab", "ba"));
        assert!(!loose_contains("ab", "abc")); // 短串不包含匹配
        assert!(!loose_contains("", "abc"));
        assert!(!loose_contains("abc", ""));
    }

    #[test]
    fn simple_norm_only_trim_lower() {
        assert_eq!(simple_norm("  Song (DJ)  "), "song (dj)");
        assert_eq!(simple_norm("ABC"), "abc");
    }

    #[test]
    fn norms_match_reference_regex_on_adversarial_inputs() {
        use regex::Regex;
        let re_bracket = Regex::new(r"[（(【\[][^）)】\]]*[）)】\]]").unwrap();
        let re_punct = Regex::new(r"[\s'’`·・~～!！?？.。,，、]").unwrap();
        let re_loose = Regex::new(r"[\s\-_（）()【】\[\].、，,·/\\+&]").unwrap();
        let ref_strong = |text: &str| {
            let lower = text.to_lowercase();
            let s = re_bracket.replace_all(&lower, "");
            re_punct.replace_all(s.trim(), "").into_owned()
        };
        let ref_loose = |text: &str| re_loose.replace_all(&text.to_lowercase(), "").into_owned();

        let alphabet = [
            'a', 'B', 'İ', 'ß', '中', '（', '(', '【', '[', '）', ')', '】', ']', '\n', '\t', ' ', '\u{0085}',
            '\u{00a0}', '\u{3000}', '-', '_', '.', '、', '，', ',', '·', '/', '\\', '+', '&', '\'', '’', '`',
            '・', '~', '～', '!', '！', '?', '？', '。', '💡',
        ];
        let mut seed: u64 = 0x9e3779b97f4a7c15;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut corpus: Vec<String> = vec![
            String::new(),
            "[[[[[[[[unclosed".into(),
            "][) ( 【 [ ) 】 ]".into(),
            "[[nested] tail".into(),
            "[unclosed (also open".into(),
            "([)] mixed".into(),
        ];
        for _ in 0..3000 {
            let len = (next() % 40) as usize;
            let s: String = (0..len)
                .map(|_| alphabet[(next() as usize) % alphabet.len()])
                .collect();
            corpus.push(s);
        }
        for s in &corpus {
            assert_eq!(strong_norm(s), ref_strong(s), "strong mismatch on {s:?}");
            assert_eq!(loose_norm(s), ref_loose(s), "loose mismatch on {s:?}");
        }
    }
}

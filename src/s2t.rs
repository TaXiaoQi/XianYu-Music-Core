//! 简体→繁体转换算法（字表作参数，单点实现）。
//!
//! 移植自移动端 Dart 两份逐字相同的 `_convertS2t` / `_mapSegments`：
//! - Mobile `lib/src/i18n/i18n.dart:58-117`
//! - Watch `lib/src/i18n/i18n.dart:76-136`
//!
//! 两端算法逐字符一致，仅字表内容不同裁剪。算法：
//! 1. 按 rune（char）扫描；非汉字字符直通（汉字判定区间
//!    `\u3400-\u9fff`、`\uf900-\ufaff`）；
//! 2. 词组优先：从最长相邻段（≤ 词表最大键长）向 2 字回退查词表；
//! 3. 逐字回退：单字查字表，未命中原样输出。
//!
//! 缓存行为说明：Dart 的缓存不在算法内——是 `_toTraditional` 调用层上的
//! 4096 条全清 Map（超过 64 字的文本直接绕过缓存）。本模块保持纯函数，
//! 不带全局缓存；宿主需要缓存时在调用层自行实现（报告见交付说明）。
//!
//! 两阶段用法（对齐 Dart）：先用 `s2tPhrases/s2tChars` 转一遍，再用
//! `twPhrases/twVariantChars` 对结果转一遍（台湾用语 + 变体字）。

use std::collections::HashMap;

/// 汉字判定（对齐 Dart `_hanRe`：`\u3400-\u9fff`、`\uf900-\ufaff`）。
fn is_han(c: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&c) || ('\u{f900}'..='\u{faff}').contains(&c)
}

/// 单阶段转换：词组优先（长度 ≥2 递减匹配）、逐字回退。
///
/// `word_map`：多字词组映射；`char_map`：单字映射。
/// 词表为空且字表为空时原样返回（对齐 Dart 短路）。
pub fn s2t_convert(
    text: &str,
    word_map: &HashMap<String, String>,
    char_map: &HashMap<char, char>,
) -> String {
    if word_map.is_empty() && char_map.is_empty() {
        return text.to_string();
    }
    let max_phrase_len = word_map
        .keys()
        .map(|k| k.chars().count())
        .max()
        .unwrap_or(0);
    let chars: Vec<char> = text.chars().collect();
    let mut buf = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if !is_han(ch) {
            buf.push(ch);
            i += 1;
            continue;
        }
        let mut matched = false;
        let try_len = (chars.len() - i).min(max_phrase_len);
        for l in (2..=try_len).rev() {
            let seg: String = chars[i..i + l].iter().collect();
            if let Some(hit) = word_map.get(&seg) {
                buf.push_str(hit);
                i += l;
                matched = true;
                break;
            }
        }
        if !matched {
            buf.push(char_map.get(&ch).copied().unwrap_or(ch));
            i += 1;
        }
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn cmap(pairs: &[(char, char)]) -> HashMap<char, char> {
        pairs.iter().map(|(a, b)| (*a, *b)).collect()
    }

    #[test]
    fn empty_tables_return_text_unchanged() {
        let words = HashMap::new();
        let chars = HashMap::new();
        assert_eq!(s2t_convert("简体abc", &words, &chars), "简体abc");
    }

    #[test]
    fn non_han_passes_through() {
        let words = map(&[("内存", "記憶體")]);
        let chars = cmap(&[('简', '簡')]);
        assert_eq!(s2t_convert("abc 123 简体", &words, &chars), "abc 123 簡体");
        assert_eq!(s2t_convert("こんにちは简", &words, &chars), "こんにちは簡");
    }

    #[test]
    fn phrase_takes_priority_over_char() {
        // 词表命中整段，避免逐字替换
        let words = map(&[("内存", "記憶體")]);
        let chars = cmap(&[('内', '內'), ('存', '存')]);
        assert_eq!(s2t_convert("内存", &words, &chars), "記憶體");
        // 词表未命中处回退单字
        assert_eq!(s2t_convert("内存条", &words, &chars), "記憶體条");
    }

    #[test]
    fn longest_phrase_first() {
        let words = map(&[("系统", "系統"), ("操作系统", "作業系統")]);
        let chars = cmap(&[('统', '統')]);
        assert_eq!(s2t_convert("操作系统", &words, &chars), "作業系統");
        assert_eq!(s2t_convert("系统", &words, &chars), "系統");
    }

    #[test]
    fn phrase_match_cannot_cross_non_han() {
        let words = map(&[("内存", "記憶體")]);
        let chars = HashMap::new();
        // 中间夹非汉字 → 词组不命中，逐字原样
        assert_eq!(s2t_convert("内a存", &words, &chars), "内a存");
    }

    #[test]
    fn two_stage_composition_matches_dart() {
        // 阶段1：s2t 词/字；阶段2：tw 用语/变体 —— 组合调用即可
        let s2t_words = map(&[("信息", "資訊")]);
        let s2t_chars = cmap(&[('里', '裡')]);
        let tw_words = map(&[("軟體", "軟體")]);
        let tw_chars = cmap(&[('著', '着')]);
        let stage1 = s2t_convert("信息里", &s2t_words, &s2t_chars);
        assert_eq!(s2t_convert(&stage1, &tw_words, &tw_chars), "資訊裡");
    }

    #[test]
    fn supplementary_plane_chars_are_not_han_here() {
        // \u{20000}+ 扩展 B 区不在 Dart _hanRe 区间内 → 直通
        let words = HashMap::new();
        let chars = cmap(&[('简', '簡')]);
        let c = '\u{20000}';
        let text = format!("简{}", c);
        assert_eq!(s2t_convert(&text, &words, &chars), format!("簡{}", c));
    }
}

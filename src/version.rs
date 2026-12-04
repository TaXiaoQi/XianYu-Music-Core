//! 版本号比较单点（语义以桌面 `pluginUpdateVersion.ts:1-31` 为准）：
//! - 前缀 `v`/`V` + 紧随空白剥一次；
//! - 数字↔字母边界插入 `.`（`1.2.3b` ≡ `1.2.3.b`）；
//! - 分隔符 `[.\-_+]` 任意混用，任意段数；
//! - token 全数字 → 数值，否则小写字符串；数值 > 字符串（对齐 TS
//!   compareVersionToken：number 恒大于 string）；
//! - 缺段补数值 0（`1.2.3.4 > 1.2.3`，`1.0.0-beta < 1.0.0`——末段
//!   字符串 "beta" 遇补 0 即数值，string < number）。
//!
//! 与 Server `handlers/helpers.rs compare_version_code` 的语义差异：
//! | 维度            | Core compare_versions（TS 语义）          | Server compare_version_code |
//! | 前缀            | 剥 `v`/`V`                                | 不剥（靠正则截取 X.Y.Z）     |
//! | 段数            | 任意（缺段补 0）                          | 固定 X.Y.Z 三段，缺省 0      |
//! | 数字/字母边界   | 拆分（1.2.3b = 1.2.3.b）                  | 不拆（b 归入预发布判定外）   |
//! | 分隔符          | `. - _ +` 任意                            | 仅 `.`；`-` 只用于预发布识别 |
//! | 预发布判定      | token 级：任一字母 token 即低于数值补段   | `v.contains('-')` 整串判定   |
//! | 预发布内排序    | 逐 token（字母字典序/数值比较）           | 只取 `-` 后首个数字串        |
//! | token 大小关系  | 数值 > 字符串                             | 无 token 概念                |
//! | 三段相等且无预发布 | Equal                                  | Equal                        |
//! | 非法输入        | 解析失败段当字符串（不崩）                | 一方解析失败 → 该方小        |
//! 双方一致的核心结论：`1.0.0-beta < 1.0.0`、`prerelease < stable`。

use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Num(u64),
    Str(String),
}

/// TS parseVersionParts：剥 v 前缀、数字/字母边界插点、按 `[.\-_+]+`
/// 分段、数字段转数值、其余段转小写字符串。
fn parse_version_parts(v: &str) -> Vec<Token> {
    let s = v.trim();
    // TS /^[vV]\s*/：只剥一次 v/V 及紧随空白。
    let s = match s.chars().next() {
        Some('v') | Some('V') => s[1..].trim_start(),
        _ => s,
    };
    let cs: Vec<char> = s.chars().collect();
    let mut spaced = String::with_capacity(s.len() + 4);
    for (i, c) in cs.iter().enumerate() {
        spaced.push(*c);
        let next = cs.get(i + 1);
        let boundary = match (c.is_ascii_digit(), next) {
            (true, Some(n)) => n.is_alphabetic(),
            (false, Some(n)) => c.is_alphabetic() && n.is_ascii_digit(),
            _ => false,
        };
        if boundary {
            spaced.push('.');
        }
    }
    spaced
        .split(['.', '-', '_', '+'])
        .filter(|p| !p.is_empty())
        .map(|p| {
            if p.chars().all(|c| c.is_ascii_digit()) {
                Token::Num(p.parse().unwrap_or(0))
            } else {
                Token::Str(p.to_lowercase())
            }
        })
        .collect()
}

/// TS compareVersionToken：数值 vs 数值比大小；数值恒大于字符串；
/// 字符串按字典序。
fn compare_version_token(a: &Token, b: &Token) -> Ordering {
    match (a, b) {
        (Token::Num(x), Token::Num(y)) => x.cmp(y),
        (Token::Num(_), Token::Str(_)) => Ordering::Greater,
        (Token::Str(_), Token::Num(_)) => Ordering::Less,
        (Token::Str(x), Token::Str(y)) => x.cmp(y),
    }
}

/// 版本号比较（对齐 TS compareVersions：缺段补数值 0，逐 token 比较）。
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let va = parse_version_parts(a);
    let vb = parse_version_parts(b);
    let max_len = va.len().max(vb.len());
    for i in 0..max_len {
        let ta = va.get(i).cloned().unwrap_or(Token::Num(0));
        let tb = vb.get(i).cloned().unwrap_or(Token::Num(0));
        let diff = compare_version_token(&ta, &tb);
        if diff != Ordering::Equal {
            return diff;
        }
    }
    Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering::*;

    fn cmp(a: &str, b: &str) -> Ordering {
        compare_versions(a, b)
    }

    #[test]
    fn prerelease_less_than_stable() {
        assert_eq!(cmp("1.0.0-beta", "1.0.0"), Less);
        assert_eq!(cmp("1.0.0", "1.0.0-beta"), Greater);
        // beta/alpha 等 token 语义：字母段遇缺段补 0（数值）→ 小于。
        assert_eq!(cmp("2.0.1-beta.6", "2.0.1"), Less);
        assert_eq!(cmp("1.0.0-alpha", "1.0.0-beta"), Less);
        assert_eq!(cmp("1.0.0-rc", "1.0.0-beta"), Greater);
    }

    #[test]
    fn arbitrary_segment_count() {
        assert_eq!(cmp("1.2.3.4", "1.2.3"), Greater);
        assert_eq!(cmp("1.2.3", "1.2.3.4"), Less);
        assert_eq!(cmp("1.2.3.0", "1.2.3"), Equal);
        assert_eq!(cmp("1.0", "1.0.0.0.0"), Equal);
    }

    #[test]
    fn letter_tokens() {
        // 数字/字母边界拆分：1.2.3b ≡ 1.2.3.b；字符串段 < 数值段
        // （1.2.3.b vs 1.2.3 补 0）。
        assert_eq!(cmp("1.2.3b", "1.2.3"), Less);
        assert_eq!(cmp("1.2.3b", "1.2.3a"), Greater);
        assert_eq!(cmp("1.0.0-alpha", "1.0.0-alpha.1"), Less);
        // 大小写不敏感。
        assert_eq!(cmp("1.0.0-BETA", "1.0.0-beta"), Equal);
    }

    #[test]
    fn multi_separator_and_v_prefix() {
        assert_eq!(cmp("1_2+3-a", "1.2.3.a"), Equal);
        assert_eq!(cmp("v1.2.3", "1.2.3"), Equal);
        assert_eq!(cmp("V 1.2.3", "1.2.3"), Equal);
        assert_eq!(cmp("1-2-3", "1.2.3"), Equal);
        assert_eq!(cmp("1.2.3-beta_1", "1.2.3-beta.1"), Equal);
        assert_eq!(cmp("v2.0.1-beta.6", "2.0.1-beta.5"), Greater);
    }

    #[test]
    fn numeric_semantics() {
        assert_eq!(cmp("10.0.0", "9.99.99"), Greater);
        assert_eq!(cmp("1.10", "1.9"), Greater);
        assert_eq!(cmp("1.2.3", "1.2.3"), Equal);
        assert_eq!(cmp("", ""), Equal);
        // TS 语义：非法段当字符串，不崩。
        assert_eq!(cmp("abc", "abd"), Less);
    }

    #[test]
    fn token_number_beats_string() {
        // 数值 token 恒大于字符串 token（TS compareVersionToken）。
        assert_eq!(cmp("1.0.0", "1.0.0-beta"), Greater);
        assert_eq!(cmp("2.0", "2.0.x"), Greater);
    }
}

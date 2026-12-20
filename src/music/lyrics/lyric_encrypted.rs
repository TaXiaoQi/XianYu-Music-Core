//! 插件加密歌词前置判定单点（两端同名纯谓词收敛）。
//!
//! 语义逐条对齐：
//! - 桌面 `XianYu-Music-Desktop/src/services/domain/pluginLyricsBuilder.ts`
//!   的 `pluginLyricLooksEncrypted`。
//! - 移动端 `XianYu-Music-Mobile/lib/src/lyrics/lyrics_repository.dart`
//!   的 `pluginLyricLooksEncrypted`。
//!
//! Baka 系插件 crypt:1 返回 QRC/e-lrc 的 3DES+zlib 压缩包 hex 密文。判定应在
//! 解密调用（`crate::music::lyric_formats::decrypt_qrc_hex` 等解密能力）之前
//! 使用：密文几乎全为十六进制字符且无 `[mm:ss` 时间戳——真实歌词
//! （LRC/QRC/YRC/lys）必然带时间戳。

use regex::Regex;
use std::sync::OnceLock;

fn timestamp_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[\d{1,3}:\d{2}").expect("build timestamp regex"))
}

/// 是否为未解密的加密歌词密文。时间戳正则对原始文本（未去空白）判定，
/// 与两端实现一致。
pub fn lyric_looks_encrypted(raw: &str) -> bool {
    let t: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let total = t.chars().count();
    if total < 48 {
        return false;
    }
    let non_hex = t.chars().filter(|c| !c.is_ascii_hexdigit()).count();
    (non_hex as f64) <= (total as f64) * 0.05 && !timestamp_re().is_match(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 空串与短文本为假() {
        assert!(!lyric_looks_encrypted(""));
        assert!(!lyric_looks_encrypted("abcdef0123"));
        assert!(!lyric_looks_encrypted(&"A".repeat(47)));
    }

    #[test]
    fn 纯hex密文为真() {
        assert!(lyric_looks_encrypted(
            &"0123456789abcdefABCDEF0123456789abcdefABCDEF01234567".repeat(2)
        ));
    }

    #[test]
    fn 非hex比例边界() {
        // 100 字符、5 个非 hex：恰在 5% 边界，`<=` 判真。
        let boundary = format!("{}{}", "a".repeat(95), "zzzzz");
        assert!(lyric_looks_encrypted(&boundary));
        // 6 个非 hex：超出 5%，判假。
        let over = format!("{}{}", "a".repeat(94), "zzzzzz");
        assert!(!lyric_looks_encrypted(&over));
    }

    #[test]
    fn 带时间戳的明文歌词为假() {
        let qrc = "[00:10.000]<00:10.000>你好[00:12.000]<00:12.400>世界";
        assert!(!lyric_looks_encrypted(qrc));
        // 密文里混入时间戳行（原文判定，非去空白后）也判假。
        let mixed = format!("{}\n[00:01.00]x", "f".repeat(60));
        assert!(!lyric_looks_encrypted(&mixed));
    }

    #[test]
    fn 带空白分隔的hex去空白后判真() {
        let spaced = "0123456789abcdef\n0123456789abcdef\n0123456789abcdef\n0123456789";
        assert!(lyric_looks_encrypted(spaced));
    }

    #[test]
    fn 明文json歌词为假() {
        let json = r#"{"lines":[{"time":"00:01.000","text":"hello world"},{"time":"00:02.000","text":"second line here"}]}"#;
        assert!(!lyric_looks_encrypted(json));
    }
}

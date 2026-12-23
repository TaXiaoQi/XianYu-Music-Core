//! 通用文本编码修复：ID3v1 / 标签字段被误按 Latin-1 解码后的自愈。
//!
//! 独立为底层模块，供音乐标签解析与数据库迁移共用，避免存储层反向依赖音乐领域。

/// ID3v1 文本字段（或类似按字节映射的 Latin-1 字符串）常见乱码自愈。
/// 规则见函数内注释；不是任何输入都重编码，避免误伤真实西文。
/// ID3v1 定长字段，解析端逐字节映射成 Latin-1 字符后即成乱码。判定与修复：
/// 1. 纯 ASCII 或含超出 Latin-1 范围的字符 → 真·Unicode，原样返回；
/// 2. 字节序列恰为合法 UTF-8 → 打轨器把 UTF-8 塞进了 Latin-1 字段，按
///    UTF-8 还原（如「ç\u{88}\u{B1}」→「爱」）；
/// 3. 其余含高位字节的按 GBK 解码，仅当无替换符（encoding_rs 对非法序列
///    吐 U+FFFD）且结果含 CJK 字符才采用，避免「Café」「Beyoncé」这类
///    真 Latin-1 文本被误转（法语/西语老标签理论上存在被误转的边角，
///    中文库里 GBK 乱码的量级远大于此，取舍与 decode_riff_info_text 一致）。
pub fn repair_latin1_mojibake(value: &str) -> std::borrow::Cow<'_, str> {
    if value.is_ascii() {
        return std::borrow::Cow::Borrowed(value);
    }
    let mut bytes = Vec::with_capacity(value.len());
    for ch in value.chars() {
        let code = ch as u32;
        if code > 0xFF {
            // 真·Unicode（中文/日文/emoji 等），不是 Latin-1 误读
            return std::borrow::Cow::Borrowed(value);
        }
        bytes.push(code as u8);
    }
    if let Ok(s) = std::str::from_utf8(&bytes) {
        return std::borrow::Cow::Owned(s.to_string());
    }
    if bytes.iter().any(|&b| b >= 0x81) {
        // 不走带 BOM 嗅探的 decode()：GBK 首对字节恰为 FF FE 时会被误判成 UTF-16
        let (decoded, had_errors) = encoding_rs::GBK.decode_without_bom_handling(&bytes);
        if !had_errors && decoded.chars().any(is_cjk_char) {
            return std::borrow::Cow::Owned(decoded.into_owned());
        }
    }
    std::borrow::Cow::Borrowed(value)
}

fn is_cjk_char(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF   // 假名
        | 0x3400..=0x4DBF // CJK 扩展 A
        | 0x4E00..=0x9FFF // CJK 统一表意
        | 0xAC00..=0xD7AF // 谚文
        | 0xF900..=0xFAFF // CJK 兼容表意
        | 0xFF00..=0xFFEF // 全角字符
    )
}

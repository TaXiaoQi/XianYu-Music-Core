//! 插件同步指纹单点：内容指纹与链接型插件 http 源判定。
//!
//! 语义逐字段对齐桌面端 `XianYu-Music-Desktop/src/services/domain/pluginSync.ts`：
//! - [`content_hash`] ≡ TS `contentHash(script, userVars)`：
//!   payload = `script + '\u{0000}' + 键排序后的 "k=v" 以 '\u{0001}' 连接`，
//!   SHA-256 后输出小写 hex。键排序按 UTF-16 code unit（与 JS `Array.sort`
//!   及 Dart `String.compareTo` 一致；Rust 默认按 UTF-8 字节序，对 astral
//!   字符（代理对 D800-DFFF < U+FFFD）与 BMP 比较结果不同，须显式对齐）。
//! - [`has_http_source`] ≡ TS `pluginHasHttpSource(plugin)`：
//!   `sourceUrl` 优先、兼容未转正的 `filePath`，任一字段以 `http://` /
//!   `https://` 开头（大小写不敏感，不做 trim）即视为链接型插件——云同步
//!   只传链接元数据不传脚本本体。
//!
//! 交叉验证：`tests/fixtures/sync_fingerprint.json`（由
//! `tests/core_fixtures.rs` 生成，期望值取自桌面 TS 实现现算的真实 hash），
//! 桌面 vitest 与 Mobile/Watch Dart 测试消费同一份 fixture 防漂移。

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// 按 UTF-16 code unit 序比较字符串（对齐 JS `sort()` / Dart `compareTo`）。
fn cmp_utf16(a: &str, b: &str) -> std::cmp::Ordering {
    let au: Vec<u16> = a.encode_utf16().collect();
    let bu: Vec<u16> = b.encode_utf16().collect();
    au.cmp(&bu)
}

/// 构造联合哈希 payload：`script + NUL + 排序后 "k=v" 以 SOH 连接`。
fn build_payload(script: &str, user_vars: &BTreeMap<String, String>) -> String {
    let mut keys: Vec<&String> = user_vars.keys().collect();
    keys.sort_by(|a, b| cmp_utf16(a, b));
    let joined: Vec<String> = keys
        .iter()
        .map(|k| format!("{}={}", k, user_vars[*k]))
        .collect();
    format!("{}\u{0000}{}", script, joined.join("\u{0001}"))
}

/// 插件内容指纹：脚本全文 + 用户变量（键按 UTF-16 序排序）联合 SHA-256，
/// 输出小写 hex（对齐桌面 TS `contentHash` 的 crypto.subtle 主路径；
/// TS 的 fnv 轻量回退仅在非安全上下文触发，不纳入单点语义）。
pub fn content_hash(script: &str, user_vars: &BTreeMap<String, String>) -> String {
    let payload = build_payload(script, user_vars);
    hex::encode(Sha256::digest(payload.as_bytes()))
}

/// http(s) 前缀判定（大小写不敏感、不 trim，对齐桌面 `/^https?:\/\//i`）。
pub fn is_http_prefix(s: &str) -> bool {
    let lower = s.to_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// 链接型插件判定：`sourceUrl` 优先，兼容未转正的 URL `filePath`
///（对齐桌面 `pluginHasHttpSource`）。
pub fn has_http_source(source_url: &str, file_path: &str) -> bool {
    is_http_prefix(source_url) || is_http_prefix(file_path)
}

/// JSON 入参便捷封装（供桥接层调用）：
/// `{"script": string, "userVars": {"k": "v", ...}}` → 内容指纹 hex。
pub fn content_hash_from_json(json: &str) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("sync_fingerprint 入参 JSON 解析失败: {e}"))?;
    let script = value
        .get("script")
        .and_then(|v| v.as_str())
        .ok_or("缺少 script 字段")?;
    let mut user_vars = BTreeMap::new();
    if let Some(map) = value.get("userVars").and_then(|v| v.as_object()) {
        for (k, v) in map {
            let v = v
                .as_str()
                .ok_or_else(|| format!("userVars.{k} 非字符串"))?;
            user_vars.insert(k.clone(), v.to_string());
        }
    }
    Ok(content_hash(script, &user_vars))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// 期望值取自桌面 TS 实现现算（Node crypto sha256，UTF-8 payload），
    /// 与 tests/fixtures/sync_fingerprint.json 同源交叉验证。
    #[test]
    fn content_hash_matches_desktop() {
        // empty：script="" vars={}
        assert_eq!(
            content_hash("", &vars(&[])),
            "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d"
        );
        // plain：无变量脚本
        assert_eq!(
            content_hash("console.log('hi');", &vars(&[])),
            "0818a163cd59965391c2d1b7e7dfc6f8ac75340055f58ed952d2dbd0bca95975"
        );
        // vars：多变量（键排序参与）
        assert_eq!(
            content_hash(
                "// music plugin v1",
                &vars(&[("bilibiliCookie", "SESSDATA=abc; uid=42"), ("uid", "42")])
            ),
            "89459de1fd385c4363ee724b92eaee5ee09dc98422ba0d43823b8467a0ea77a9"
        );
        // unicode：中文键值
        assert_eq!(
            content_hash(
                "/* 弦予音乐 插件 */",
                &vars(&[("歌单", "每日推荐"), ("备注", "héllo→世界")])
            ),
            "5777bd73023c6b40be14c6f7f2be102b0db48451fa2bf97960194366c46bf180"
        );
        // multiline：脚本含分隔符字节 0x01
        assert_eq!(
            content_hash(
                "const a=1;\nconst b=\"x\u{0001}y\";\nexport default a;",
                &vars(&[("z", "1"), ("a", "2"), ("m", "3")])
            ),
            "c17672a9397d7f2eba98ab6a209661da730823b9c990a6bb6783f6d23736b274"
        );
    }

    #[test]
    fn content_hash_key_order_is_utf16_and_insertion_agnostic() {
        let a = vars(&[("a", "1"), ("b", "2")]);
        let b = vars(&[("b", "2"), ("a", "1")]);
        assert_eq!(content_hash("x", &a), content_hash("x", &b));
        // astral 键（🎵 U+1F3B5，UTF-16 代理对 D83C...）应排在 U+FFFD 之前
        //（JS/Dart UTF-16 序），而非 Rust 默认 UTF-8 字节序。
        let astral = vars(&[("\u{1F3B5}key", "v1"), ("\u{FFFD}key", "v2")]);
        let bmp_first = vars(&[("\u{FFFD}key", "v2"), ("\u{1F3B5}key", "v1")]);
        assert_eq!(content_hash("", &astral), content_hash("", &bmp_first));
        // 锁死 UTF-16 序下的具体值（Node 现算）
        assert_eq!(
            content_hash("", &astral),
            content_hash_from_json(
                r#"{"script":"","userVars":{"🎵key":"v1","�key":"v2"}}"#
            )
            .unwrap()
        );
    }

    #[test]
    fn has_http_source_matches_desktop() {
        assert!(has_http_source("https://example.com/a.js", ""));
        assert!(has_http_source("HTTP://EXAMPLE.COM", ""));
        assert!(has_http_source("", "http://fallback/x.js"));
        assert!(has_http_source("ftp://example.com", "HTTPS://x/y.js"));
        assert!(!has_http_source("ftp://example.com", "file:///C:/a.js"));
        assert!(!has_http_source("lx://bilibili", ""));
        assert!(!has_http_source("", ""));
        // 桌面语义不做 trim：前导空格不算 http 源
        assert!(!has_http_source(" https://leading.space", ""));
        assert!(is_http_prefix("hTTps://case.ok"));
        assert!(!is_http_prefix("httpx://not.a.scheme"));
    }

    #[test]
    fn content_hash_from_json_roundtrip() {
        let got = content_hash_from_json(
            r#"{"script":"// music plugin v1","userVars":{"uid":"42","bilibiliCookie":"SESSDATA=abc; uid=42"}}"#,
        )
        .unwrap();
        assert_eq!(
            got,
            "89459de1fd385c4363ee724b92eaee5ee09dc98422ba0d43823b8467a0ea77a9"
        );
        assert!(content_hash_from_json("not json").is_err());
        assert!(content_hash_from_json(r#"{"userVars":{}}"#).is_err());
    }
}

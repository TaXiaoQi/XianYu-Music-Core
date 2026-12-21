//! 封面 URL 纯函数（单点实现）。
//!
//! 基准：Core `src/music/lx_search/mod.rs`（网易 picId 加密与酷我封面尺寸归一），
//! 对照 Desktop `src/utils/coverUrl.ts` 与 Mobile `lib/src/plugin/plugin_catalog.utils.dart:108,163`。
//!
//! 三端行为对照：
//! - 网易 picId 加密：三端逐字节一致（固定 magic 异或 → MD5 → base64 URL-safe 替换）。
//! - 酷我短路径转封面 URL：Core/Desktop 均只 trim + 去前导 `/`；
//!   Mobile 版额外要求路径含 `/`。取 Core/Desktop 版（更宽容），差异入档。
//! - 酷我 URL 归一：Mobile 版对 `zimg.kuwo.cn` 直通不动（其已是最终 URL），
//!   Desktop 版正则会把 `zimg.kuwo.cn` 也改写到 `img3.kuwo.cn`。取 Mobile 版（更安全）。

use base64::Engine;
use std::sync::OnceLock;

/// 网易云图片 ID 加密：picId 与固定密钥逐字节异或 → MD5 → base64（`/`→`_`、`+`→`-`）。
pub fn encrypt_netease_pic_id(pic_id: &str) -> String {
    const MAGIC: &[u8] = b"3go8&$8*3*3h0k(2)2";
    let xored: Vec<u8> = pic_id
        .as_bytes()
        .iter()
        .enumerate()
        .map(|(i, &b)| b ^ MAGIC[i % MAGIC.len()])
        .collect();
    let digest = md5::compute(&xored);
    base64::engine::general_purpose::STANDARD
        .encode(digest.0)
        .replace('/', "_")
        .replace('+', "-")
}

/// 由网易云 picId 构造封面 URL（picId 需非空且非 "0"，调用方保证）。
pub fn netease_pic_id_to_url(pic_id: &str) -> String {
    format!(
        "https://p1.music.126.net/{}/{}.jpg",
        encrypt_netease_pic_id(pic_id),
        pic_id
    )
}

static KUWO_SIZE_RE: OnceLock<regex::Regex> = OnceLock::new();
static KUWO_HOST_RE: OnceLock<regex::Regex> = OnceLock::new();

/// 构造酷我封面 URL：把开头尺寸段（`120/xxx`）替换为目标尺寸并拼主机名。
///
/// 对齐 Desktop `buildKuwoAlbumCoverUrl`（默认尺寸 500）。
pub fn build_kuwo_album_cover_url(web_albumpic_short: &str, size: u32) -> Option<String> {
    let short = web_albumpic_short.trim().trim_start_matches('/');
    if short.is_empty() {
        return None;
    }
    let re =
        KUWO_SIZE_RE.get_or_init(|| regex::Regex::new(r"^\d+/").expect("内置静态正则必须可编译"));
    let sized = re.replace(short, format!("{}/", size));
    Some(format!("https://img3.kuwo.cn/star/albumcover/{}", sized))
}

/// 归一酷我封面 URL：http → https；`*.kuwo.cn` 改写到 `img3.kuwo.cn`；
/// `zimg.kuwo.cn` 直通（对齐 Mobile `_normalizeKuwoCoverUrl`，Desktop 版无 zimg 特判为差异）。
pub fn normalize_kuwo_cover_url(url: &str) -> Option<String> {
    let out = url.trim();
    if out.is_empty() {
        return None;
    }
    let out = out.replacen("http://", "https://", 1);
    if out
        .to_ascii_lowercase()
        .starts_with("https://zimg.kuwo.cn/")
    {
        return Some(out);
    }
    let re = KUWO_HOST_RE.get_or_init(|| {
        regex::Regex::new(r"(?i)^https://[^/]+\.kuwo\.cn/(.+)$").expect("内置静态正则必须可编译")
    });
    match re.captures(&out) {
        Some(c) => Some(format!("https://img3.kuwo.cn/{}", &c[1])),
        None => Some(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netease_encrypt_matches_known_pattern() {
        // 与 Desktop coverUrl.ts / Mobile plugin_catalog.utils.dart 同一算法；
        // 空串的 base64(md5(b"")) 为公开固定值，作跨端锚点
        assert_eq!(encrypt_netease_pic_id(""), "1B2M2Y8AsgTpgAmY7PhCfg==");
        // 相同 id 结果稳定，URL 形状正确
        let url = netease_pic_id_to_url("123456");
        assert!(url.starts_with("https://p1.music.126.net/"));
        assert!(url.ends_with("/123456.jpg"));
        assert_eq!(
            netease_pic_id_to_url("123456"),
            netease_pic_id_to_url("123456")
        );
    }

    #[test]
    fn kuwo_short_path_built_with_size() {
        assert_eq!(
            build_kuwo_album_cover_url("120/12345.jpg", 500).unwrap(),
            "https://img3.kuwo.cn/star/albumcover/500/12345.jpg"
        );
        assert_eq!(
            build_kuwo_album_cover_url("/120/abc.jpg", 500).unwrap(),
            "https://img3.kuwo.cn/star/albumcover/500/abc.jpg"
        );
        // 无尺寸段时原样拼接
        assert_eq!(
            build_kuwo_album_cover_url("cover/abc.jpg", 500).unwrap(),
            "https://img3.kuwo.cn/star/albumcover/cover/abc.jpg"
        );
        assert!(build_kuwo_album_cover_url("  ", 500).is_none());
        assert!(build_kuwo_album_cover_url("", 500).is_none());
    }

    #[test]
    fn kuwo_url_normalized() {
        assert_eq!(
            normalize_kuwo_cover_url("http://img4.kuwo.cn/star/a.jpg").unwrap(),
            "https://img3.kuwo.cn/star/a.jpg"
        );
        // zimg 直通（Mobile 基准行为）
        assert_eq!(
            normalize_kuwo_cover_url("https://zimg.kuwo.cn/star/a.jpg").unwrap(),
            "https://zimg.kuwo.cn/star/a.jpg"
        );
        // 非 kuwo 域名原样（仅 http 升 https）
        assert_eq!(
            normalize_kuwo_cover_url("http://example.com/a.jpg").unwrap(),
            "https://example.com/a.jpg"
        );
        assert!(normalize_kuwo_cover_url("").is_none());
        assert!(normalize_kuwo_cover_url("   ").is_none());
    }
}

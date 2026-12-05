// media_platform.rs - 媒体 URL 平台判定 + Referer/Origin 请求头表（单点实现）。
//
// 基准：Desktop src/utils/mediaUrl.ts:100-167（域名+路径包含判定与 Referer/
// Origin 表）、src/services/domain/bakaPluginManagerBase.ts:273-301
// （isKugouLikeSource / isNeteaseLikeSource / isNeteaseOuterUrl）。
//
// 与 Core 既有平台口径的差异（对照 url_resolver.rs / plugins/mod.rs，无冲突，
// 本模块为 URL 侧判定单点，不改动既有封面/图片代理逻辑）：
// - url_resolver.rs（wy 封面）Referer 为 "https://music.163.com"（无尾斜杠），
//   本模块按 mediaUrl.ts 用 "https://music.163.com/"；
// - plugins/mod.rs proxy_image 兜底 Referer 表为域名子串（kugou.com 且 http），
//   本模块按 mediaUrl.ts 域名包含 + https，覆盖面更宽（host.contains("kugou")）；
// - bakaPluginManagerBase 的 isKugouLikeSource/isNeteaseLikeSource 面向「源名+id+
//   platform+source 拼接文本」而非 URL，本模块拆为 *_like_text 纯文本判定。
// - kugou 的 haitangw.cc 特例 Referer 为 `协议://host/`（动态），静态表取不到，
//   用 referer_for_url(url) 处理。

use url::Url;

/// 媒体平台枚举（as_str 为 LX 侧惯用小写代号）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaPlatform {
    Kugou,
    Netease,
    Kuwo,
    Joox,
    Bilibili,
    Qishui,
}

impl MediaPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            MediaPlatform::Kugou => "kugou",
            MediaPlatform::Netease => "netease",
            MediaPlatform::Kuwo => "kuwo",
            MediaPlatform::Joox => "joox",
            MediaPlatform::Bilibili => "bilibili",
            MediaPlatform::Qishui => "qishui",
        }
    }
}

fn host_of(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    Some(u.host_str().unwrap_or("").to_ascii_lowercase())
}

fn path_of(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    Some(u.path().to_ascii_lowercase())
}

/// 判定 URL 所属媒体平台（对齐 mediaUrl.ts 判定顺序：kugou → netease →
/// kuwo → joox → bilibili → qishui，先命中先返回；域名与路径均为包含匹配）。
pub fn detect_media_platform(url: &str) -> Option<MediaPlatform> {
    let host = host_of(url)?;
    let path = path_of(url)?;
    // 酷狗：kugou / kg. / haitangw.cc 域名，/kgqq/ /kugou/ 路径。
    let kugou_like = host.contains("kugou")
        || host.contains("kg.")
        || host.contains("haitangw.cc")
        || path.contains("/kgqq/")
        || path.contains("/kugou/");
    if kugou_like {
        return Some(MediaPlatform::Kugou);
    }
    // 网易：music.126.net / music.163.com / netease 域名，/netease/ /wy/ 路径。
    let netease_like = host.contains("music.126.net")
        || host.contains("music.163.com")
        || host.contains("netease")
        || path.contains("/netease/")
        || path.contains("/wy/");
    if netease_like {
        return Some(MediaPlatform::Netease);
    }
    // 酷我：kuwo.cn / kuwo.com / kuwo 域名，/kuwo/ /kw/ 路径。
    let kuwo_like = host.contains("kuwo")
        || path.contains("/kuwo/")
        || path.contains("/kw/");
    if kuwo_like {
        return Some(MediaPlatform::Kuwo);
    }
    // JOOX。
    if host.contains("joox.com") || path.contains("/joox/") {
        return Some(MediaPlatform::Joox);
    }
    // B 站：bilivideo(.com/.cn) / hdslb.com / bilibili.com。
    if host.contains("bilivideo.com")
        || host.contains("bilivideo.cn")
        || host.contains("hdslb.com")
        || host.contains("bilibili.com")
    {
        return Some(MediaPlatform::Bilibili);
    }
    // 汽水/抖音系 CDN。
    let qishui_like = host.contains("douyin.com")
        || host.contains("pglstatp-toutiao.com")
        || host.contains("pangolin-sdk-toutiao.com")
        || host.contains("bytescm.com")
        || host.contains("pstatp.com")
        || host.contains("bytecdn.cn")
        || host.contains("toutiao.com")
        || path.contains("/qishui/");
    if qishui_like {
        return Some(MediaPlatform::Qishui);
    }
    None
}

/// 平台 → Referer 静态表（对齐 mediaUrl.ts；B 站无尾斜杠为原文行为）。
pub fn referer_for(platform: MediaPlatform) -> &'static str {
    match platform {
        MediaPlatform::Kugou => "https://www.kugou.com/",
        MediaPlatform::Netease => "https://music.163.com/",
        MediaPlatform::Kuwo => "http://www.kuwo.cn/",
        MediaPlatform::Joox => "https://www.joox.com/",
        MediaPlatform::Bilibili => "https://www.bilibili.com",
        MediaPlatform::Qishui => "https://www.douyin.com/",
    }
}

/// 平台 → Origin（TS 为 Referer 去尾斜杠；B 站本来就无尾斜杠原样）。
pub fn origin_for(platform: MediaPlatform) -> Option<&'static str> {
    let r = referer_for(platform);
    Some(match platform {
        MediaPlatform::Bilibili => r,
        _ => match r.strip_suffix('/') {
            Some(stripped) => stripped,
            None => r,
        },
    })
}

/// URL 级 Referer：处理 kugou haitangw.cc 特例（Referer 取 `协议://host/`，
/// mediaUrl.ts:143-145），其余走静态表。URL 不可解析或无平台时返回 None。
pub fn referer_for_url(url: &str) -> Option<String> {
    let platform = detect_media_platform(url)?;
    if platform == MediaPlatform::Kugou {
        if let Ok(u) = Url::parse(url) {
            if u.host_str().unwrap_or("").to_ascii_lowercase().contains("haitangw.cc") {
                return Some(format!("{}://{}/", u.scheme(), u.host_str().unwrap_or("")));
            }
        }
    }
    Some(referer_for(platform).to_string())
}

/// 源文本判定（bakaPluginManagerBase isKugouLikeSource）：源名/id/platform/
/// source 以空格拼接小写后，「酷狗」/「kugou」/ 独立词 kg。
pub fn is_kugou_like_text(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("酷狗") || t.contains("kugou") || t.split_whitespace().any(|w| w == "kg")
}

/// 源文本判定（isNeteaseLikeSource）：「网易」/「netease」/ 独立词 wy。
pub fn is_netease_like_text(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("网易") || t.contains("netease") || t.split_whitespace().any(|w| w == "wy")
}

/// 网易云外链 URL（isNeteaseOuterUrl）：music.163.com 域名 + /song/media/outer/url 路径。
pub fn is_netease_outer_url(url: &str) -> bool {
    match Url::parse(url) {
        Ok(u) => {
            u.host_str().unwrap_or("").to_ascii_lowercase().ends_with("music.163.com")
                && u.path().to_ascii_lowercase().contains("/song/media/outer/url")
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_by_host() {
        assert_eq!(detect_media_platform("https://fsn.kugou.com/a.flac"), Some(MediaPlatform::Kugou));
        assert_eq!(detect_media_platform("https://"), None);
        assert_eq!(detect_media_platform("https://imge.kg.cc/KG/hash"), Some(MediaPlatform::Kugou)); // kg. 域名
        assert_eq!(detect_media_platform("https://www.haitangw.cc/api/kgqq/x"), Some(MediaPlatform::Kugou));
        assert_eq!(detect_media_platform("https://m801.music.126.net/obj/x"), Some(MediaPlatform::Netease));
        assert_eq!(detect_media_platform("https://music.163.com/song/media/outer/url?id=1"), Some(MediaPlatform::Netease));
        assert_eq!(detect_media_platform("http://frew.webpod1.kuwo.cn/resource/x.mp3"), Some(MediaPlatform::Kuwo));
        assert_eq!(detect_media_platform("https://imge.kuwo.cn/x"), Some(MediaPlatform::Kuwo));
        assert_eq!(detect_media_platform("https://music.joox.com/x"), Some(MediaPlatform::Joox));
        assert_eq!(detect_media_platform("https://upos-sz-mirror.bilivideo.com/x.m4s"), Some(MediaPlatform::Bilibili));
        assert_eq!(detect_media_platform("https://www.hdslb.com/x"), Some(MediaPlatform::Bilibili));
        assert_eq!(detect_media_platform("https://v3-web.douyin.com/bytescm/x"), Some(MediaPlatform::Qishui));
        assert_eq!(detect_media_platform("https://p3-sign.pstatp.com/x"), Some(MediaPlatform::Qishui));
        assert_eq!(detect_media_platform("https://example.com/plain"), None);
        assert_eq!(detect_media_platform("not a url"), None);
    }

    #[test]
    fn detect_by_path_fallback() {
        // 代理路径兜底（聚合后端形态）：域名不含平台词但路径含 /kgqq/ 等。
        assert_eq!(detect_media_platform("https://api.local/proxy/kgqq/hash1"), Some(MediaPlatform::Kugou));
        assert_eq!(detect_media_platform("https://api.local/proxy/kugou/hash1"), Some(MediaPlatform::Kugou));
        assert_eq!(detect_media_platform("https://api.local/proxy/netease/hash1"), Some(MediaPlatform::Netease));
        assert_eq!(detect_media_platform("https://api.local/proxy/wy/hash1"), Some(MediaPlatform::Netease));
        assert_eq!(detect_media_platform("https://api.local/proxy/kuwo/hash1"), Some(MediaPlatform::Kuwo));
        assert_eq!(detect_media_platform("https://api.local/proxy/kw/hash1"), Some(MediaPlatform::Kuwo));
        assert_eq!(detect_media_platform("https://api.local/proxy/joox/x"), Some(MediaPlatform::Joox));
        assert_eq!(detect_media_platform("https://api.local/proxy/qishui/x"), Some(MediaPlatform::Qishui));
        // 判定顺序：路径同时含 /kw/ 与 /wy/ 时 kugou→netease→kuwo 顺序决定归属。
        assert_eq!(detect_media_platform("https://api.local/wy/kw/x"), Some(MediaPlatform::Netease));
    }

    #[test]
    fn referer_origin_table() {
        assert_eq!(referer_for(MediaPlatform::Kugou), "https://www.kugou.com/");
        assert_eq!(referer_for(MediaPlatform::Netease), "https://music.163.com/");
        assert_eq!(referer_for(MediaPlatform::Kuwo), "http://www.kuwo.cn/");
        assert_eq!(referer_for(MediaPlatform::Joox), "https://www.joox.com/");
        assert_eq!(referer_for(MediaPlatform::Bilibili), "https://www.bilibili.com");
        assert_eq!(referer_for(MediaPlatform::Qishui), "https://www.douyin.com/");
        assert_eq!(origin_for(MediaPlatform::Netease), Some("https://music.163.com"));
        assert_eq!(origin_for(MediaPlatform::Bilibili), Some("https://www.bilibili.com"));
        assert_eq!(origin_for(MediaPlatform::Kuwo), Some("http://www.kuwo.cn"));
        assert_eq!(MediaPlatform::Kugou.as_str(), "kugou");
        assert_eq!(MediaPlatform::Qishui.as_str(), "qishui");
    }

    #[test]
    fn haitang_dynamic_referer() {
        assert_eq!(
            referer_for_url("https://www.haitangw.cc/api/kgqq/x").as_deref(),
            Some("https://www.haitangw.cc/")
        );
        assert_eq!(
            referer_for_url("http://fsn.kugou.com/a.flac").as_deref(),
            Some("https://www.kugou.com/")
        );
        assert_eq!(referer_for_url("https://example.com/x"), None);
    }

    #[test]
    fn source_text_and_outer_url() {
        assert!(is_kugou_like_text("酷狗音乐 top500"));
        assert!(is_kugou_like_text("My Kugou Source"));
        assert!(is_kugou_like_text("kg song"));
        assert!(!is_kugou_like_text("kgb agent")); // 独立词判定
        assert!(is_netease_like_text("网易云 wy"));
        assert!(!is_netease_like_text("wyjat"));
        assert!(is_netease_outer_url("https://music.163.com/song/media/outer/url?id=1.mp3"));
        assert!(!is_netease_outer_url("https://music.163.com/#/song?id=1"));
        assert!(!is_netease_outer_url("bad url"));
    }
}

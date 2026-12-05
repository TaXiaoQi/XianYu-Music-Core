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

// ─── Mobile/Watch media_url.dart 移植段 ──────────────────────────
//
// 基准：Mobile `lib/src/player/media_url.dart:38-171` 的
// `_isTrailingDirtyChar`/`_stripTrailingDirty`/`sanitizeMediaUrl`/
// `normalizeMediaRequestHeaders`；Watch `lib/src/player/media_url.dart`
// 同段（63-167 行）逐行核对一致（仅排版差异），语义完全相同。
//
// 与本文件既有 detect/referer 系的关系：平台判定与 Referer/Origin 静态表
// 复用 `detect_media_platform`/`referer_for`/`origin_for`/`referer_for_url`，
// 不重复判定逻辑；Dart 判定顺序（kugou→netease→kuwo→joox→bilibili→qishui）
// 与 `detect_media_platform` 一致。

/// URL 尾部脏字符（Dart `_isTrailingDirtyChar`：`, ; \` ' " > <`
/// 及各类弯引号/撇号/全角变体，和所有 ≤ U+0020 的控制/空白字符）。
fn is_trailing_dirty_char(c: char) -> bool {
    matches!(
        c,
        ',' | ';' | '`' | '\'' | '"' | '>' | '<'
            | '\u{2018}' | '\u{2019}' | '\u{201c}' | '\u{201d}'
            | '\u{201b}' | '\u{201f}' | '\u{2033}' | '\u{02b9}' | '\u{02ca}'
            | '\u{ff0c}' | '\u{ff1b}' | '\u{ff02}' | '\u{ff07}'
            | '\u{ff1e}' | '\u{ff1c}'
    ) || (c as u32) <= 0x20
}

/// 从首个 `https://`（其次 `http://`）起截取，并剥掉尾部脏字符。
/// 不含 http(s) 前缀 → 空串（Dart 返回 ''）。
pub fn sanitize_media_url(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let https_idx = raw.find("https://");
    let http_idx = raw.find("http://");
    let start = if https_idx.is_some() && http_idx.map_or(true, |p| https_idx.unwrap() <= p) {
        https_idx.unwrap()
    } else if let Some(p) = http_idx {
        p
    } else {
        return String::new();
    };
    raw[start..]
        .trim_end_matches(is_trailing_dirty_char)
        .to_string()
}

fn has_header(headers: &std::collections::HashMap<String, String>, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    headers.keys().any(|k| k.to_ascii_lowercase() == lower)
}

fn set_header_if_missing(headers: &mut std::collections::HashMap<String, String>, name: &str, value: &str) {
    if !has_header(headers, name) {
        headers.insert(name.to_string(), value.to_string());
    }
}

/// URL 级 Origin：Dart 为 Referer 去尾部 `/`（haitangw.cc 动态 Referer 同样适用）。
fn origin_for_url(url: &str) -> Option<String> {
    let referer = referer_for_url(url)?;
    Some(referer.trim_end_matches('/').to_string())
}

/// 请求头规整（纯函数）。
///
/// 输入：`url` 原始 URL；`current_headers` 现有请求头，JSON 契约：
/// - 传 `null` 或对象均可；对象中仅取「键/值 trim 后均非空」的字符串条目
///   （对应 Dart `Map<String, String>?` 的语义，非字符串条目被忽略）。
///
/// 输出：
/// - URL 清洗后为空或非 http(s) → 原样返回 `current_headers`（不过滤不补头）；
/// - 否则返回 JSON 对象：先过滤空键值，再按 `Accept` → 平台
///   `Referer`/`Origin` 顺序补缺失头（大小写不敏感的缺省判定）；
/// - 处理后头表为空 → 返回 JSON `null`（对应 Dart 返回 null）。
pub fn normalize_media_request_headers(url: &str, current_headers: &serde_json::Value) -> serde_json::Value {
    let cleaned = sanitize_media_url(url);
    if cleaned.is_empty() {
        return current_headers.clone();
    }
    let lower = cleaned.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return current_headers.clone();
    }

    let mut headers = std::collections::HashMap::new();
    if let serde_json::Value::Object(map) = current_headers {
        for (k, v) in map {
            let sv = v.as_str().unwrap_or("");
            if !k.trim().is_empty() && !sv.trim().is_empty() {
                headers.insert(k.clone(), sv.to_string());
            }
        }
    }
    set_header_if_missing(&mut headers, "Accept", "audio/*,*/*;q=0.8");

    if let Some(platform) = detect_media_platform(&cleaned) {
        // kugou 的 haitangw.cc 特例 Referer 为 `协议://host/`（动态），走
        // referer_for_url；其余平台与 Dart 静态表一致。
        if platform == MediaPlatform::Kugou {
            if let Some(referer) = referer_for_url(&cleaned) {
                let origin = referer.trim_end_matches('/').to_string();
                set_header_if_missing(&mut headers, "Referer", &referer);
                set_header_if_missing(&mut headers, "Origin", &origin);
            }
        } else {
            let referer = referer_for(platform);
            if let Some(origin) = origin_for_url(&cleaned) {
                set_header_if_missing(&mut headers, "Referer", referer);
                set_header_if_missing(&mut headers, "Origin", &origin);
            }
        }
    }

    if headers.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::to_value(headers).unwrap_or(serde_json::Value::Null)
    }
}

/// 同 [`normalize_media_request_headers`] 的 Map 形态：便于 Rust 侧调用方
/// 直接使用 `HashMap<String, String>`。`None` 对应 Dart 返回 null。
pub fn normalize_media_request_headers_map(
    url: &str,
    current_headers: Option<&std::collections::HashMap<String, String>>,
) -> Option<std::collections::HashMap<String, String>> {
    let json_in = match current_headers {
        Some(m) => serde_json::to_value(m).unwrap_or(serde_json::Value::Null),
        None => serde_json::Value::Null,
    };
    match normalize_media_request_headers(url, &json_in) {
        serde_json::Value::Object(map) => Some(
            map.into_iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
                .collect(),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_media_url_dart_cases() {
        // 无 http(s) 前缀 → 空
        assert_eq!(sanitize_media_url(""), "");
        assert_eq!(sanitize_media_url("not a url"), "");
        // 从首个 https:// 起
        assert_eq!(sanitize_media_url("  https://a.com/x.flac  "), "https://a.com/x.flac");
        assert_eq!(
            sanitize_media_url("prefix http://b.com/a.mp3"),
            "http://b.com/a.mp3"
        );
        // https 早于 http → 取 https
        assert_eq!(
            sanitize_media_url("x https://a.com/1 http://b.com/2"),
            "https://a.com/1 http://b.com/2"
        );
        // 尾部脏字符剥离（引号/逗号/分号/尖括号/空白）
        assert_eq!(sanitize_media_url("https://a.com/x.mp3\", '"), "https://a.com/x.mp3");
        // 非脏字符结尾不剥（Dart 只剥尾部连续脏字符）
        assert_eq!(sanitize_media_url("https://a.com/x.mp3\", 'end"), "https://a.com/x.mp3\", 'end");
        assert_eq!(sanitize_media_url("https://a.com/x.mp3，；＞＜"), "https://a.com/x.mp3");
        assert_eq!(sanitize_media_url("https://a.com/x.mp3  \n\t"), "https://a.com/x.mp3");
        assert_eq!(sanitize_media_url("https://a.com/x.mp3’”"), "https://a.com/x.mp3");
        // 未闭合括号不在脏字符集内，保留
        assert_eq!(sanitize_media_url("https://a.com/x(DJ"), "https://a.com/x(DJ");
        // 中段脏字符不动
        assert_eq!(sanitize_media_url("https://a.com/x,y.mp3"), "https://a.com/x,y.mp3");
    }

    #[test]
    fn normalize_headers_dart_cases() {
        use serde_json::json;
        // 非 http(s)：原样返回
        let raw = json!({"User-Agent": "ua"});
        assert_eq!(normalize_media_request_headers("", &raw), raw);
        assert_eq!(normalize_media_request_headers("ftp://a.com/x", &raw), raw);
        // 网易：补 Referer/Origin，Accept 不覆盖已有
        let got = normalize_media_request_headers(
            "  \"https://m801.music.126.net/obj/x.mp3\"  ",
            &json!({"Accept": "audio/*"}),
        );
        assert_eq!(got["Accept"], "audio/*");
        assert_eq!(got["Referer"], "https://music.163.com/");
        assert_eq!(got["Origin"], "https://music.163.com");
        // 酷狗
        let got = normalize_media_request_headers("https://fsn.kugou.com/a.flac", &json!(null));
        assert_eq!(got["Referer"], "https://www.kugou.com/");
        assert_eq!(got["Origin"], "https://www.kugou.com");
        // haitangw.cc 特例：动态 Referer
        let got = normalize_media_request_headers("https://www.haitangw.cc/api/kgqq/x", &json!(null));
        assert_eq!(got["Referer"], "https://www.haitangw.cc/");
        assert_eq!(got["Origin"], "https://www.haitangw.cc");
        // 酷我 http 表
        let got = normalize_media_request_headers("http://frew.webpod1.kuwo.cn/x.mp3", &json!(null));
        assert_eq!(got["Referer"], "http://www.kuwo.cn/");
        assert_eq!(got["Origin"], "http://www.kuwo.cn");
        // 汽水
        let got = normalize_media_request_headers("https://v3-web.douyin.com/x.m4s", &json!(null));
        assert_eq!(got["Referer"], "https://www.douyin.com/");
        assert_eq!(got["Origin"], "https://www.douyin.com");
        // B 站（Referer 无尾斜杠，Origin 同值）
        let got = normalize_media_request_headers("https://upos-sz-mirror.bilivideo.com/x.m4s", &json!(null));
        assert_eq!(got["Referer"], "https://www.bilibili.com");
        assert_eq!(got["Origin"], "https://www.bilibili.com");
        // 已有 Referer（大小写不同键）不覆盖：键名原样保留（Dart Map 大小写敏感）
        let got = normalize_media_request_headers(
            "https://music.joox.com/x",
            &json!({"referer": "https://keep.me"}),
        );
        assert_eq!(got["referer"], "https://keep.me");
        assert_eq!(got["Origin"], "https://www.joox.com");
        assert!(got.get("Referer").is_none());
        // 空键/空值被过滤；URL 有效时 Accept 兜底 → 非空（Dart 语义：
        // Accept 先于空判定，故 http(s) 输入永不返回 null）
        assert_eq!(
            normalize_media_request_headers("https://a.com/x", &json!({"A": "", "": "v"})),
            json!({"Accept": "audio/*,*/*;q=0.8"})
        );
        // 非 http(s) 时空表也原样返回（不过滤）
        assert_eq!(normalize_media_request_headers("abc", &json!({})), json!({}));
    }

    #[test]
    fn normalize_headers_map_variant() {
        let mut m = std::collections::HashMap::new();
        m.insert("Accept".to_string(), "audio/*".to_string());
        let got = normalize_media_request_headers_map("https://fsn.kugou.com/a", Some(&m)).unwrap();
        assert_eq!(got.get("Referer").map(String::as_str), Some("https://www.kugou.com/"));
        // 非 http(s) → 原样返回现有表（Some）
        assert!(normalize_media_request_headers_map("abc", Some(&m)).is_some());
        // 空表 + 无平台 → 只补 Accept（Dart 返回 {"Accept": ...}）
        let got = normalize_media_request_headers_map("https://a.com/x", None).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got.get("Accept").map(String::as_str), Some("audio/*,*/*;q=0.8"));
    }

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

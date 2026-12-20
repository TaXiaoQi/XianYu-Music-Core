use super::*;

#[test]
fn sanitize_media_url_dart_cases() {
    // 无 http(s) 前缀 → 空
    assert_eq!(sanitize_media_url(""), "");
    assert_eq!(sanitize_media_url("not a url"), "");
    // 从首个 https:// 起
    assert_eq!(
        sanitize_media_url("  https://a.com/x.flac  "),
        "https://a.com/x.flac"
    );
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
    assert_eq!(
        sanitize_media_url("https://a.com/x.mp3\", '"),
        "https://a.com/x.mp3"
    );
    // 非脏字符结尾不剥（Dart 只剥尾部连续脏字符）
    assert_eq!(
        sanitize_media_url("https://a.com/x.mp3\", 'end"),
        "https://a.com/x.mp3\", 'end"
    );
    assert_eq!(
        sanitize_media_url("https://a.com/x.mp3，；＞＜"),
        "https://a.com/x.mp3"
    );
    assert_eq!(
        sanitize_media_url("https://a.com/x.mp3  \n\t"),
        "https://a.com/x.mp3"
    );
    assert_eq!(
        sanitize_media_url("https://a.com/x.mp3’”"),
        "https://a.com/x.mp3"
    );
    // 未闭合括号不在脏字符集内，保留
    assert_eq!(
        sanitize_media_url("https://a.com/x(DJ"),
        "https://a.com/x(DJ"
    );
    // 中段脏字符不动
    assert_eq!(
        sanitize_media_url("https://a.com/x,y.mp3"),
        "https://a.com/x,y.mp3"
    );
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
    let got =
        normalize_media_request_headers("https://upos-sz-mirror.bilivideo.com/x.m4s", &json!(null));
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
    assert_eq!(
        normalize_media_request_headers("abc", &json!({})),
        json!({})
    );
}

#[test]
fn normalize_headers_map_variant() {
    let mut m = std::collections::HashMap::new();
    m.insert("Accept".to_string(), "audio/*".to_string());
    let got = normalize_media_request_headers_map("https://fsn.kugou.com/a", Some(&m)).unwrap();
    assert_eq!(
        got.get("Referer").map(String::as_str),
        Some("https://www.kugou.com/")
    );
    // 非 http(s) → 原样返回现有表（Some）
    assert!(normalize_media_request_headers_map("abc", Some(&m)).is_some());
    // 空表 + 无平台 → 只补 Accept（Dart 返回 {"Accept": ...}）
    let got = normalize_media_request_headers_map("https://a.com/x", None).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(
        got.get("Accept").map(String::as_str),
        Some("audio/*,*/*;q=0.8")
    );
}

#[test]
fn detect_by_host() {
    assert_eq!(
        detect_media_platform("https://fsn.kugou.com/a.flac"),
        Some(MediaPlatform::Kugou)
    );
    assert_eq!(detect_media_platform("https://"), None);
    assert_eq!(
        detect_media_platform("https://imge.kg.cc/KG/hash"),
        Some(MediaPlatform::Kugou)
    ); // kg. 域名
    assert_eq!(
        detect_media_platform("https://www.haitangw.cc/api/kgqq/x"),
        Some(MediaPlatform::Kugou)
    );
    assert_eq!(
        detect_media_platform("https://m801.music.126.net/obj/x"),
        Some(MediaPlatform::Netease)
    );
    assert_eq!(
        detect_media_platform("https://music.163.com/song/media/outer/url?id=1"),
        Some(MediaPlatform::Netease)
    );
    assert_eq!(
        detect_media_platform("http://frew.webpod1.kuwo.cn/resource/x.mp3"),
        Some(MediaPlatform::Kuwo)
    );
    assert_eq!(
        detect_media_platform("https://imge.kuwo.cn/x"),
        Some(MediaPlatform::Kuwo)
    );
    assert_eq!(
        detect_media_platform("https://music.joox.com/x"),
        Some(MediaPlatform::Joox)
    );
    assert_eq!(
        detect_media_platform("https://upos-sz-mirror.bilivideo.com/x.m4s"),
        Some(MediaPlatform::Bilibili)
    );
    assert_eq!(
        detect_media_platform("https://www.hdslb.com/x"),
        Some(MediaPlatform::Bilibili)
    );
    assert_eq!(
        detect_media_platform("https://v3-web.douyin.com/bytescm/x"),
        Some(MediaPlatform::Qishui)
    );
    assert_eq!(
        detect_media_platform("https://p3-sign.pstatp.com/x"),
        Some(MediaPlatform::Qishui)
    );
    assert_eq!(detect_media_platform("https://example.com/plain"), None);
    assert_eq!(detect_media_platform("not a url"), None);
}

#[test]
fn detect_by_path_fallback() {
    // 代理路径兜底（聚合后端形态）：域名不含平台词但路径含 /kgqq/ 等。
    assert_eq!(
        detect_media_platform("https://api.local/proxy/kgqq/hash1"),
        Some(MediaPlatform::Kugou)
    );
    assert_eq!(
        detect_media_platform("https://api.local/proxy/kugou/hash1"),
        Some(MediaPlatform::Kugou)
    );
    assert_eq!(
        detect_media_platform("https://api.local/proxy/netease/hash1"),
        Some(MediaPlatform::Netease)
    );
    assert_eq!(
        detect_media_platform("https://api.local/proxy/wy/hash1"),
        Some(MediaPlatform::Netease)
    );
    assert_eq!(
        detect_media_platform("https://api.local/proxy/kuwo/hash1"),
        Some(MediaPlatform::Kuwo)
    );
    assert_eq!(
        detect_media_platform("https://api.local/proxy/kw/hash1"),
        Some(MediaPlatform::Kuwo)
    );
    assert_eq!(
        detect_media_platform("https://api.local/proxy/joox/x"),
        Some(MediaPlatform::Joox)
    );
    assert_eq!(
        detect_media_platform("https://api.local/proxy/qishui/x"),
        Some(MediaPlatform::Qishui)
    );
    // 判定顺序：路径同时含 /kw/ 与 /wy/ 时 kugou→netease→kuwo 顺序决定归属。
    assert_eq!(
        detect_media_platform("https://api.local/wy/kw/x"),
        Some(MediaPlatform::Netease)
    );
}

#[test]
fn referer_origin_table() {
    assert_eq!(referer_for(MediaPlatform::Kugou), "https://www.kugou.com/");
    assert_eq!(
        referer_for(MediaPlatform::Netease),
        "https://music.163.com/"
    );
    assert_eq!(referer_for(MediaPlatform::Kuwo), "http://www.kuwo.cn/");
    assert_eq!(referer_for(MediaPlatform::Joox), "https://www.joox.com/");
    assert_eq!(
        referer_for(MediaPlatform::Bilibili),
        "https://www.bilibili.com"
    );
    assert_eq!(
        referer_for(MediaPlatform::Qishui),
        "https://www.douyin.com/"
    );
    assert_eq!(
        origin_for(MediaPlatform::Netease),
        Some("https://music.163.com")
    );
    assert_eq!(
        origin_for(MediaPlatform::Bilibili),
        Some("https://www.bilibili.com")
    );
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
    assert!(is_netease_outer_url(
        "https://music.163.com/song/media/outer/url?id=1.mp3"
    ));
    assert!(!is_netease_outer_url("https://music.163.com/#/song?id=1"));
    assert!(!is_netease_outer_url("bad url"));
}

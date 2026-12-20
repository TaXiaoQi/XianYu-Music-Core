use super::*;

// 用例对照 Mobile test/normalize_sheet_link_keyword_test.dart
#[test]
fn qq_n3_link_with_id_param() {
    let got = normalize_sheet_link_keyword(
        "https://i2.y.qq.com/n3/other/pages/details/playlist.html?id=2301168231&hosteuin=",
    )
    .unwrap();
    assert_eq!(got.id, "2301168231");
    assert_eq!(got.platform, SheetPlatform::Qq);
}

#[test]
fn qq_taoge_share_link() {
    let got = normalize_sheet_link_keyword(
        "https://i.y.qq.com/n2/m/share/details/taoge.html?hosteuin=xxx&id=8722212590",
    )
    .unwrap();
    assert_eq!(got.id, "8722212590");
    assert_eq!(got.platform, SheetPlatform::Qq);
}

#[test]
fn netease_kuwo_kugou_links() {
    let netease =
        normalize_sheet_link_keyword("https://music.163.com/playlist?id=7268074324&userid=1")
            .unwrap();
    assert_eq!(netease.id, "7268074324");
    assert_eq!(netease.platform, SheetPlatform::Netease);

    let kuwo = normalize_sheet_link_keyword("https://www.kuwo.cn/playlist_detail/123456").unwrap();
    assert_eq!(kuwo.id, "123456");
    assert_eq!(kuwo.platform, SheetPlatform::Kuwo);

    let kugou = normalize_sheet_link_keyword("https://www.kugou.com/playlist/99.html").unwrap();
    assert_eq!(kugou.id, "99");
    assert_eq!(kugou.platform, SheetPlatform::Kugou);
}

#[test]
fn pure_id_passthrough() {
    // 纯数字 ID（不足 6 位也允许，Dart `^\d+$` 分支）透传
    let got = normalize_sheet_link_keyword("2301168231").unwrap();
    assert_eq!(got.id, "2301168231");
    assert_eq!(got.platform, SheetPlatform::PureId);
    let got = normalize_sheet_link_keyword("  99  ").unwrap();
    assert_eq!(got.id, "99");
    assert_eq!(got.platform, SheetPlatform::PureId);
}

#[test]
fn non_link_input_not_extracted() {
    // 普通关键词不像链接 → None（原样透传语义）
    assert!(normalize_sheet_link_keyword("周杰伦精选").is_none());
    assert!(!looks_like_sheet_link_or_id("周杰伦精选"));
}

#[test]
fn unrecognized_link_not_extracted() {
    // 链接类但无 ID 模式 → None（调用方原样透传）
    assert!(normalize_sheet_link_keyword("https://example.com/x").is_none());
    assert!(looks_like_sheet_link_or_id("https://example.com/x"));
}

#[test]
fn link_like_detection() {
    assert!(looks_like_sheet_link_or_id("123456"));
    assert!(!looks_like_sheet_link_or_id("12345"));
    assert!(looks_like_sheet_link_or_id("http://x.cn/a"));
    assert!(looks_like_sheet_link_or_id("music.163.com/playlist"));
    assert!(looks_like_sheet_link_or_id("qishui.douyin.com/x"));
    assert!(!looks_like_sheet_link_or_id(""));
    assert!(!looks_like_sheet_link_or_id("abc"));
}

#[test]
fn playlist_path_and_special_patterns() {
    // /playlist/(\d+) 路径型（酷狗）
    let got = normalize_sheet_link_keyword("https://m.kugou.com/playlist/666.html").unwrap();
    assert_eq!(got.id, "666");
    // playsquare（QQ 广场）；注意 Dart 正则顺序下 ?id= 优先于 /playsquare/
    let got = normalize_sheet_link_keyword("https://y.qq.com/n/m/playsquare/888.html").unwrap();
    assert_eq!(got.id, "888");
    // /(\d+)\.html
    let got = normalize_sheet_link_keyword("https://www.kugou.com/playlist/42.html").unwrap();
    assert_eq!(got.id, "42");
}

#[test]
fn playlist_id_param() {
    let got =
        normalize_sheet_link_keyword("https://m.music.163.com/m/playlist?playlistId=3130").unwrap();
    assert_eq!(got.id, "3130");
}

#[test]
fn platform_as_str() {
    assert_eq!(SheetPlatform::PureId.as_str(), "pure_id");
    assert_eq!(SheetPlatform::Netease.as_str(), "netease");
    assert_eq!(SheetPlatform::Unknown.as_str(), "unknown");
}

// ── 以下对照桌面 playlistImportBase.ts:136-224 ──

#[test]
fn kugou_gcid_whole_text_passthrough() {
    // 桌面 kgGcidRegex：命中 → 整串透传（保留 gcid_ 前缀），位于
    // 路径正则之前。
    let got = normalize_sheet_link_keyword("gcid_SfS8f9asdfewr123").unwrap();
    assert_eq!(got.platform, SheetPlatform::Kugou);
    assert_eq!(got.id, "gcid_SfS8f9asdfewr123");
    // URL 内携带 gcid 同样整串透传（桌面 matchKg 同规则）。
    let got =
        normalize_sheet_link_keyword("https://www.kugou.com/song/gcid_abcDEF123/index").unwrap();
    assert_eq!(got.platform, SheetPlatform::Kugou);
    assert_eq!(got.id, "https://www.kugou.com/song/gcid_abcDEF123/index");
    // \w 不含 '-'：含连字符时 \w+ 只吃到连字符前，但仍命中 → 整串透传
    // （与 TS kgGcidRegex.test 行为一致）。
    let got = normalize_sheet_link_keyword("gcid_x-y").unwrap();
    assert_eq!(got.id, "gcid_x-y");
}

#[test]
fn kugou_global_collection_id_passthrough() {
    // 桌面 matchKg 兜底：contains('global_collection_id') → 整串透传。
    let got =
        normalize_sheet_link_keyword("https://www.kugou.com/global_collection_id/3_5_1_4450257")
            .unwrap();
    assert_eq!(got.platform, SheetPlatform::Kugou);
    assert_eq!(
        got.id,
        "https://www.kugou.com/global_collection_id/3_5_1_4450257"
    );
    // 路径正则优先：带数字 .html 的 gcid URL 仍先中 gcid 分支（整串）。
    let got = normalize_sheet_link_keyword("https://m.kugou.com/global_collection_id/index.html")
        .unwrap();
    assert_eq!(
        got.id,
        "https://m.kugou.com/global_collection_id/index.html"
    );
}

#[test]
fn netease_short_playlist_path() {
    // 桌面 wyRegex2：/playlist/(\d+)/\d+/ 形态。
    let got =
        normalize_sheet_link_keyword("https://music.163.com/playlist/7268074324/1422241/?userid=1")
            .unwrap();
    assert_eq!(got.id, "7268074324");
    assert_eq!(got.platform, SheetPlatform::Netease);
}

#[test]
fn netease_short_domain_163cn_tv() {
    // 桌面 wy 域名族含 163cn.tv 短链：像链接（平台推断含 163cn.tv），
    // 但无 ID 模式 → None（需先重定向展开，调用方原样透传）。
    let raw = "https://163cn.tv/abc123 (歌单分享)";
    assert!(looks_like_sheet_link_or_id(raw));
    assert!(normalize_sheet_link_keyword(raw).is_none());
}

#[test]
fn extract_first_url_from_mixed_text() {
    // URL_EXTRACTOR：首条 URL；排除字符集中止。
    assert_eq!(
        extract_first_url("看这个 https://music.163.com/playlist?id=1 分享").as_deref(),
        Some("https://music.163.com/playlist?id=1")
    );
    assert_eq!(
        extract_first_url("a<https://a.com/x>y").as_deref(),
        Some("https://a.com/x")
    );
    assert_eq!(extract_first_url("没有链接").is_none(), true);
    assert_eq!(extract_first_url("").is_none(), true);
}

#[test]
fn normalize_extracts_url_from_mixed_text() {
    // 混合文本：整串匹配失败 → 抽出第一条 URL 重试（桌面 parseLink 两段式）。
    let got = normalize_sheet_link_keyword(
        "分享给你 https://i.y.qq.com/n2/m/share/details/taoge.html?hosteuin=x&id=8722212590 快听",
    )
    .unwrap();
    assert_eq!(got.id, "8722212590");
    assert_eq!(got.platform, SheetPlatform::Qq);
}

#[test]
fn desktop_tx_domain_routing() {
    // 桌面 tx 域名族 c.y.qq.com / i.y.qq.com。
    for host in ["c.y.qq.com", "i.y.qq.com", "y.qq.com"] {
        let got = normalize_sheet_link_keyword(&format!(
            "https://{host}/base/fcgi-bin/u?__=x&id=12345678"
        ))
        .unwrap();
        assert_eq!(got.platform, SheetPlatform::Qq);
        assert_eq!(got.id, "12345678");
    }
}

#[test]
fn qq_share_link_missing_id_detects_feedback_link() {
    // 反馈原文形态：n3 分享页无 id 参数（hosteuin 按反馈拼，尾部截断）
    let raw = "https://i2.y.qq.com/n3/other/pages/details/playlist.html?platform=118&appshare=android_qq&appversion=20090508&hosteuin=oK6kowEAoK4z7eS5NK4F7i-";
    assert!(qq_share_link_missing_id(raw));
    assert!(normalize_sheet_link_keyword(raw).is_none());
    // 混合分享文本同样命中
    assert!(qq_share_link_missing_id(&format!("分享歌单 {raw} 快听")));
    // taoge.html 无 id 同理
    assert!(qq_share_link_missing_id(
        "https://i.y.qq.com/n2/m/share/details/taoge.html?hosteuin=abc"
    ));
}

#[test]
fn qq_share_link_missing_id_negative_cases() {
    // 带 id 的正常链接不算缺 id
    assert!(!qq_share_link_missing_id(
        "https://i.y.qq.com/n2/m/share/details/taoge.html?hosteuin=abc&id=8722212590"
    ));
    assert!(!qq_share_link_missing_id(
        "https://i2.y.qq.com/n3/other/pages/details/playlist.html?id=2301168231&hosteuin="
    ));
    // id=0 仍算带 id（直传宿主抓取按既有逻辑处理）
    assert!(!qq_share_link_missing_id(
        "https://i.y.qq.com/n2/m/share/details/taoge.html?hosteuin=abc&id=0"
    ));
    // 非 QQ 分享页不受影响
    assert!(!qq_share_link_missing_id(
        "https://music.163.com/playlist?id=7268074324"
    ));
    assert!(!qq_share_link_missing_id(
        "https://y.qq.com/n/yqq/album.html"
    ));
}

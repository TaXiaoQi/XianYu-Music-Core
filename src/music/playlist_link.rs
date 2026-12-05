//! 歌单分享链接规范化单点实现（对齐 Mobile `plugin_catalog.dart` 的
//! `looksLikeSheetLinkOrId` + `normalizeSheetLinkKeyword`，并补齐桌面
//! `playlistImportBase.parseLink`（playlistImportBase.ts:136-224）的差异）。
//!
//! 桌面差异点（本文件在 Dart 7 条平台正则基础上补充，既有行为不变）：
//! - 酷狗 gcid：`gcid_(\w+)` 命中 → 平台 Kugou、ID 整串透传（保留 gcid_
//!   前缀；对齐桌面 `kgGcidRegex`，位于所有路径正则之前的优先位）；
//! - 酷狗 global_collection_id：包含 `global_collection_id` → 平台
//!   Kugou、ID 整串透传（对齐桌面 matchKg 兜底分支，路径正则都不中时）；
//! - 网易短链：`/playlist/(\d+)/\d+/` 形态（桌面 wyRegex2；Core 的
//!   `/playlist/(\d+)` 路径正则是其超集，显式补入仅作行为对照标注）；
//! - URL 抽取预处理：`extract_first_url`（照搬桌面 URL_EXTRACTOR 的字符
//!   排除集），normalize 内部整串匹配失败后再用抽出的第一条 URL 重试
//!   （对齐桌面 parseLink 的「直接匹配 → 逐 URL 匹配」两段式）。
//!
//! 背景：部分插件（如 BakaMusic QQ[T]）的 URL 正则有缺陷，
//! `playlist.html?id=...` 解析不出 ID（只有 `&id=` 才命中），直接传 URL
//! 会导致插件把链接当搜索词。插件普遍支持纯数字 ID（musicfree 标准协议）。
//!
//! 与 Dart 行为对齐说明：Dart 版无法识别时返回原串，这里以 `None` 表示
//! "未提取到 ID，调用方应原样透传输入"。

use regex::Regex;

/// 歌单所属平台。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetPlatform {
    /// 纯数字 ID 输入，无法（也无需）判断平台。
    PureId,
    Netease,
    Kugou,
    Kuwo,
    Qq,
    Qishui,
    Douyin,
    /// 链接类但域名未匹配已知平台。
    Unknown,
}

impl SheetPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PureId => "pure_id",
            Self::Netease => "netease",
            Self::Kugou => "kugou",
            Self::Kuwo => "kuwo",
            Self::Qq => "qq",
            Self::Qishui => "qishui",
            Self::Douyin => "douyin",
            Self::Unknown => "unknown",
        }
    }
}

/// 规范化结果：平台 + 纯歌单 ID。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedSheetLink {
    pub platform: SheetPlatform,
    pub id: String,
}

/// 判断输入是否像歌单分享链接或纯数字歌单 ID。
/// 自己的歌单只能靠链接/ID 精确导入，公开搜索搜不到。
/// 对齐 Dart `looksLikeSheetLinkOrId`：纯数字 ≥6 位，或含 http(s)://、
/// 常见域名/平台关键词。
pub fn looks_like_sheet_link_or_id(keyword: &str) -> bool {
    let t = keyword.trim().to_lowercase();
    if t.is_empty() {
        return false;
    }
    static PURE_ID: once_cell_lite::OnceCell<Regex> = once_cell_lite::OnceCell::new();
    static LINKISH: once_cell_lite::OnceCell<Regex> = once_cell_lite::OnceCell::new();
    let pure_id = PURE_ID.get_or_init(|| Regex::new(r"^\d{6,}$").unwrap());
    if pure_id.is_match(&t) {
        return true;
    }
    let linkish = LINKISH.get_or_init(|| {
        Regex::new(
            r"https?://|\.com|\.cn|\.cc|netease|kugou|kuwo|qishui|douyin|qq\.com|gcid_|global_collection_id",
        )
        .unwrap()
    });
    linkish.is_match(&t)
}

/// 从混合文本中抽取第一条 URL（照搬桌面 URL_EXTRACTOR：
/// `https?:\/\/[^\s<>"{}|\\^`[\]]+`，即遇空白与 `<>"{}|\^`[]` 终止）。
/// 供 `normalize_sheet_link_keyword` 内部预处理，也可独立使用。
pub fn extract_first_url(text: &str) -> Option<String> {
    static URL_RE: once_cell_lite::OnceCell<Regex> = once_cell_lite::OnceCell::new();
    URL_RE
        .get_or_init(|| Regex::new(r#"https?://[^\s<>"{}|\\^`\[\]]+"#).unwrap())
        .find(text)
        .map(|m| m.as_str().to_string())
}

/// 从链接类输入提取纯歌单 ID（供插件 importMusicSheet 使用）。
/// 返回 `None` 表示未提取到 ID（含纯数字以外的原样输入），调用方应
/// 原样透传 `input`。纯数字 ID 透传为 [`SheetPlatform::PureId`]。
/// 对齐 Dart `normalizeSheetLinkKeyword` 的 7 条平台正则及匹配顺序。
pub fn normalize_sheet_link_keyword(input: &str) -> Option<NormalizedSheetLink> {
    let t = input.trim();
    // 纯数字 ID 透传（对齐 Dart：`^\d+$` 原样返回，先于 link-like 判定）
    static PURE: once_cell_lite::OnceCell<Regex> = once_cell_lite::OnceCell::new();
    if PURE
        .get_or_init(|| Regex::new(r"^\d+$").unwrap())
        .is_match(t)
    {
        return Some(NormalizedSheetLink {
            platform: SheetPlatform::PureId,
            id: t.to_string(),
        });
    }
    if !looks_like_sheet_link_or_id(t) {
        return None;
    }

    // URL 抽取预处理（对齐桌面 parseLink 两段式）：先整串匹配，失败再对
    // 混合文本抽出的第一条 URL 重试。
    let extracted = extract_first_url(t);
    let mut candidates: Vec<&str> = vec![t];
    if let Some(u) = &extracted {
        if u.as_str() != t {
            candidates.push(u.as_str());
        }
    }
    for cand in candidates {
        if let Some(hit) = match_sheet_patterns(cand) {
            return Some(hit);
        }
    }
    None
}

/// 7 条平台正则 + 桌面酷狗 gcid / global_collection_id 两分支（对齐桌面
/// matchKg 的优先级顺序：gcid → 路径正则 → global_collection_id）。
fn match_sheet_patterns(text: &str) -> Option<NormalizedSheetLink> {
    static GCID: once_cell_lite::OnceCell<Regex> = once_cell_lite::OnceCell::new();
    static PATTERNS: once_cell_lite::OnceCell<Vec<Regex>> = once_cell_lite::OnceCell::new();

    // 酷狗 gcid（桌面 kgGcidRegex `gcid_(\w+)`）：命中则整串透传，
    // ID 保留 gcid_ 前缀。
    if GCID
        .get_or_init(|| Regex::new(r"gcid_(\w+)").unwrap())
        .is_match(text)
    {
        return Some(NormalizedSheetLink {
            platform: SheetPlatform::Kugou,
            id: text.to_string(),
        });
    }

    let patterns = PATTERNS.get_or_init(|| {
        vec![
            Regex::new(r"/playlist/(\d+)").unwrap(),
            // 网易短链形态（桌面 wyRegex2 `/playlist/(\d+)/\d+/.+`）：上一条
            // 已是超集，显式列出仅为行为对照。
            Regex::new(r"/playlist/(\d+)/\d+/.+").unwrap(),
            Regex::new(r"[?&]id=(\d+)").unwrap(),
            Regex::new(r"playlistId=(\d+)").unwrap(),
            Regex::new(r"playlists?_detail/(\d+)").unwrap(),
            Regex::new(r"/playsquare/(\d+)").unwrap(),
            Regex::new(r"/(\d+)\.html").unwrap(),
            Regex::new(r"/special/(?:single/)?(\d+)").unwrap(),
        ]
    });
    for re in patterns {
        if let Some(m) = re.captures(text) {
            return Some(NormalizedSheetLink {
                platform: platform_from_url(text),
                id: m.get(1).unwrap().as_str().to_string(),
            });
        }
    }

    // 酷狗 global_collection_id：整串透传（桌面 matchKg 兜底分支，
    // `text.includes('global_collection_id')`，语义与 gcid 相同）。
    if text.contains("global_collection_id") {
        return Some(NormalizedSheetLink {
            platform: SheetPlatform::Kugou,
            id: text.to_string(),
        });
    }
    None
}

/// 依据 URL 域名推断平台（仅作元信息标注，不影响 ID 提取）。
fn platform_from_url(t: &str) -> SheetPlatform {
    let lower = t.to_lowercase();
    if lower.contains("music.163.com")
        || lower.contains("netease")
        || lower.contains("163cn.tv")
        || lower.contains("y.music.163.com")
    {
        SheetPlatform::Netease
    } else if lower.contains("kugou") {
        SheetPlatform::Kugou
    } else if lower.contains("kuwo") {
        SheetPlatform::Kuwo
    } else if lower.contains("qq.com") {
        SheetPlatform::Qq
    } else if lower.contains("qishui") || lower.contains("douyin") {
        SheetPlatform::Qishui
    } else {
        SheetPlatform::Unknown
    }
}

/// 判断输入是否为「缺歌单 id 的 QQ 分享页链接」：y.qq.com 的
/// playlist.html / taoge.html 分享页，提取不出任何歌单 id。
///
/// 背景（实测结论）：QQ 客户端部分分享路径产出无 id 链接
/// （`i2.y.qq.com/n3/other/pages/details/playlist.html?platform=118&…&hosteuin=…`），
/// 抓页返回 200 且 `window.__ssrFirstPageData__={"error":{}}`（正文「歌单不存在」）；
/// 页面 bundle 明确要求 query.id 必须存在才发请求，hosteuin 仅是加密的
/// 分享者 uin（API `uniform_get_Dissinfo` 的 enc_host_uin 伴随参数），
/// 链接本身不含歌单身份，任何接口都换不出 disstid。
/// 调用方识别到此形态应跳过「把 URL 当关键词直传插件」的链路
/// （部分插件 URL 正则有缺陷，会把链接当搜索词导入到无关歌单），
/// 直接走宿主 QQ 抓取兜底；仍失败则终止该音源导入。
pub fn qq_share_link_missing_id(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    if !t.contains("y.qq.com") {
        return false;
    }
    let share_page = t.contains("playlist.html") || t.contains("taoge.html");
    if !share_page {
        return false;
    }
    static ID: once_cell_lite::OnceCell<Regex> = once_cell_lite::OnceCell::new();
    let has_id = ID
        .get_or_init(|| {
            Regex::new(r#"[?&]id=\d+|/playlist/\d+|/playsquare/\d+|"?(disstid|dissid)"?\s*:"#)
                .unwrap()
        })
        .is_match(&t);
    !has_id
}

/// 极简 OnceCell：本项目不额外引入 once_cell 依赖，用 std 同步原语实现。
mod once_cell_lite {
    use std::sync::OnceLock;

    pub struct OnceCell<T>(OnceLock<T>);

    impl<T> OnceCell<T> {
        pub const fn new() -> Self {
            Self(OnceLock::new())
        }

        pub fn get_or_init<F: FnOnce() -> T>(&self, f: F) -> &T {
            self.0.get_or_init(f)
        }
    }
}

#[cfg(test)]
mod tests {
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
        let netease = normalize_sheet_link_keyword(
            "https://music.163.com/playlist?id=7268074324&userid=1",
        )
        .unwrap();
        assert_eq!(netease.id, "7268074324");
        assert_eq!(netease.platform, SheetPlatform::Netease);

        let kuwo = normalize_sheet_link_keyword("https://www.kuwo.cn/playlist_detail/123456")
            .unwrap();
        assert_eq!(kuwo.id, "123456");
        assert_eq!(kuwo.platform, SheetPlatform::Kuwo);

        let kugou =
            normalize_sheet_link_keyword("https://www.kugou.com/playlist/99.html").unwrap();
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
        let got =
            normalize_sheet_link_keyword("https://y.qq.com/n/m/playsquare/888.html").unwrap();
        assert_eq!(got.id, "888");
        // /(\d+)\.html
        let got = normalize_sheet_link_keyword("https://www.kugou.com/playlist/42.html").unwrap();
        assert_eq!(got.id, "42");
    }

    #[test]
    fn playlist_id_param() {
        let got = normalize_sheet_link_keyword(
            "https://m.music.163.com/m/playlist?playlistId=3130",
        )
        .unwrap();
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
        let got = normalize_sheet_link_keyword(
            "https://www.kugou.com/song/gcid_abcDEF123/index",
        )
        .unwrap();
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
        let got = normalize_sheet_link_keyword(
            "https://www.kugou.com/global_collection_id/3_5_1_4450257",
        )
        .unwrap();
        assert_eq!(got.platform, SheetPlatform::Kugou);
        assert_eq!(
            got.id,
            "https://www.kugou.com/global_collection_id/3_5_1_4450257"
        );
        // 路径正则优先：带数字 .html 的 gcid URL 仍先中 gcid 分支（整串）。
        let got = normalize_sheet_link_keyword(
            "https://m.kugou.com/global_collection_id/index.html",
        )
        .unwrap();
        assert_eq!(got.id, "https://m.kugou.com/global_collection_id/index.html");
    }

    #[test]
    fn netease_short_playlist_path() {
        // 桌面 wyRegex2：/playlist/(\d+)/\d+/ 形态。
        let got = normalize_sheet_link_keyword(
            "https://music.163.com/playlist/7268074324/1422241/?userid=1",
        )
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
        assert!(qq_share_link_missing_id(&format!(
            "分享歌单 {raw} 快听"
        )));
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
        assert!(!qq_share_link_missing_id("https://y.qq.com/n/yqq/album.html"));
    }
}

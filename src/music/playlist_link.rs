//! 歌单分享链接规范化单点实现（对齐 Mobile `plugin_catalog.dart` 的
//! `looksLikeSheetLinkOrId` + `normalizeSheetLinkKeyword`，与桌面端
//! `playlistImportBase.parseLink` 同规则）。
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
        Regex::new(r"https?://|\.com|\.cn|\.cc|netease|kugou|kuwo|qishui|douyin|qq\.com")
            .unwrap()
    });
    linkish.is_match(&t)
}

/// 从链接类输入提取纯歌单 ID（供插件 importMusicSheet 使用）。
/// 返回 `None` 表示未提取到 ID（含纯数字以外的原样输入），调用方应
/// 原样透传 `input`。纯数字 ID 透传为 [`SheetPlatform::PureId`]。
/// 对齐 Dart `normalizeSheetLinkKeyword` 的 7 条平台正则及匹配顺序。
pub fn normalize_sheet_link_keyword(input: &str) -> Option<NormalizedSheetLink> {
    static PATTERNS: once_cell_lite::OnceCell<Vec<Regex>> = once_cell_lite::OnceCell::new();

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

    let patterns = PATTERNS.get_or_init(|| {
        vec![
            Regex::new(r"/playlist/(\d+)").unwrap(),
            Regex::new(r"[?&]id=(\d+)").unwrap(),
            Regex::new(r"playlistId=(\d+)").unwrap(),
            Regex::new(r"playlists?_detail/(\d+)").unwrap(),
            Regex::new(r"/playsquare/(\d+)").unwrap(),
            Regex::new(r"/(\d+)\.html").unwrap(),
            Regex::new(r"/special/(?:single/)?(\d+)").unwrap(),
        ]
    });
    for re in patterns {
        if let Some(m) = re.captures(t) {
            return Some(NormalizedSheetLink {
                platform: platform_from_url(t),
                id: m.get(1).unwrap().as_str().to_string(),
            });
        }
    }
    None
}

/// 依据 URL 域名推断平台（仅作元信息标注，不影响 ID 提取）。
fn platform_from_url(t: &str) -> SheetPlatform {
    let lower = t.to_lowercase();
    if lower.contains("music.163.com") || lower.contains("netease") {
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
}

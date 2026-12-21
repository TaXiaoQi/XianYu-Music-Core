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
    let pure_id = PURE_ID.get_or_init(|| Regex::new(r"^\d{6,}$").expect("内置静态正则必须可编译"));
    if pure_id.is_match(&t) {
        return true;
    }
    let linkish = LINKISH.get_or_init(|| {
        Regex::new(
            r"https?://|\.com|\.cn|\.cc|netease|kugou|kuwo|qishui|douyin|qq\.com|gcid_|global_collection_id",
        )
        .expect("static regex must compile")
    });
    linkish.is_match(&t)
}

/// 从混合文本中抽取第一条 URL（照搬桌面 URL_EXTRACTOR：
/// `https?:\/\/[^\s<>"{}|\\^`[\]]+`，即遇空白与 `<>"{}|\^`[]` 终止）。
/// 供 `normalize_sheet_link_keyword` 内部预处理，也可独立使用。
pub fn extract_first_url(text: &str) -> Option<String> {
    static URL_RE: once_cell_lite::OnceCell<Regex> = once_cell_lite::OnceCell::new();
    URL_RE
        .get_or_init(|| {
            Regex::new(r#"https?://[^\s<>"{}|\\^`\[\]]+"#).expect("内置静态正则必须可编译")
        })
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
        .get_or_init(|| Regex::new(r"^\d+$").expect("内置静态正则必须可编译"))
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
        .get_or_init(|| Regex::new(r"gcid_(\w+)").expect("内置静态正则必须可编译"))
        .is_match(text)
    {
        return Some(NormalizedSheetLink {
            platform: SheetPlatform::Kugou,
            id: text.to_string(),
        });
    }

    let patterns = PATTERNS.get_or_init(|| {
        vec![
            Regex::new(r"/playlist/(\d+)").expect("内置静态正则必须可编译"),
            // 网易短链形态（桌面 wyRegex2 `/playlist/(\d+)/\d+/.+`）：上一条
            // 已是超集，显式列出仅为行为对照。
            Regex::new(r"/playlist/(\d+)/\d+/.+").expect("内置静态正则必须可编译"),
            Regex::new(r"[?&]id=(\d+)").expect("内置静态正则必须可编译"),
            Regex::new(r"playlistId=(\d+)").expect("内置静态正则必须可编译"),
            Regex::new(r"playlists?_detail/(\d+)").expect("内置静态正则必须可编译"),
            Regex::new(r"/playsquare/(\d+)").expect("内置静态正则必须可编译"),
            Regex::new(r"/(\d+)\.html").expect("内置静态正则必须可编译"),
            Regex::new(r"/special/(?:single/)?(\d+)").expect("内置静态正则必须可编译"),
        ]
    });
    for re in patterns {
        if let Some(m) = re.captures(text) {
            return Some(NormalizedSheetLink {
                platform: platform_from_url(text),
                id: m
                    .get(1)
                    .expect("regex has capture group 1")
                    .as_str()
                    .to_string(),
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
                .expect("内置静态正则必须可编译")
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
#[path = "playlist_link_tests.rs"]
mod tests;

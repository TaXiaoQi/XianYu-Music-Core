//! 网盘音频文件名解析（移植自 Mobile `lib/src/cloud/cloud_filename.dart` 与
//! Desktop `src/services/cloud/cloudFilename.ts`，两端同构）。
//!
//! 与本地扫描用的 [`crate::filename_meta`] 规则不同：本模块面向网盘展示
//! 与日推候选匹配，剔除音质标签括号、剥离前导序号、剔除 feat 标注，
//! 并按分隔符优先级拆「歌名 - 歌手」。

use regex::Regex;
use std::sync::OnceLock;

const AUDIO_EXTS: &[&str] = &[
    "mp3", "flac", "m4a", "aac", "wav", "ogg", "opus", "ape", "wma", "aiff",
];

const TAG_KEYWORDS: &[&str] = &[
    "flac", "无损", "hi-res", "sq", "hq", "dsd", "320k", "128k", "ape", "wav", "全辑", "伴奏",
    "dj版", "live",
];

/// 网盘文件名拆分结果。`artist` 为 `None` 表示单段命名（无分隔符）或歌手段无效。
/// `quality_tags` 收集被剔除的音质/来源标签括号原文（本模块扩展，Dart/TS 仅剔除不收集）。
#[derive(Debug, Clone, PartialEq)]
pub struct CloudFilenameParts {
    pub title: String,
    pub artist: Option<String>,
    pub quality_tags: Vec<String>,
}

/// 中英文括号包裹的分组：【…】[…]（…）（…）
fn bracket_group() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[【\[(（][^\]】)）]*[】\])）]").expect("内置静态正则必须可编译"))
}

/// 前导曲目序号（01. / 02 - / 03_ / 01、/ 01– 等）
fn leading_index() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{1,3}\s*[.\-–—－、_]\s*").expect("内置静态正则必须可编译"))
}

/// 歌手段的合作标注括号（feat/ft/featuring/with，不区分大小写）
fn feat_group() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\s*[（(][^）)]*(?:feat|ft|featuring|with)[^）)]*[）)]")
            .expect("内置静态正则必须可编译")
    })
}

/// 去扩展名与音质/来源标签（括号包裹形式整体剔除），返回 (清理后文件名, 被剔除的标签括号列表)。
fn clean_cloud_filename(raw: &str) -> (String, Vec<String>) {
    let mut name = raw.trim().to_string();
    if let Some(dot) = name.rfind('.') {
        if dot > 0 {
            let ext = name[dot + 1..].to_lowercase();
            if AUDIO_EXTS.contains(&ext.as_str()) {
                name.truncate(dot);
            }
        }
    }
    let mut removed = Vec::new();
    let mut out = String::new();
    let mut last = 0usize;
    for m in bracket_group().find_iter(&name) {
        let low = m.as_str().to_lowercase();
        if TAG_KEYWORDS.iter().any(|k| low.contains(k)) {
            out.push_str(&name[last..m.start()]);
            removed.push(m.as_str().to_string());
            last = m.end();
        }
    }
    out.push_str(&name[last..]);
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    (collapsed.trim().to_string(), removed)
}

/// 文件名 → {title, artist, quality_tags}。
///
/// 分隔符优先级：`' - '` > `'–'` > `'—'` > `'－'` > `'-'` > `'_'`；
/// 两段默认段1=歌名、段2=歌手；三段以上余段并回歌手；单段整体作歌名。
/// 歌名段剥离前导曲目序号，歌手段剔除 feat 合作标注括号、纯数字段不算歌手。
/// 完全无有效内容的极端输入回退为 `{title: raw（trim）, artist: None}`。
pub fn cloud_split_filename(raw: &str) -> CloudFilenameParts {
    let (cleaned, quality_tags) = clean_cloud_filename(raw);
    let name = leading_index().replace(&cleaned, "").trim().to_string();
    if name.is_empty() {
        return CloudFilenameParts {
            title: raw.to_string(),
            artist: None,
            quality_tags,
        };
    }

    let segments: Vec<&str> = if name.contains(" - ") {
        name.split(" - ").collect()
    } else if name.contains('–') {
        name.split('–').collect()
    } else if name.contains('—') {
        name.split('—').collect()
    } else if name.contains('－') {
        name.split('－').collect()
    } else if name.contains('-') {
        name.split('-').collect()
    } else if name.contains('_') {
        name.split('_').collect()
    } else {
        return CloudFilenameParts {
            title: name,
            artist: None,
            quality_tags,
        };
    };

    if segments.len() < 2 {
        return CloudFilenameParts {
            title: name,
            artist: None,
            quality_tags,
        };
    }
    let s1 = segments[0].trim();
    let mut s2 = segments[1..].join(" - ").trim().to_string();
    if !s2.is_empty() {
        s2 = feat_group().replace_all(&s2, "").trim().to_string();
    }
    let is_pure_number = !s2.is_empty() && s2.chars().all(|c| c.is_ascii_digit());
    let artist_valid = !s2.is_empty() && !is_pure_number;
    let (title, artist) = if s1.is_empty() {
        (s2.clone(), None)
    } else if !artist_valid {
        (s1.to_string(), None)
    } else {
        (s1.to_string(), Some(s2))
    };
    CloudFilenameParts {
        title,
        artist,
        quality_tags,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 歌名歌手常规拆分() {
        // 主流网盘命名是「歌名 - 歌手」
        let p = cloud_split_filename("天天 - 陶喆.flac");
        assert_eq!(p.title, "天天");
        assert_eq!(p.artist.as_deref(), Some("陶喆"));
        assert!(p.quality_tags.is_empty());
        // 主流网盘命名是「歌名 - 歌手」
        let p2 = cloud_split_filename("7 Years-Lukas Graham.mp3");
        assert_eq!(p2.title, "7 Years");
        assert_eq!(p2.artist.as_deref(), Some("Lukas Graham"));
    }

    #[test]
    fn 音质标签括号剔除并收集() {
        let p = cloud_split_filename("晴天 (FLAC) [无损] 周杰伦.mp3");
        assert_eq!(p.title, "晴天 周杰伦");
        assert_eq!(
            p.quality_tags,
            vec!["(FLAC)".to_string(), "[无损]".to_string()]
        );
        let p2 = cloud_split_filename("歌名 (HQ)（伴奏）.m4a");
        assert_eq!(p2.title, "歌名");
        assert_eq!(p2.quality_tags.len(), 2);
    }

    #[test]
    fn 非标签括号保留() {
        // 注意：'live' 在 TAG_KEYWORDS 中，含 live 的括号会被剔除（与两端一致）
        let p = cloud_split_filename("歌名 (钢琴版) - 歌手.flac");
        assert_eq!(p.title, "歌名 (钢琴版)");
        assert_eq!(p.artist.as_deref(), Some("歌手"));
        assert!(p.quality_tags.is_empty());
    }

    #[test]
    fn 前导序号剥离_多分隔符优先级() {
        let p = cloud_split_filename("01. 歌名 - 歌手.mp3");
        assert_eq!(p.title, "歌名");
        assert_eq!(p.artist.as_deref(), Some("歌手"));
        // em dash 优先于半角连字符
        let p2 = cloud_split_filename("歌名—歌手-A.mp3");
        assert_eq!(p2.title, "歌名");
        assert_eq!(p2.artist.as_deref(), Some("歌手-A"));
        let p3 = cloud_split_filename("歌名_歌手.mp3");
        assert_eq!(p3.title, "歌名");
        assert_eq!(p3.artist.as_deref(), Some("歌手"));
    }

    #[test]
    fn 歌手段feat剔除与纯数字段() {
        let p = cloud_split_filename("歌名 - 歌手 (feat. 某人) [320k].mp3");
        assert_eq!(p.title, "歌名");
        assert_eq!(p.artist.as_deref(), Some("歌手"));
        // 纯数字段不算歌手
        let p2 = cloud_split_filename("歌名 - 128.mp3");
        assert_eq!(p2.title, "歌名");
        assert_eq!(p2.artist, None);
    }

    #[test]
    fn 单段与三段以上余段并回歌手() {
        let p = cloud_split_filename("就是这首歌.mp3");
        assert_eq!(p.title, "就是这首歌");
        assert_eq!(p.artist, None);
        let p2 = cloud_split_filename("歌名 - 歌手 - 精选版.mp3");
        assert_eq!(p2.title, "歌名");
        assert_eq!(p2.artist.as_deref(), Some("歌手 - 精选版"));
    }

    #[test]
    fn 空文件名回退原始输入() {
        let p = cloud_split_filename("(FLAC) [无损].mp3");
        // 清理后无内容 → 回退 title=raw.trim()
        assert_eq!(p.title, "(FLAC) [无损].mp3");
        assert_eq!(p.artist, None);
        assert_eq!(p.quality_tags.len(), 2);
    }
}

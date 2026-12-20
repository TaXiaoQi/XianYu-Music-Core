//! 插件同名替换护栏单点实现（防漂移）。
//!
//! 收敛两端实现：
//! - Mobile：`lib/src/plugin/plugin_provider.dart` `installFromScript` 同名
//!   替换护栏段（namesakes 过滤 → 同格式版本比较 → 原位替换迁移）。
//! - Desktop：`src/services/domain/pluginSubscriptions.ts`
//!   `installSinglePluginScript`（同名护栏 → 换 id 迁移）。
//!
//! ## 对齐语义（护栏分支单点）
//!
//! 输入 `old` 为「存储中与新脚本同名的旧插件」（None = 无同名，直接新增）；
//! 两端的同名判定差异见 [`namesake_match`]。
//!
//! 分支（按两端实际行为命名 [`ReplaceAction`]）：
//! 1. 无同名旧插件 → [`ReplaceAction::Install`]（append 新记录）。
//! 2. `skip_version_check`（桌面订阅「跳过版本检查」豁免）→ 护栏整体旁路；
//!    id 相同折叠为 [`ReplaceAction::SilentUpdate`]，id 不同折叠为
//!    [`ReplaceAction::ReplaceWithMigration`]（注意：桌面端 skip 时连换 id
//!    迁移也一并跳过直接 addPluginSource，属端上执行层差异，判定层面均为
//!    「放行」）。
//! 3. `old_id == new_id`（同名同 id，脚本字节被外部更新）→
//!    [`ReplaceAction::SilentUpdate`]：Mobile namesake 过滤排除 `s.id == id`，
//!    Desktop 迁移分支要求 `existing.id !== source.id`，两端均直接覆盖原记录。
//! 4. 同格式且 `compare_versions(new.version, old.version) <= 0` →
//!    [`ReplaceAction::Reject`]（新版本未更高；云同步重复下发的根因拦截）。
//!    版本空串归一为 `"0"` 后比较（Mobile `mVersion.isEmpty ? '0'`）。
//! 5. 其余（跨格式迁移——MusicFree 兼容脚本 → Baka V2 首行标记脚本会重置
//!    版本号，豁免版本比较；或同格式版本提升）→
//!    [`ReplaceAction::ReplaceWithMigration`]：端上执行别名表迁移、用户变量
//!    迁移、云端记账、清墓碑（两端流程一致，执行细节留在端上）。
//!
//! ## 两端已知差异（判定层面之外，端上各自保留）
//!
//! - 同名判定：Mobile 对两侧名字做 `stripInvisibleChars + trim` 归一
//!   （BakaMusic 等插件在 name 里塞零宽字符规避审查），且排除内置插件
//!   （`!s.isBuiltin`）；桌面为 `p.name === source.name` 精确匹配。
//!   Core 提供 [`strip_invisible_chars`] + [`namesake_match`] 单点，
//!   桌面端可选用归一判定（选择与 Mobile 一致的方案）。
//! - 桌面有 `skipVersionCheck` 入口；Mobile 无此参数（恒 false）。

use crate::version::compare_versions;
use std::cmp::Ordering;

/// 插件格式（桌面 `PluginFormat` / Mobile `PluginFormat` 并集）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PluginFormat {
    Lx,
    MusicFree,
    Baka,
    Anime,
    Unknown,
}

impl PluginFormat {
    /// 桌面持久化字符串（`'lx' | 'musicfree' | 'baka' | 'anime' | 'unknown'`）。
    pub fn as_str(self) -> &'static str {
        match self {
            PluginFormat::Lx => "lx",
            PluginFormat::MusicFree => "musicfree",
            PluginFormat::Baka => "baka",
            PluginFormat::Anime => "anime",
            PluginFormat::Unknown => "unknown",
        }
    }

    pub fn parse(v: &str) -> PluginFormat {
        match v {
            "lx" => PluginFormat::Lx,
            "musicfree" => PluginFormat::MusicFree,
            "baka" => PluginFormat::Baka,
            "anime" => PluginFormat::Anime,
            _ => PluginFormat::Unknown,
        }
    }
}

/// 护栏判定结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplaceAction {
    /// 无同名旧插件：直接新增记录。
    Install,
    /// 同名同 id（或护栏被 skip）：静默覆盖原记录，无迁移。
    SilentUpdate,
    /// 同格式且新版本未更高：拒绝安装（Mobile 返回旧插件 / 桌面返回 skip 错误）。
    Reject,
    /// 同名换 id 且放行：原位替换 + 迁移（别名表/用户变量/云端记账，端上执行）。
    ReplaceWithMigration,
}

/// 参与护栏判定的插件最小元数据视图。
#[derive(Debug, Clone, Copy)]
pub struct PluginGuardMeta<'a> {
    pub id: &'a str,
    /// 展示名（未归一；判定时经 [`namesake_match`] 归一）。
    pub name: &'a str,
    pub format: PluginFormat,
    /// 版本串；空串按 `"0"` 参与比较（Mobile 语义）。
    pub version: &'a str,
}

/// 零宽/方向控制/BOM/软连字符/Hangul Filler 等不可见字符集合
/// （对齐 Mobile `_invisibleChars` 正则）。
pub fn is_invisible_char(c: char) -> bool {
    matches!(c,
        '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'
        | '\u{2066}'..='\u{2069}'
        | '\u{feff}'
        | '\u{00ad}'
        | '\u{3164}'
    )
}

/// 去除不可见字符（对齐 Mobile `stripInvisibleChars`；trim 由调用方组合）。
pub fn strip_invisible_chars(s: &str) -> String {
    s.chars().filter(|c| !is_invisible_char(*c)).collect()
}

/// 同名判定：两侧 `stripInvisibleChars + trim` 后精确相等。
pub fn namesake_match(stored_name: &str, incoming_name: &str) -> bool {
    let a = strip_invisible_chars(stored_name);
    let b = strip_invisible_chars(incoming_name);
    a.trim() == b.trim()
}

fn version_or_zero(v: &str) -> &str {
    if v.is_empty() {
        "0"
    } else {
        v
    }
}

/// 同名替换护栏判定（单点）。
///
/// `old`：存储中经 [`namesake_match`] 命中的旧插件（None = 无同名）。
pub fn should_replace(
    old: Option<&PluginGuardMeta>,
    new: &PluginGuardMeta,
    skip_version_check: bool,
) -> ReplaceAction {
    let Some(old) = old else {
        return ReplaceAction::Install;
    };
    if skip_version_check {
        // 护栏豁免：桌面「跳过版本检查」订阅安装；判定层面一律放行
        return if old.id == new.id {
            ReplaceAction::SilentUpdate
        } else {
            ReplaceAction::ReplaceWithMigration
        };
    }
    if old.id == new.id {
        return ReplaceAction::SilentUpdate;
    }
    if old.format == new.format {
        let cmp = compare_versions(version_or_zero(new.version), version_or_zero(old.version));
        if cmp != Ordering::Greater {
            return ReplaceAction::Reject;
        }
    }
    // 跨格式迁移（豁免版本比较）或同格式版本提升
    ReplaceAction::ReplaceWithMigration
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta<'a>(
        id: &'a str,
        name: &'a str,
        format: PluginFormat,
        version: &'a str,
    ) -> PluginGuardMeta<'a> {
        PluginGuardMeta {
            id,
            name,
            format,
            version,
        }
    }

    #[test]
    fn no_namesake_installs() {
        let new = meta("id-new", "A", PluginFormat::MusicFree, "1.0.0");
        assert_eq!(should_replace(None, &new, false), ReplaceAction::Install);
    }

    #[test]
    fn same_id_silent_update() {
        let old = meta("id-1", "A", PluginFormat::MusicFree, "1.3.0");
        let new = meta("id-1", "A", PluginFormat::MusicFree, "0.9.0");
        assert_eq!(
            should_replace(Some(&old), &new, false),
            ReplaceAction::SilentUpdate
        );
    }

    #[test]
    fn same_format_lower_version_rejects() {
        let old = meta("old", "A", PluginFormat::MusicFree, "1.3.0");
        let new = meta("new", "A", PluginFormat::MusicFree, "1.0.7");
        assert_eq!(
            should_replace(Some(&old), &new, false),
            ReplaceAction::Reject
        );
        let equal = meta("new", "A", PluginFormat::MusicFree, "1.3.0");
        assert_eq!(
            should_replace(Some(&old), &equal, false),
            ReplaceAction::Reject
        );
    }

    #[test]
    fn same_format_higher_version_replaces() {
        let old = meta("old", "A", PluginFormat::MusicFree, "1.3.0");
        let new = meta("new", "A", PluginFormat::MusicFree, "1.4.0");
        assert_eq!(
            should_replace(Some(&old), &new, false),
            ReplaceAction::ReplaceWithMigration
        );
    }

    #[test]
    fn cross_format_migration_exempts_version_check() {
        // mf 兼容脚本 → baka v2：版本重置 v1.0.x < 已装 v1.3.x，仍须替换
        let old = meta("old", "A", PluginFormat::MusicFree, "1.3.0");
        let new = meta("new", "A", PluginFormat::Baka, "1.0.0");
        assert_eq!(
            should_replace(Some(&old), &new, false),
            ReplaceAction::ReplaceWithMigration
        );
    }

    #[test]
    fn empty_versions_normalized_to_zero() {
        let old = meta("old", "A", PluginFormat::MusicFree, "");
        let new = meta("new", "A", PluginFormat::MusicFree, "");
        assert_eq!(
            should_replace(Some(&old), &new, false),
            ReplaceAction::Reject
        );
        let higher = meta("new", "A", PluginFormat::MusicFree, "0.1");
        assert_eq!(
            should_replace(Some(&old), &higher, false),
            ReplaceAction::ReplaceWithMigration
        );
    }

    #[test]
    fn skip_version_check_bypasses_guard() {
        let old = meta("old", "A", PluginFormat::MusicFree, "9.9.9");
        let new = meta("new", "A", PluginFormat::MusicFree, "0.0.1");
        assert_eq!(
            should_replace(Some(&old), &new, true),
            ReplaceAction::ReplaceWithMigration
        );
        let same = meta("old", "A", PluginFormat::MusicFree, "0.0.1");
        assert_eq!(
            should_replace(Some(&old), &same, true),
            ReplaceAction::SilentUpdate
        );
    }

    #[test]
    fn namesake_matching_strips_invisible_chars() {
        assert!(namesake_match("A\u{200b}B", "AB"));
        assert!(namesake_match("\u{feff}A\u{00ad}", "A"));
        assert!(namesake_match(" A ", "A"));
        assert!(!namesake_match("AB", "AC"));
    }

    #[test]
    fn invisible_char_set_aligned() {
        for c in [
            '\u{200b}', '\u{200e}', '\u{202a}', '\u{202e}', '\u{2060}', '\u{2066}', '\u{2069}',
            '\u{feff}', '\u{00ad}', '\u{3164}',
        ] {
            assert!(is_invisible_char(c), "U+{:04X}", c as u32);
        }
        for c in ['a', ' ', '\u{4e2d}', '\u{2000}'] {
            assert!(!is_invisible_char(c), "U+{:04X}", c as u32);
        }
    }

    #[test]
    fn format_parse_roundtrip() {
        for f in [
            PluginFormat::Lx,
            PluginFormat::MusicFree,
            PluginFormat::Baka,
            PluginFormat::Anime,
        ] {
            assert_eq!(PluginFormat::parse(f.as_str()), f);
        }
        assert_eq!(PluginFormat::parse("bogus"), PluginFormat::Unknown);
    }
}

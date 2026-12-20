//! 自动同步触发面单点实现：脏分节枚举 + 防抖常量 + 数据变更 → 同步域映射。
//!
//! 收敛对象：
//! - 桌面 `src/services/domain/autoSync.ts` 的 `triggerSync()`（8s 防抖，
//!   `usePlaylistSyncCore.ts` 在 `collectionsStore.$subscribe` 上全量触发）
//! - 移动 `lib/src/sync/sync_trigger.dart` 的 `markDirty` 域标识 + `auto_sync.dart`
//!   的 `_onDirty`（8s 防抖）/ `_flushDirty` / `_syncDomains` 分发
//!
//! 下沉范围：DirtySection 枚举、8s 防抖常量、`change_kind → DirtySection`
//! 映射。端内 timer 调度（防抖 Timer、busy 重试 15s、周期心跳）保留在端上。
//!
//! 端上差异记录（fixture `known_divergences` 同步记录）：
//! - 桌面 `collectionsStore.$subscribe` 不区分脏域，任意集合变更后整轮
//!   performAutoSync（域内由 upload 开关与内容对比收敛）；
//! - 移动 `_syncDomains` 按 markDirty 域分发，且 `SyncTrigger.settings` 常量
//!   已定义但从未被 markDirty 使用（设置域仅走周期同步），本单点保留
//!   `sections_for_change("settings_changed") = [Settings]` 映射供对齐；
//! - 播放历史 / 网盘凭据：两端目前都不在 dirty 触发面上（仅周期同步），本
//!   单点给出映射但不要求端上接入。

use serde::{Deserialize, Serialize};

/// 数据变更所影响的同步分节。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DirtySection {
    Playlists,
    Plugins,
    Favorites,
    Settings,
    History,
    CloudCreds,
}

impl DirtySection {
    /// 移动端 `SyncTrigger` 域标识（字符串口径，端上 markDirty 继续用）。
    pub fn domain_str(self) -> &'static str {
        match self {
            DirtySection::Playlists => "playlists",
            DirtySection::Plugins => "plugins",
            DirtySection::Favorites => "favorites",
            DirtySection::Settings => "settings",
            DirtySection::History => "history",
            DirtySection::CloudCreds => "cloud_creds",
        }
    }

    pub fn parse_domain(s: &str) -> Option<DirtySection> {
        Some(match s {
            "playlists" => DirtySection::Playlists,
            "plugins" => DirtySection::Plugins,
            "favorites" => DirtySection::Favorites,
            "settings" => DirtySection::Settings,
            "history" => DirtySection::History,
            "cloud_creds" => DirtySection::CloudCreds,
            _ => return None,
        })
    }
}

/// 数据变更驱动的防抖窗口（秒）：窗口内多次变更合并为一次同步。
/// 桌面 `triggerSync` setTimeout(8000) / 移动 `_onDirty` Timer(8s) 一致。
pub const DIRTY_DEBOUNCE_SECS: u64 = 8;

/// 歌单类变更 → [Playlists]。
const PLAYLIST_KINDS: [&str; 4] = [
    "playlist_added",
    "playlist_removed",
    "playlist_updated",
    "playlist_reordered",
];
/// 插件类变更 → [Plugins]。
const PLUGIN_KINDS: [&str; 4] = [
    "plugin_installed",
    "plugin_removed",
    "plugin_updated",
    "plugin_replaced",
];
/// 收藏类变更 → [Favorites]。
const FAVORITE_KINDS: [&str; 4] = [
    "favorite_added",
    "favorite_removed",
    "favorite_updated",
    "favorites_reordered",
];
/// 设置类变更 → [Settings]（移动端目前未 mark，见模块注释）。
const SETTINGS_KINDS: [&str; 2] = ["settings_changed", "settings_section_changed"];
/// 播放历史变更 → [History]（两端目前均未接入 dirty 面，仅周期同步）。
const HISTORY_KINDS: [&str; 2] = ["history_appended", "history_cleared"];
/// 网盘凭据变更 → [CloudCreds]（同上）。
const CLOUD_CREDS_KINDS: [&str; 2] = ["cloud_cred_bound", "cloud_cred_rotated"];

/// 哪类数据变更触发哪个同步域。
///
/// 未知 change_kind 返回空切片：端上无需触发（保守收敛，不做全量兜底）。
pub fn sections_for_change(change_kind: &str) -> &'static [DirtySection] {
    use DirtySection::*;
    const PLAYLISTS: &[DirtySection] = &[Playlists];
    const PLUGINS: &[DirtySection] = &[Plugins];
    const FAVORITES: &[DirtySection] = &[Favorites];
    const SETTINGS: &[DirtySection] = &[Settings];
    const HISTORY: &[DirtySection] = &[History];
    const CLOUD_CREDS: &[DirtySection] = &[CloudCreds];
    if PLAYLIST_KINDS.contains(&change_kind) {
        PLAYLISTS
    } else if PLUGIN_KINDS.contains(&change_kind) {
        PLUGINS
    } else if FAVORITE_KINDS.contains(&change_kind) {
        FAVORITES
    } else if SETTINGS_KINDS.contains(&change_kind) {
        SETTINGS
    } else if HISTORY_KINDS.contains(&change_kind) {
        HISTORY
    } else if CLOUD_CREDS_KINDS.contains(&change_kind) {
        CLOUD_CREDS
    } else {
        &[]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_str_roundtrip() {
        for s in [
            DirtySection::Playlists,
            DirtySection::Plugins,
            DirtySection::Favorites,
            DirtySection::Settings,
            DirtySection::History,
            DirtySection::CloudCreds,
        ] {
            assert_eq!(DirtySection::parse_domain(s.domain_str()), Some(s));
        }
        assert_eq!(DirtySection::parse_domain("nope"), None);
    }

    #[test]
    fn debounce_constant() {
        // 桌面 triggerSync / 移动 _onDirty 均为 8000ms
        assert_eq!(DIRTY_DEBOUNCE_SECS, 8);
    }

    #[test]
    fn mapping_single_section() {
        assert_eq!(
            sections_for_change("playlist_added"),
            [DirtySection::Playlists]
        );
        assert_eq!(
            sections_for_change("playlist_reordered"),
            [DirtySection::Playlists]
        );
        assert_eq!(
            sections_for_change("plugin_installed"),
            [DirtySection::Plugins]
        );
        assert_eq!(
            sections_for_change("favorite_removed"),
            [DirtySection::Favorites]
        );
        assert_eq!(
            sections_for_change("settings_changed"),
            [DirtySection::Settings]
        );
        assert_eq!(
            sections_for_change("history_appended"),
            [DirtySection::History]
        );
        assert_eq!(
            sections_for_change("cloud_cred_rotated"),
            [DirtySection::CloudCreds]
        );
    }

    #[test]
    fn unknown_kind_is_empty() {
        assert!(sections_for_change("").is_empty());
        assert!(sections_for_change("playlists_changed").is_empty());
        assert!(
            sections_for_change("PLAYLIST_ADDED").is_empty(),
            "大小写敏感"
        );
    }
}

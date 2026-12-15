//! 播放本地优先决策单点（Mobile `player_provider.dart` 本地优先总闸 /
//! Desktop `onlinePlaybackFacade.ts` prepareOnlinePlayback 收敛）。
//!
//! 两端语义归一（键匹配规则以代码为准）：
//! - 总闸只对在线播链（Mobile `isOnline` / Desktop `isOnlineStreamPath`）
//!   与网盘歌（`cloud://`）生效；本地歌零磁盘 IO 直通；
//! - 精确匹配：下载记录 `songPath` 与当前歌播链键全等（Mobile
//!   `localFileFor(h.songPath == songPath)` / Desktop `checkDownloadExists`）；
//! - 跨源模糊匹配兜底：仅在线播链允许（两端一致——Mobile 仅 `isOnline` 走
//!   `localFileFuzzyFor`；Desktop 排除 `cloud://`）；网盘歌只做精确匹配；
//! - 命中文件必须非空路径（Mobile 另验 `exists && length > 0`，端上执行）。
//!
//! Pref 枚举为两端语义并集：两端当前恒为 `Auto`（已下载即换本地）；
//! `Off` / `OfflineOnly` 为 Core 预留档位（仅离线 = 本地缺失时阻断在线解析）。

/// 本地优先档位（两端语义并集）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalFirstPref {
    /// 关闭：一律不换本地源（预留档）。
    Off,
    /// 自动（两端当前唯一在用档）：已下载且本地文件仍在 → 直接换本地源。
    Auto,
    /// 仅离线（预留档）：优先本地；本地缺失时不走在线解析（离线强制档）。
    OfflineOnly,
}

impl LocalFirstPref {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "auto" => Some(Self::Auto),
            "offline_only" => Some(Self::OfflineOnly),
            _ => None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Auto => "auto",
            Self::OfflineOnly => "offline_only",
        }
    }
}

/// 播链源类型（总闸适用性判定入参）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SongSourceKind {
    /// 本地库歌曲：总闸直通（零磁盘 IO，不换源）。
    Local,
    /// 在线播链（`lx://` / `plugin://` 等）。
    Online,
    /// 网盘歌（`cloud://`）：只做精确匹配，不参与模糊匹配。
    Cloud,
}

impl SongSourceKind {
    /// 播链键形态判定（两端前缀规则的收敛形态）。
    pub fn from_path(path: &str, has_online_info: bool) -> Self {
        if path.starts_with("cloud://") {
            Self::Cloud
        } else if path.starts_with("lx://")
            || path.starts_with("plugin://")
            || has_online_info
        {
            Self::Online
        } else {
            Self::Local
        }
    }

    /// 总闸是否适用（本地歌直通）。
    pub fn gate_applies(self) -> bool {
        !matches!(self, Self::Local)
    }

    /// 跨源模糊匹配是否允许：仅在线播链（两端一致；网盘歌排除）。
    pub fn fuzzy_allowed(self) -> bool {
        self == Self::Online
    }
}

/// 本地优先决策（精确匹配总闸）。
///
/// 入参从两端实现归一：
/// - `local_path`：下载记录解析出的本地文件路径（命中验文件后非空）；
/// - `song_source_key`：当前歌播链键（Mobile `item.path` / Desktop
///   `cue_source_path || path`）；
/// - `downloaded_key`：下载记录里的 `songPath`（精确匹配键）；
/// - `pref`：本地优先档位。
///
/// 决策：档位非 Off、本地路径非空、且下载记录键与播链键全等 → 换本地源。
/// （队列里的播链不动：本地文件被清理后自然回退在线——两端同语义。）
pub fn should_play_local(
    local_path: Option<&str>,
    song_source_key: &str,
    downloaded_key: Option<&str>,
    pref: LocalFirstPref,
) -> bool {
    if pref == LocalFirstPref::Off {
        return false;
    }
    let Some(local) = local_path else {
        return false;
    };
    if local.is_empty() || song_source_key.is_empty() {
        return false;
    }
    downloaded_key == Some(song_source_key)
}

/// 下载完成后联运切源判定（Mobile `_switchCurrentToLocalAfterDownload` /
/// Desktop `useDownloadToLocal.ts` 下载完成联运）：刚下载的正是正在播放的
/// 在线歌（播链键全等且当前源为在线播链）→ 保进度无缝切本地源。
pub fn should_switch_after_download(
    current_key: &str,
    just_downloaded_key: &str,
    source_kind: SongSourceKind,
    pref: LocalFirstPref,
) -> bool {
    if pref == LocalFirstPref::Off {
        return false;
    }
    // Mobile 条件：!isOnline && !cloud:// 直接 return（本地歌不切）；
    // Desktop 条件：isOnlineStreamPath(currentKey)。网盘歌两端均允许
    // （Mobile `cloud://` 进总闸；Desktop `isOnlineStreamPath` 含 cloud 前缀判定）。
    if !source_kind.gate_applies() {
        return false;
    }
    !current_key.is_empty() && current_key == just_downloaded_key
}

// ===================== 单测 =====================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_kind_prefixes() {
        assert_eq!(
            SongSourceKind::from_path("lx://kw/123", false),
            SongSourceKind::Online
        );
        assert_eq!(
            SongSourceKind::from_path("plugin://foo/song", false),
            SongSourceKind::Online
        );
        assert_eq!(
            SongSourceKind::from_path("plain.mp3", true),
            SongSourceKind::Online // onlineInfoJson 存在即在线
        );
        assert_eq!(
            SongSourceKind::from_path("cloud://baidu/u1/f.json", false),
            SongSourceKind::Cloud
        );
        assert_eq!(
            SongSourceKind::from_path("music/song.mp3", false),
            SongSourceKind::Local
        );
    }

    #[test]
    fn gate_applies_and_fuzzy() {
        assert!(!SongSourceKind::Local.gate_applies());
        assert!(SongSourceKind::Online.gate_applies());
        assert!(SongSourceKind::Cloud.gate_applies());
        assert!(SongSourceKind::Online.fuzzy_allowed());
        // 网盘歌不做模糊匹配（两端一致）
        assert!(!SongSourceKind::Cloud.fuzzy_allowed());
        assert!(!SongSourceKind::Local.fuzzy_allowed());
    }

    #[test]
    fn should_play_local_exact_key() {
        let pref = LocalFirstPref::Auto;
        // 命中：键全等 + 本地路径非空
        assert!(should_play_local(
            Some("D:/dl/song.mp3"),
            "lx://kw/1",
            Some("lx://kw/1"),
            pref
        ));
        // 未下载：不换
        assert!(!should_play_local(None, "lx://kw/1", None, pref));
        // 键不等（跨源精确匹配不命中；模糊匹配属端上独立兜底）
        assert!(!should_play_local(
            Some("D:/dl/other.mp3"),
            "lx://kw/1",
            Some("lx://wy/2"),
            pref
        ));
        // 空路径防御
        assert!(!should_play_local(Some(""), "lx://kw/1", Some("lx://kw/1"), pref));
        assert!(!should_play_local(
            Some("a.mp3"),
            "",
            Some(""),
            pref
        ));
        // Off 档：一律不换
        assert!(!should_play_local(
            Some("D:/dl/song.mp3"),
            "lx://kw/1",
            Some("lx://kw/1"),
            LocalFirstPref::Off
        ));
        // OfflineOnly：本地在时换（本地缺失时端上应阻断在线解析）
        assert!(should_play_local(
            Some("D:/dl/song.mp3"),
            "cloud://b/u/f",
            Some("cloud://b/u/f"),
            LocalFirstPref::OfflineOnly
        ));
        assert!(!should_play_local(
            None,
            "cloud://b/u/f",
            None,
            LocalFirstPref::OfflineOnly
        ));
    }

    #[test]
    fn switch_after_download() {
        let pref = LocalFirstPref::Auto;
        // 在线歌刚下载完成：切本地
        assert!(should_switch_after_download(
            "lx://kw/1",
            "lx://kw/1",
            SongSourceKind::Online,
            pref
        ));
        // 网盘歌也可切（两端均允许）
        assert!(should_switch_after_download(
            "cloud://b/u/f",
            "cloud://b/u/f",
            SongSourceKind::Cloud,
            pref
        ));
        // 本地歌：不切（两端总闸直通）
        assert!(!should_switch_after_download(
            "music/a.mp3",
            "music/a.mp3",
            SongSourceKind::Local,
            pref
        ));
        // 键不等：不是刚下载的这首歌
        assert!(!should_switch_after_download(
            "lx://kw/1",
            "lx://kw/2",
            SongSourceKind::Online,
            pref
        ));
        assert!(!should_switch_after_download(
            "lx://kw/1",
            "lx://kw/1",
            SongSourceKind::Online,
            LocalFirstPref::Off
        ));
    }
}

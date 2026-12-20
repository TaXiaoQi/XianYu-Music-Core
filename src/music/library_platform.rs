// 本地音乐文件管理系统的平台能力矩阵（单一事实源）。
//
// 「文件夹添加 / 文件扫描 / 文件删除 / 歌曲排序」四件事在各平台的差异，
// 本质只有两类：
//
// 1. 目录怎么被授权、授权能活多久（决定「添加目录」的交互与是否需要把
//    文件复制进沙盒）；
// 2. 原始文件能不能删、删的时候要不要过平台安全通道（决定「删除」能给出
//    哪些档位）。
//
// 这个模块把上述差异表达成数据（不是散落在各端的 if 分支）：各端读同一张
// 表决定 UI 与命令分派，新增平台只改这里。平台标识由调用方传入（core 是
// 跨平台静态库，不能靠 cfg 判断宿主）。
use serde::{Deserialize, Serialize};

/// 宿主平台。`Watch*` 单列：腕上端的曲库通常来自手机同步，不直接持有
/// 文件系统访问入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostPlatform {
    Android,
    Ios,
    HarmonyOs,
    Windows,
    Linux,
    MacOs,
    WatchAndroid,
    WatchHarmonyOs,
    Unknown,
}

impl HostPlatform {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "android" => Self::Android,
            "ios" => Self::Ios,
            "ohos" | "harmonyos" | "harmony_os" => Self::HarmonyOs,
            "windows" | "win" => Self::Windows,
            "linux" => Self::Linux,
            "macos" | "mac" | "darwin" => Self::MacOs,
            "watch_android" | "wear" => Self::WatchAndroid,
            "watch_harmonyos" | "watch_ohos" | "wear_ohos" => Self::WatchHarmonyOs,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Android => "android",
            Self::Ios => "ios",
            Self::HarmonyOs => "harmony_os",
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::MacOs => "macos",
            Self::WatchAndroid => "watch_android",
            Self::WatchHarmonyOs => "watch_harmonyos",
            Self::Unknown => "unknown",
        }
    }

    /// 是不是桌面端（路径模型为纯真实路径）
    pub fn is_desktop(self) -> bool {
        matches!(self, Self::Windows | Self::Linux | Self::MacOs)
    }

    /// 是不是腕上端（曲库来自同步，不做文件系统操作）
    pub fn is_watch(self) -> bool {
        matches!(self, Self::WatchAndroid | Self::WatchHarmonyOs)
    }
}

/// 目录授权模型 —— 决定「添加目录」怎么实现。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderAccessMode {
    /// 直接读写真实路径（桌面三端、Android 已授予所有文件访问时）
    DirectPath,
    /// Android SAF tree URI（可持久化授权、可枚举、可删文档）
    SafTree,
    /// iOS 安全作用域书签（可持久化，重启后按书签重建访问）
    SecurityScopeBookmark,
    /// 系统选择器给临时授权，只能把文件复制进应用沙盒再扫描
    /// （HarmonyOS DocumentViewPicker 的实际形态）
    SandboxCopy,
    /// 不提供文件夹入口（腕上端）
    None,
}

/// 扫描取文件的方式 —— 决定「文件扫描」走哪条实现。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanStrategy {
    /// 递归遍历真实目录（Rust std::fs，桌面/Android 真实路径/iOS 书签解析后）
    RecursiveWalk,
    /// 逐 doc 打开 fd 解析，失败时物化副本再解析（Android SAF）
    EnumerateTreeDocs,
    /// 先把选中的文件复制进沙盒，再按 RecursiveWalk 扫描
    MaterializeThenWalk,
    /// 无本地扫描（腕上端只消费同步来的曲库）
    None,
}

/// 导出 / 批量移动到系统公共目录的能力 —— 决定是否显示「导出到系统」入口。
///
/// 只有鸿蒙有公共目录写权限（经系统选择器授权后由文件管理器落盘）；桌面端
/// 本来就在真实路径上，不需要「导出」概念；Android/iOS 只能出库或保留副本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportStrategy {
    /// 不提供导出入口
    None,
    /// 经系统文件选择器导出到用户选择的公共目录
    SystemPickerExport,
}

/// 删除能力 —— 决定「移除」三档里哪些可用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemovalSupport {
    /// 可删原始文件 + 可出库 + 可回收站
    FullFiles,
    /// 只能出库 / 回收站副本，原始文件交用户用系统文件管理器处理
    RecordOnly,
    /// 可删，但必须经平台安全通道（Android SAF deleteDocument /
    /// MediaStore.createDeleteRequest）
    PlatformChannel,
}

/// 一个平台在本地音乐文件管理上的完整能力描述。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryPlatformCaps {
    pub platform: HostPlatform,
    /// 目录授权模型
    pub folder_access: FolderAccessMode,
    /// 授权能否跨启动持久（SAF persist / iOS 书签 / 桌面路径）
    pub persistent_grant: bool,
    /// 能否枚举目录树（SAF / 真实目录）；SandboxCopy 只在选择时枚举一次
    pub can_enumerate_tree: bool,
    /// 扫描策略
    pub scan_strategy: ScanStrategy,
    /// 是否有系统媒体库索引可用（Android MediaStore，用于目录聚合）
    pub has_media_store_index: bool,
    /// 产品策略下是否提供「彻底删除原始文件」这一档
    pub can_delete_original: bool,
    /// 删除是否需要平台通道（Kotlin/ArkTS 的 document delete、系统确认框）
    pub needs_platform_delete_channel: bool,
    /// 是否需要系统级删除确认（Android 11+ scoped storage）
    pub needs_system_delete_confirm: bool,
    /// 三档动作里实际可用的最高档
    pub removal_support: RemovalSupport,
    /// 导出到系统公共目录的方式
    pub export_strategy: ExportStrategy,
    /// 该平台支持的排序键（wire 名，与核心排序枚举一致）
    pub sort_modes: Vec<String>,
    /// 曲库是否只来自同步（腕上端）
    pub library_sync_only: bool,
}

/// 全平台共用的排序键（与 `LibrarySongSortMode` / `FolderSongSortMode` 的
/// wire 名保持同一套字符串，避免各端名字漂移）。
pub const COMMON_SORT_MODES: &[&str] = &[
    "title",
    "name",
    "artist",
    "album",
    "added_at",
    "added_at_asc",
    "file_modified_at",
    "file_modified_at_asc",
    "track_number",
];

/// 腕上端只保留轻量排序（列表短、交互受限）
pub const WATCH_SORT_MODES: &[&str] = &["title", "artist", "added_at"];

fn sort_modes_for(platform: HostPlatform) -> Vec<String> {
    let source = if platform.is_watch() {
        WATCH_SORT_MODES
    } else {
        COMMON_SORT_MODES
    };
    source.iter().map(|s| s.to_string()).collect()
}

/// 平台能力表：新增平台只改这里。
pub fn caps_for(platform: HostPlatform) -> LibraryPlatformCaps {
    let sort_modes = sort_modes_for(platform);
    match platform {
        // Android：MediaStore 目录聚合 + SAF tree 长期授权 + 平台删除通道
        HostPlatform::Android => LibraryPlatformCaps {
            platform,
            folder_access: FolderAccessMode::SafTree,
            export_strategy: ExportStrategy::None,
            persistent_grant: true,
            can_enumerate_tree: true,
            scan_strategy: ScanStrategy::EnumerateTreeDocs,
            has_media_store_index: true,
            can_delete_original: true,
            needs_platform_delete_channel: true,
            needs_system_delete_confirm: true,
            removal_support: RemovalSupport::PlatformChannel,
            sort_modes,
            library_sync_only: false,
        },
        // iOS：安全作用域书签；技术上书签可写，但删的是「文件」App 里用户
        // 的原始资产，产品策略只给出库/回收站
        HostPlatform::Ios => LibraryPlatformCaps {
            platform,
            folder_access: FolderAccessMode::SecurityScopeBookmark,
            export_strategy: ExportStrategy::None,
            persistent_grant: true,
            can_enumerate_tree: true,
            scan_strategy: ScanStrategy::RecursiveWalk,
            has_media_store_index: false,
            can_delete_original: false,
            needs_platform_delete_channel: false,
            needs_system_delete_confirm: false,
            removal_support: RemovalSupport::RecordOnly,
            sort_modes,
            library_sync_only: false,
        },
        // HarmonyOS：DocumentViewPicker 只给临时授权，实际做法是复制进沙盒
        HostPlatform::HarmonyOs => LibraryPlatformCaps {
            platform,
            folder_access: FolderAccessMode::SandboxCopy,
            export_strategy: ExportStrategy::SystemPickerExport,
            persistent_grant: false,
            can_enumerate_tree: true,
            scan_strategy: ScanStrategy::MaterializeThenWalk,
            has_media_store_index: false,
            can_delete_original: false,
            needs_platform_delete_channel: false,
            needs_system_delete_confirm: false,
            removal_support: RemovalSupport::RecordOnly,
            sort_modes,
            library_sync_only: false,
        },
        // 桌面三端：纯真实路径，无授权概念，删除直接走 std::fs
        HostPlatform::Windows | HostPlatform::Linux | HostPlatform::MacOs => LibraryPlatformCaps {
            platform,
            folder_access: FolderAccessMode::DirectPath,
            export_strategy: ExportStrategy::None,
            persistent_grant: true,
            can_enumerate_tree: true,
            scan_strategy: ScanStrategy::RecursiveWalk,
            has_media_store_index: false,
            can_delete_original: true,
            needs_platform_delete_channel: false,
            needs_system_delete_confirm: false,
            removal_support: RemovalSupport::FullFiles,
            sort_modes,
            library_sync_only: false,
        },
        // 腕上端：本地存储可直读扫描（Wear OS / 鸿蒙手表都有应用可读目录），
        // 但删除只做出库——手表上没有回收站与二次确认的空间，误删不可恢复，
        // 且桌面/手机的曲库同步链路会把手表的记录覆盖回来。
        HostPlatform::WatchAndroid | HostPlatform::WatchHarmonyOs => LibraryPlatformCaps {
            platform,
            folder_access: FolderAccessMode::DirectPath,
            export_strategy: ExportStrategy::None,
            persistent_grant: true,
            can_enumerate_tree: true,
            scan_strategy: ScanStrategy::RecursiveWalk,
            has_media_store_index: false,
            can_delete_original: false,
            needs_platform_delete_channel: false,
            needs_system_delete_confirm: false,
            removal_support: RemovalSupport::RecordOnly,
            sort_modes,
            library_sync_only: false,
        },
        HostPlatform::Unknown => LibraryPlatformCaps {
            platform,
            folder_access: FolderAccessMode::None,
            export_strategy: ExportStrategy::None,
            persistent_grant: false,
            can_enumerate_tree: false,
            scan_strategy: ScanStrategy::None,
            has_media_store_index: false,
            can_delete_original: false,
            needs_platform_delete_channel: false,
            needs_system_delete_confirm: false,
            removal_support: RemovalSupport::RecordOnly,
            sort_modes,
            library_sync_only: false,
        },
    }
}

pub fn caps_for_name(raw: &str) -> LibraryPlatformCaps {
    caps_for(HostPlatform::parse(raw))
}

/// 「添加目录」入口是否应该出现
pub fn shows_add_folder_entry(caps: &LibraryPlatformCaps) -> bool {
    caps.folder_access != FolderAccessMode::None
}

/// 「彻底删除原始文件」这一档是否应该出现。
/// Android 11+ 还需要端侧再插一道系统确认，但档位本身可用。
pub fn shows_delete_file_entry(caps: &LibraryPlatformCaps) -> bool {
    caps.can_delete_original && caps.removal_support != RemovalSupport::RecordOnly
}

/// 曲库文件是否要先进入「应用可见范围」（沙盒复制 / 书签授权）。
/// 这类平台的「添加文件夹」本质是导入授权目录，空态文案与直读路径不同。
pub fn uses_sandbox_library(caps: &LibraryPlatformCaps) -> bool {
    matches!(
        caps.folder_access,
        FolderAccessMode::SandboxCopy | FolderAccessMode::SecurityScopeBookmark
    )
}

/// 是否支持直接枚举系统目录做扫描（SAF tree / 真实路径），无需复制进沙盒。
pub fn supports_direct_scan(caps: &LibraryPlatformCaps) -> bool {
    matches!(
        caps.folder_access,
        FolderAccessMode::SafTree | FolderAccessMode::DirectPath
    )
}

/// 是否提供「导出到系统公共目录」入口（当前仅鸿蒙）。
pub fn supports_public_dir_export(caps: &LibraryPlatformCaps) -> bool {
    caps.export_strategy != ExportStrategy::None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_parsing_normalizes_aliases() {
        assert_eq!(HostPlatform::parse("Android"), HostPlatform::Android);
        assert_eq!(HostPlatform::parse("ohos"), HostPlatform::HarmonyOs);
        assert_eq!(HostPlatform::parse("harmonyos"), HostPlatform::HarmonyOs);
        assert_eq!(HostPlatform::parse("mac"), HostPlatform::MacOs);
        assert_eq!(HostPlatform::parse("wear"), HostPlatform::WatchAndroid);
        assert_eq!(HostPlatform::parse("plan9"), HostPlatform::Unknown);
    }

    #[test]
    fn android_needs_platform_channel_and_confirm() {
        let caps = caps_for(HostPlatform::Android);
        assert_eq!(caps.folder_access, FolderAccessMode::SafTree);
        assert_eq!(caps.scan_strategy, ScanStrategy::EnumerateTreeDocs);
        assert!(caps.has_media_store_index);
        assert!(caps.needs_platform_delete_channel);
        assert!(caps.needs_system_delete_confirm);
        assert_eq!(caps.removal_support, RemovalSupport::PlatformChannel);
        assert!(shows_delete_file_entry(&caps));
    }

    #[test]
    fn harmony_os_only_owns_sandbox_copies() {
        let caps = caps_for(HostPlatform::HarmonyOs);
        assert_eq!(caps.folder_access, FolderAccessMode::SandboxCopy);
        assert!(!caps.persistent_grant);
        assert_eq!(caps.scan_strategy, ScanStrategy::MaterializeThenWalk);
        assert!(!caps.can_delete_original);
        assert_eq!(caps.removal_support, RemovalSupport::RecordOnly);
        assert!(!shows_delete_file_entry(&caps));
        // 入口仍要显示（要能导入目录）
        assert!(shows_add_folder_entry(&caps));
    }

    #[test]
    fn ios_uses_bookmarks_and_hides_file_delete() {
        let caps = caps_for(HostPlatform::Ios);
        assert_eq!(caps.folder_access, FolderAccessMode::SecurityScopeBookmark);
        assert!(caps.persistent_grant);
        assert_eq!(caps.scan_strategy, ScanStrategy::RecursiveWalk);
        // 技术可写，但产品策略不提供「彻底删除原始文件」
        assert!(!caps.can_delete_original);
        assert!(!shows_delete_file_entry(&caps));
    }

    #[test]
    fn desktop_platforms_are_direct_and_full() {
        for platform in [
            HostPlatform::Windows,
            HostPlatform::Linux,
            HostPlatform::MacOs,
        ] {
            let caps = caps_for(platform);
            assert_eq!(caps.folder_access, FolderAccessMode::DirectPath);
            assert_eq!(caps.scan_strategy, ScanStrategy::RecursiveWalk);
            assert_eq!(caps.removal_support, RemovalSupport::FullFiles);
            assert!(!caps.needs_system_delete_confirm);
            assert!(shows_delete_file_entry(&caps));
        }
    }

    #[test]
    fn watch_scans_local_files_but_never_deletes_originals() {
        for platform in [HostPlatform::WatchAndroid, HostPlatform::WatchHarmonyOs] {
            let caps = caps_for(platform);
            // 腕上端有本地目录能力（与 local_library_view 的添加/扫描入口一致）
            assert_eq!(caps.folder_access, FolderAccessMode::DirectPath);
            assert_eq!(caps.scan_strategy, ScanStrategy::RecursiveWalk);
            assert!(shows_add_folder_entry(&caps));
            assert!(supports_direct_scan(&caps));
            assert!(!uses_sandbox_library(&caps));
            // 手表空间小、无回收站 UI：只出库，不提供删除原始文件档
            assert!(!caps.can_delete_original);
            assert_eq!(caps.removal_support, RemovalSupport::RecordOnly);
            assert!(!shows_delete_file_entry(&caps));
            assert!(caps
                .sort_modes
                .iter()
                .all(|m| WATCH_SORT_MODES.contains(&m.as_str())));
        }
    }

    #[test]
    fn sort_modes_are_shared_wire_names() {
        for platform in [
            HostPlatform::Android,
            HostPlatform::Ios,
            HostPlatform::HarmonyOs,
            HostPlatform::Windows,
            HostPlatform::Linux,
            HostPlatform::MacOs,
        ] {
            let caps = caps_for(platform);
            assert_eq!(caps.sort_modes.len(), COMMON_SORT_MODES.len());
            for mode in COMMON_SORT_MODES {
                assert!(
                    caps.sort_modes.iter().any(|m| m == mode),
                    "{platform:?} 缺排序键 {mode}"
                );
            }
        }
    }

    #[test]
    fn unknown_platform_is_inert() {
        let caps = caps_for_name("plan9");
        assert_eq!(caps.platform, HostPlatform::Unknown);
        assert!(!shows_add_folder_entry(&caps));
        assert!(!shows_delete_file_entry(&caps));
    }

    #[test]
    fn scan_and_sandbox_predicates_match_platform_models() {
        // Android：直接枚举 SAF 树，不需要沙盒导入
        let android = caps_for(HostPlatform::Android);
        assert!(supports_direct_scan(&android));
        assert!(!uses_sandbox_library(&android));
        assert!(!supports_public_dir_export(&android));

        // iOS：书签授权后可直接递归（不复制），但属于「需授权进入可见范围」模型
        let ios = caps_for(HostPlatform::Ios);
        assert!(!supports_direct_scan(&ios));
        assert!(uses_sandbox_library(&ios));
        assert!(!supports_public_dir_export(&ios));

        // 鸿蒙：必须物化副本，且提供导出到公共目录
        let harmony = caps_for(HostPlatform::HarmonyOs);
        assert!(!supports_direct_scan(&harmony));
        assert!(uses_sandbox_library(&harmony));
        assert!(supports_public_dir_export(&harmony));

        // 桌面三端：直读路径，无沙盒概念
        for platform in [
            HostPlatform::Windows,
            HostPlatform::Linux,
            HostPlatform::MacOs,
        ] {
            let caps = caps_for(platform);
            assert!(supports_direct_scan(&caps));
            assert!(!uses_sandbox_library(&caps));
            assert!(!supports_public_dir_export(&caps));
        }
    }
}

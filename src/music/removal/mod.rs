use crate::error::CoreError;
// 曲库「移除」的共享实现：三档语义、移除计划、结果聚合，全部与平台无关。
//
// 设计边界（三端 Mobile / Desktop / Watch 共用）：
// - 这里决定「要做什么」：分类条目（真实路径 / SAF 文档）、生成计划、把结果
//   聚合成 report、以及回收站的目录布局与配额。
// - 各端只实现「怎么删」：Desktop 用 std::fs；Android 真实路径可直接删，
//   SAF 文档必须经 DocumentsContract（Kotlin），Android 11+ 共享存储要走
//   MediaStore 系统确认框。这些一律通过 [RemovalLocator::SafDoc] 与
//   [RemovalFailure::PlatformRequired] 交回端侧，核心不阻塞等平台回调。
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

pub mod trash;

pub use trash::{
    enforce_quota, list_trash, purge_trash, restore_from_trash, trash_usage, QuotaReport,
    RestoreOutcome, TrashEntry, TRASH_MAX_AGE_DAYS, TRASH_MAX_BYTES, TRASH_MAX_ENTRIES,
};

/// 三档移除动作，风险从低到高。默认是 [RemovalMode::HideOnly]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemovalMode {
    /// 仅从曲库隐去（记录级，文件/收藏/歌单条目全不动）
    HideOnly,
    /// 移入应用回收站（可恢复，按配额自动收敛）
    MoveToTrash,
    /// 彻底删除文件（端侧二次确认 + 平台安全通道）
    DeleteFile,
}

impl RemovalMode {
    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        match raw {
            "hide_only" => Ok(Self::HideOnly),
            "move_to_trash" => Ok(Self::MoveToTrash),
            "delete_file" => Ok(Self::DeleteFile),
            other => Err(CoreError::from(format!("未知的移除方式: {other}"))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::HideOnly => "hide_only",
            Self::MoveToTrash => "move_to_trash",
            Self::DeleteFile => "delete_file",
        }
    }

    /// 该档位是否会改动磁盘
    pub fn mutates_disk(self) -> bool {
        !matches!(self, Self::HideOnly)
    }
}

/// 条目落在哪类存储上——决定由谁执行删除。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum RemovalLocator {
    /// 普通文件系统路径（含 iOS 书签目录解析出的真实路径）
    RealPath,
    /// Android SAF 文档：必须由端侧经 DocumentsContract 处理
    SafDoc { tree_uri: String, doc_id: String },
}

impl RemovalLocator {
    pub fn is_platform_required(&self) -> bool {
        matches!(self, Self::SafDoc { .. })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemovalItem {
    pub path: String,
    pub locator: RemovalLocator,
}

/// 一条移除计划。端侧按 [RemovalItem::locator] 分派：RealPath 交给本 crate 的
/// 执行函数，SafDoc 交给平台通道；`platform_required` 是前者的便捷索引。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemovalPlan {
    pub mode: RemovalMode,
    pub items: Vec<RemovalItem>,
    pub platform_required: Vec<String>,
}

impl RemovalPlan {
    pub fn real_paths(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|item| !item.locator.is_platform_required())
            .map(|item| item.path.clone())
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemovalFailure {
    /// 文件已不存在
    NotFound,
    /// 权限不足（只读授权 / 未授予所有文件访问 / 系统保护）
    PermissionDenied,
    /// 该条目不归核心处理，需端侧平台通道
    PlatformRequired,
    /// 回收站写入失败（配额、IO）
    Trash,
    /// 恢复到原路径时目标已存在（绝不覆盖）
    Conflict,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemOutcome {
    pub path: String,
    pub ok: bool,
    /// 移入回收站成功时的槽位名，供撤销使用
    pub slot: Option<String>,
    pub failure: Option<RemovalFailure>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RemovalReport {
    pub outcomes: Vec<ItemOutcome>,
    /// 需要端侧继续处理的原因（如「部分条目需要平台删除通道」）
    pub note: Option<String>,
}

impl RemovalReport {
    pub fn removed_paths(&self) -> Vec<String> {
        self.outcomes
            .iter()
            .filter(|o| o.ok)
            .map(|o| o.path.clone())
            .collect()
    }

    pub fn failed_paths(&self) -> Vec<String> {
        self.outcomes
            .iter()
            .filter(|o| !o.ok)
            .map(|o| o.path.clone())
            .collect()
    }

    pub fn slots(&self) -> Vec<String> {
        self.outcomes
            .iter()
            .filter_map(|o| o.slot.clone())
            .collect()
    }

    fn push_ok(&mut self, path: &str, slot: Option<String>) {
        self.outcomes.push(ItemOutcome {
            path: path.to_string(),
            ok: true,
            slot,
            failure: None,
        });
    }

    fn push_fail(&mut self, path: &str, failure: RemovalFailure) {
        self.outcomes.push(ItemOutcome {
            path: path.to_string(),
            ok: false,
            slot: None,
            failure: Some(failure),
        });
    }
}

/// SAF 文档路径形态：`content://…/document/<docId>`
const SAF_DOC_MARKER: &str = "/document/";

/// 把一条曲库 path 分类成「真实路径」或「SAF 文档」。
pub fn classify_path(path: &str) -> RemovalLocator {
    if !path.starts_with("content://") {
        return RemovalLocator::RealPath;
    }
    match path.find(SAF_DOC_MARKER) {
        Some(idx) => RemovalLocator::SafDoc {
            tree_uri: path[..idx].to_string(),
            doc_id: path[idx + SAF_DOC_MARKER.len()..].to_string(),
        },
        None => RemovalLocator::RealPath,
    }
}

/// 生成移除计划（不做任何 IO 变更，纯分类）。
pub fn build_plan(paths: &[String], mode: RemovalMode) -> RemovalPlan {
    let mut items = Vec::with_capacity(paths.len());
    let mut platform_required = Vec::new();
    for path in paths {
        if path.is_empty() {
            continue;
        }
        let locator = classify_path(path);
        if locator.is_platform_required() {
            platform_required.push(path.clone());
        }
        items.push(RemovalItem {
            path: path.clone(),
            locator,
        });
    }
    RemovalPlan {
        mode,
        items,
        platform_required,
    }
}

/// 移入回收站：只处理真实路径；SAF 文档标记 [RemovalFailure::PlatformRequired]。
/// 由调用方先把 SAF 条目交给平台通道，再对本函数结果做合并。
pub fn move_into_trash(trash_root: &Path, paths: &[String]) -> RemovalReport {
    let mut report = RemovalReport::default();
    for path in paths {
        if !matches!(classify_path(path), RemovalLocator::RealPath) {
            report.push_fail(path, RemovalFailure::PlatformRequired);
            continue;
        }
        if crate::security::path_validator::validate_path(path, None).is_err() {
            report.push_fail(path, RemovalFailure::Other);
            continue;
        }
        match trash::move_in(trash_root, Path::new(path)) {
            Ok(entry) => report.push_ok(path, Some(entry.slot)),
            Err(failure) => report.push_fail(path, failure),
        }
    }
    if report
        .outcomes
        .iter()
        .any(|o| o.failure == Some(RemovalFailure::PlatformRequired))
    {
        report.note = Some("部分歌曲位于系统授权目录，只能从曲库移除".to_string());
    }
    report
}

/// 直接删除真实路径文件；SAF 文档同样标记 PlatformRequired。
///
/// 端侧职责：Android 未授予「所有文件访问」时应先走 MediaStore 系统确认框，
/// 用户确认后再调用本函数（此时文件通常已不存在 → NotFound 视为已删）。
pub fn delete_files(paths: &[String]) -> RemovalReport {
    let mut report = RemovalReport::default();
    for path in paths {
        if !matches!(classify_path(path), RemovalLocator::RealPath) {
            report.push_fail(path, RemovalFailure::PlatformRequired);
            continue;
        }
        if let Err(err) = crate::security::path_validator::validate_path(path, None) {
            log::warn!("[removal] 拒绝非法删除路径: {err}");
            report.push_fail(path, RemovalFailure::Other);
            continue;
        }
        let file = PathBuf::from(path);
        if !file.exists() {
            // 系统确认框已代为删除，或文件本就不在：按成功处理避免误导
            report.push_ok(path, None);
            continue;
        }
        match std::fs::remove_file(&file) {
            Ok(()) => report.push_ok(path, None),
            Err(err) => {
                let failure = match err.kind() {
                    std::io::ErrorKind::PermissionDenied => RemovalFailure::PermissionDenied,
                    std::io::ErrorKind::NotFound => RemovalFailure::NotFound,
                    _ => RemovalFailure::Other,
                };
                report.push_fail(path, failure);
            }
        }
    }
    if report
        .outcomes
        .iter()
        .any(|o| o.failure == Some(RemovalFailure::PlatformRequired))
    {
        report.note = Some("部分歌曲位于系统授权目录，需由平台通道删除".to_string());
    }
    report
}

/// 从曲库隐去（记录级）。可直接复用 library 的出库实现。
pub fn mark_hidden(conn: &Connection, paths: &[String]) -> Result<usize, CoreError> {
    crate::music::library::set_songs_user_excluded(conn, &[], paths)
}

/// 取消隐去（恢复到曲库）。
pub fn unhide(conn: &Connection, paths: &[String]) -> Result<usize, CoreError> {
    crate::music::library::set_songs_user_excluded(conn, paths, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("xianyu_removal_{}_{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn classify_splits_saf_documents() {
        let real = classify_path("/storage/emulated/0/Music/a.flac");
        assert_eq!(real, RemovalLocator::RealPath);

        let saf = classify_path("content://com.android.externalstorage.documents/tree/primary%3AMusic/document/primary%3AMusic%2Fa.flac");
        match saf {
            RemovalLocator::SafDoc { tree_uri, doc_id } => {
                assert_eq!(
                    tree_uri,
                    "content://com.android.externalstorage.documents/tree/primary%3AMusic"
                );
                assert_eq!(doc_id, "primary%3AMusic%2Fa.flac");
            }
            _ => panic!("SAF 路径应分类为 SafDoc"),
        }

        // 含 content:// 但没有 /document/ 段：回落真实路径（交由端侧自行判断）
        assert_eq!(
            classify_path("content://media/external/audio/media/42"),
            RemovalLocator::RealPath
        );
    }

    #[test]
    fn plan_collects_platform_items() {
        let paths = vec![
            "/storage/emulated/0/Music/a.flac".to_string(),
            "content://tree/primary%3AMusic/document/primary%3AMusic%2Fb.flac".to_string(),
            String::new(),
        ];
        let plan = build_plan(&paths, RemovalMode::MoveToTrash);
        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.platform_required.len(), 1);
        assert_eq!(plan.real_paths(), vec!["/storage/emulated/0/Music/a.flac"]);
    }

    #[test]
    fn move_and_restore_roundtrip() {
        let root = temp_root("roundtrip");
        let trash = root.join("trash");
        let song = root.join("song.flac");
        std::fs::write(&song, b"audio").unwrap();

        let report = move_into_trash(&trash, &[song.to_string_lossy().to_string()]);
        assert!(report.outcomes[0].ok);
        assert!(!song.exists(), "文件应已离开原路径");

        let entries = list_trash(&trash);
        assert_eq!(entries.len(), 1);

        let outcome = restore_from_trash(&trash, &entries[0].slot, None).unwrap();
        assert_eq!(outcome, RestoreOutcome::Restored);
        assert!(song.exists(), "恢复后文件应回到原路径");
        assert!(list_trash(&trash).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_refuses_to_overwrite() {
        let root = temp_root("overwrite");
        let trash = root.join("trash");
        let song = root.join("song.flac");
        std::fs::write(&song, b"v1").unwrap();
        move_into_trash(&trash, &[song.to_string_lossy().to_string()]);
        std::fs::write(&song, b"v2").unwrap(); // 用户在回收站期间又放了一份

        let entries = list_trash(&trash);
        let outcome = restore_from_trash(&trash, &entries[0].slot, None).unwrap();
        assert_eq!(outcome, RestoreOutcome::TargetExists);
        assert_eq!(std::fs::read(&song).unwrap(), b"v2");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_files_ignores_missing_and_flags_saf() {
        let root = temp_root("delete");
        let song = root.join("song.flac");
        std::fs::write(&song, b"x").unwrap();
        let report = delete_files(&[
            song.to_string_lossy().to_string(),
            root.join("gone.flac").to_string_lossy().to_string(),
            "content://tree/primary%3AMusic/document/primary%3AMusic%2Fb.flac".to_string(),
        ]);
        assert_eq!(report.removed_paths().len(), 2, "不存在的文件按已删除处理");
        assert_eq!(report.failed_paths().len(), 1, "SAF 条目交回端侧");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn quota_evicts_oldest_first() {
        let root = temp_root("quota");
        let trash = root.join("trash");
        for i in 0..3 {
            let f = root.join(format!("s{i}.flac"));
            std::fs::write(&f, vec![0u8; 1024]).unwrap();
            move_into_trash(&trash, &[f.to_string_lossy().to_string()]);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // 人为把上限压到 2 条：最旧的一条应被清掉
        let report = trash::enforce_quota_with_limits(&trash, 2, u64::MAX, u32::MAX).unwrap();
        assert!(report.purged >= 1);
        assert!(list_trash(&trash).len() <= 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mode_parsing_is_strict() {
        assert_eq!(
            RemovalMode::parse("hide_only").unwrap(),
            RemovalMode::HideOnly
        );
        assert_eq!(
            RemovalMode::parse("delete_file").unwrap().mutates_disk(),
            true
        );
        assert!(RemovalMode::parse("nuke").is_err());
    }
}

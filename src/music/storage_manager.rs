//! 存储空间分类统计与清理（Mobile / Desktop / Watch 三端共用）。
//!
//! 只做与宿主无关的目录/文件统计与删除；路径由宿主按平台注入（`StoragePaths`），
//! 未知分类、相对路径、系统根目录一律拒绝。目录遍历不跟随符号链接。
//! 分类元数据（id / group / 是否可清理 / 是否纳入一键清理）是唯一事实源，
//! 三端 UI 只负责文案、分组展示与平台缓存管理器联动。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// 宿主注入的存储路径表（JSON 字段 camelCase，缺省字段视为该分类不存在）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StoragePaths {
    pub stream_cache_dir: Option<String>,
    pub remote_audio_dir: Option<String>,
    pub video_background_dir: Option<String>,
    pub cover_cache_dir: Option<String>,
    pub online_images_dir: Option<String>,
    pub artwork_cache_dir: Option<String>,
    pub sheet_cache_dir: Option<String>,
    /// 仅传应用私有缓存根目录（严禁传系统共享 TEMP 根目录）。
    pub temp_dir: Option<String>,
    pub opened_dir: Option<String>,
    pub snapshot_path: Option<String>,
    pub db_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Dir,
    File,
}

impl EntryKind {
    fn as_str(self) -> &'static str {
        match self {
            EntryKind::Dir => "dir",
            EntryKind::File => "file",
        }
    }
}

struct CategoryDef {
    id: &'static str,
    group: &'static str,
    kind: EntryKind,
    clearable: bool,
    include_in_clear_all: bool,
}

/// 存储分类唯一事实源。顺序即 UI 建议展示顺序。
const CATEGORIES: &[CategoryDef] = &[
    CategoryDef {
        id: "stream_cache",
        group: "media",
        kind: EntryKind::Dir,
        clearable: true,
        include_in_clear_all: true,
    },
    CategoryDef {
        id: "remote_audio",
        group: "media",
        kind: EntryKind::Dir,
        clearable: true,
        include_in_clear_all: true,
    },
    CategoryDef {
        id: "video_background",
        group: "media",
        kind: EntryKind::Dir,
        clearable: true,
        include_in_clear_all: true,
    },
    CategoryDef {
        id: "cover_cache",
        group: "covers",
        kind: EntryKind::Dir,
        clearable: true,
        include_in_clear_all: true,
    },
    CategoryDef {
        id: "online_images",
        group: "covers",
        kind: EntryKind::Dir,
        clearable: true,
        include_in_clear_all: true,
    },
    CategoryDef {
        id: "artwork_cache",
        group: "covers",
        kind: EntryKind::Dir,
        clearable: true,
        include_in_clear_all: true,
    },
    CategoryDef {
        id: "sheet_cache",
        group: "online",
        kind: EntryKind::Dir,
        clearable: true,
        include_in_clear_all: true,
    },
    CategoryDef {
        id: "temp_files",
        group: "temp",
        kind: EntryKind::Dir,
        clearable: true,
        include_in_clear_all: true,
    },
    CategoryDef {
        id: "opened_files",
        group: "temp",
        kind: EntryKind::Dir,
        clearable: true,
        include_in_clear_all: true,
    },
    CategoryDef {
        id: "library_snapshot",
        group: "library",
        kind: EntryKind::File,
        clearable: true,
        include_in_clear_all: true,
    },
    CategoryDef {
        id: "library_db",
        group: "library",
        kind: EntryKind::File,
        clearable: false,
        include_in_clear_all: false,
    },
];

/// 单个分类的占用报告。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageCategoryReport {
    pub id: String,
    pub group: String,
    pub kind: String,
    pub clearable: bool,
    pub include_in_clear_all: bool,
    pub bytes: u64,
    pub files: u64,
}

/// 全部已注入路径的分类占用汇总。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageReport {
    pub categories: Vec<StorageCategoryReport>,
    pub total_bytes: u64,
    pub clearable_bytes: u64,
}

/// 单分类清理结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearResult {
    pub id: String,
    pub ok: bool,
    pub error: Option<String>,
    pub freed_bytes: u64,
    pub deleted_files: u64,
    pub failed_files: u64,
}

/// 一键清理汇总结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearAllResult {
    pub items: Vec<ClearResult>,
    pub freed_bytes: u64,
    pub deleted_files: u64,
    pub failed_files: u64,
}

/// 曲库数据库 VACUUM 结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VacuumResult {
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub saved_bytes: u64,
}

impl CategoryDef {
    fn path<'a>(&self, paths: &'a StoragePaths) -> Option<&'a str> {
        let raw = match self.id {
            "stream_cache" => paths.stream_cache_dir.as_deref(),
            "remote_audio" => paths.remote_audio_dir.as_deref(),
            "video_background" => paths.video_background_dir.as_deref(),
            "cover_cache" => paths.cover_cache_dir.as_deref(),
            "online_images" => paths.online_images_dir.as_deref(),
            "artwork_cache" => paths.artwork_cache_dir.as_deref(),
            "sheet_cache" => paths.sheet_cache_dir.as_deref(),
            "temp_files" => paths.temp_dir.as_deref(),
            "opened_files" => paths.opened_dir.as_deref(),
            "library_snapshot" => paths.snapshot_path.as_deref(),
            "library_db" => paths.db_path.as_deref(),
            _ => None,
        }?;
        if raw.trim().is_empty() {
            None
        } else {
            Some(raw)
        }
    }
}

fn find_category(id: &str) -> Option<&'static CategoryDef> {
    CATEGORIES.iter().find(|def| def.id == id)
}

/// 词法规范化（不访问文件系统）：去掉 `.`、消解 `..`、统一分隔符。
fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// 清理目标安全闸：必须是绝对路径且至少包含两级普通目录名，
/// 防止误把盘符根、`/` 或单级系统目录当缓存根清空。
fn ensure_safe_target(path: &Path, must_be_dir: bool) -> Result<(), CoreError> {
    if !path.is_absolute() {
        return Err(CoreError::invalid_argument(format!(
            "存储路径必须为绝对路径: {}",
            path.display()
        )));
    }
    let normal_components = path
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();
    if normal_components < 2 {
        return Err(CoreError::invalid_argument(format!(
            "拒绝清理系统级目录: {}",
            path.display()
        )));
    }
    if must_be_dir && path.exists() && !path.is_dir() {
        return Err(CoreError::invalid_argument(format!(
            "存储路径不是目录: {}",
            path.display()
        )));
    }
    Ok(())
}

/// 统计其它分类中嵌套在 `root` 内的路径，用于 `temp_files` 遍历/清理时排除，
/// 避免与专属分类重复计数或误删（Android 上 temp 与 cache 根可能是同一目录）。
fn nested_excluded_paths(paths: &StoragePaths, root: &Path, self_id: &str) -> BTreeSet<PathBuf> {
    let root_norm = normalize_path(root);
    let mut excluded = BTreeSet::new();
    for def in CATEGORIES {
        if def.id == self_id {
            continue;
        }
        let Some(raw) = def.path(paths) else {
            continue;
        };
        let Some(path) = absolute_or_none(raw) else {
            continue;
        };
        let norm = normalize_path(&path);
        if norm != root_norm && norm.starts_with(&root_norm) {
            excluded.insert(norm);
        }
    }
    excluded
}

fn absolute_or_none(raw: &str) -> Option<PathBuf> {
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        Some(path)
    } else {
        None
    }
}

/// 目录占用（字节数 + 普通文件数）。不跟随符号链接；读取失败的条目跳过并记录日志。
fn measure_dir(root: &Path, excluded: &BTreeSet<PathBuf>) -> (u64, u64) {
    let mut bytes = 0u64;
    let mut files = 0u64;
    if !root.exists() {
        return (0, 0);
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                log::debug!("[storage] 读取目录失败 {}: {e}", dir.display());
                continue;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !excluded.is_empty() && excluded.contains(&normalize_path(&path)) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let file_type = meta.file_type();
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file() {
                bytes = bytes.saturating_add(meta.len());
                files += 1;
            }
        }
    }
    (bytes, files)
}

fn measure_file(path: &Path) -> (u64, u64) {
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() => (meta.len(), 1),
        _ => (0, 0),
    }
}

/// 删除目录下所有子项（保留根目录本身），不跟随符号链接；单个子项失败不中断。
fn clear_dir_children(
    root: &Path,
    excluded: &BTreeSet<PathBuf>,
) -> Result<(u64, u64, u64), CoreError> {
    if !root.exists() {
        return Ok((0, 0, 0));
    }
    if !root.is_dir() {
        return Err(CoreError::invalid_argument(format!(
            "存储路径不是目录: {}",
            root.display()
        )));
    }
    let entries = fs::read_dir(root)
        .map_err(|e| CoreError::io(format!("读取目录失败 {}: {e}", root.display())))?;
    let mut freed_bytes = 0u64;
    let mut deleted_files = 0u64;
    let mut failed_files = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if !excluded.is_empty() && excluded.contains(&normalize_path(&path)) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            failed_files += 1;
            continue;
        };
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            // 只移除符号链接本身，不进入目标。
            match fs::remove_file(&path) {
                Ok(()) => deleted_files += 1,
                Err(e) => {
                    log::warn!("[storage] 删除符号链接失败 {}: {e}", path.display());
                    failed_files += 1;
                }
            }
            continue;
        }
        if file_type.is_dir() {
            let (child_bytes, child_files) = measure_dir(&path, &BTreeSet::new());
            match fs::remove_dir_all(&path) {
                Ok(()) => {
                    freed_bytes = freed_bytes.saturating_add(child_bytes);
                    deleted_files += child_files;
                }
                Err(e) => {
                    log::warn!("[storage] 删除目录失败 {}: {e}", path.display());
                    failed_files += child_files.max(1);
                }
            }
        } else if file_type.is_file() {
            let len = meta.len();
            match fs::remove_file(&path) {
                Ok(()) => {
                    freed_bytes = freed_bytes.saturating_add(len);
                    deleted_files += 1;
                }
                Err(e) => {
                    log::warn!("[storage] 删除文件失败 {}: {e}", path.display());
                    failed_files += 1;
                }
            }
        }
    }
    Ok((freed_bytes, deleted_files, failed_files))
}

/// 汇总当前已注入路径的全部缓存占用。
pub fn storage_report(paths: &StoragePaths) -> Result<StorageReport, CoreError> {
    let mut categories = Vec::new();
    let mut total_bytes = 0u64;
    let mut clearable_bytes = 0u64;
    for def in CATEGORIES {
        let Some(raw) = def.path(paths) else {
            continue;
        };
        let Some(path) = absolute_or_none(raw) else {
            log::warn!("[storage] 忽略相对路径分类 {}: {raw}", def.id);
            continue;
        };
        // 不存在的目录/文件不返回空行，避免手表等端出现一堆与本机无关的 0 B 分类。
        if !path.exists() {
            continue;
        }
        let (bytes, files) = match def.kind {
            EntryKind::Dir => {
                let excluded = if def.id == "temp_files" {
                    nested_excluded_paths(paths, &path, def.id)
                } else {
                    BTreeSet::new()
                };
                measure_dir(&path, &excluded)
            }
            EntryKind::File => measure_file(&path),
        };
        total_bytes = total_bytes.saturating_add(bytes);
        if def.clearable {
            clearable_bytes = clearable_bytes.saturating_add(bytes);
        }
        categories.push(StorageCategoryReport {
            id: def.id.to_owned(),
            group: def.group.to_owned(),
            kind: def.kind.as_str().to_owned(),
            clearable: def.clearable,
            include_in_clear_all: def.include_in_clear_all,
            bytes,
            files,
        });
    }
    Ok(StorageReport {
        categories,
        total_bytes,
        clearable_bytes,
    })
}

#[cfg(feature = "player")]
fn pre_clear_stream_cache_memory() {
    crate::player::stream_cache::clear_all();
}

#[cfg(not(feature = "player"))]
fn pre_clear_stream_cache_memory() {}

#[cfg(all(feature = "music_library", feature = "database"))]
fn clear_cover_index_after_cache_removed(paths: &StoragePaths) -> Result<(), CoreError> {
    let Some(db_path) = paths.db_path.as_deref().filter(|p| !p.trim().is_empty()) else {
        return Ok(());
    };
    super::cover_index::clear_cover_index(db_path)?;
    Ok(())
}

#[cfg(not(all(feature = "music_library", feature = "database")))]
fn clear_cover_index_after_cache_removed(_paths: &StoragePaths) -> Result<(), CoreError> {
    Ok(())
}

/// 清理单个缓存分类。
///
/// `cover_cache` 额外联动 `cover_index`（DB 路径表 + 内存索引 + `songs.cover_thumb_path`）；
/// `library_db` 非缓存不可清理；`temp_files` 自动排除其它专属分类目录。
pub fn clear_storage_category(
    paths: &StoragePaths,
    category_id: &str,
) -> Result<ClearResult, CoreError> {
    let def = find_category(category_id)
        .ok_or_else(|| CoreError::invalid_argument(format!("未知存储分类: {category_id}")))?;
    if !def.clearable {
        return Err(CoreError::invalid_argument(format!(
            "该分类不是缓存，不可清理: {category_id}"
        )));
    }
    let raw = def
        .path(paths)
        .ok_or_else(|| CoreError::invalid_argument(format!("缺少存储分类路径: {category_id}")))?;
    let target = PathBuf::from(raw);
    let (freed_bytes, deleted_files, failed_files) = match def.kind {
        EntryKind::Dir => {
            ensure_safe_target(&target, true)?;
            let excluded = if def.id == "temp_files" {
                nested_excluded_paths(paths, &target, def.id)
            } else {
                BTreeSet::new()
            };
            if def.id == "stream_cache" {
                // 流缓存先在 Core 内清内存索引（避免索引指向已删文件），再清磁盘残留孤儿文件。
                // 先测体积再 clear_all：clear_all 会删掉索引内文件，后测会把这部分漏计。
                let (bytes, files) = measure_dir(&target, &excluded);
                pre_clear_stream_cache_memory();
                let (_, _, failed_files) = clear_dir_children(&target, &excluded)?;
                (bytes, files, failed_files)
            } else {
                clear_dir_children(&target, &excluded)?
            }
        }
        EntryKind::File => {
            ensure_safe_target(&target, false)?;
            let (bytes, files) = measure_file(&target);
            match fs::remove_file(&target) {
                Ok(()) => (bytes, files, 0),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (0, 0, 0),
                Err(e) => {
                    log::warn!("[storage] 删除文件失败 {}: {e}", target.display());
                    (0, 0, files.max(1))
                }
            }
        }
    };
    if def.id == "cover_cache" {
        // 文件已删；即使索引联动失败也先报告文件清理结果。
        if let Err(e) = clear_cover_index_after_cache_removed(paths) {
            log::warn!("[storage] 清理封面索引失败: {e}");
        }
        // 清掉 Rust 侧「无封面」内存负缓存，避免刚清理后的曲目被旧负结论挡住。
        #[cfg(feature = "music_library")]
        super::covers::clear_no_cover_negative_cache();
    }
    Ok(ClearResult {
        id: def.id.to_owned(),
        ok: failed_files == 0,
        error: if failed_files == 0 {
            None
        } else {
            Some(format!("{failed_files} 个文件未能删除"))
        },
        freed_bytes,
        deleted_files,
        failed_files,
    })
}

/// 一键清理全部可安全清理的缓存（不包含曲库数据库本体）。
pub fn clear_all_storage_caches(paths: &StoragePaths) -> Result<ClearAllResult, CoreError> {
    let mut items = Vec::new();
    let mut freed_bytes = 0u64;
    let mut deleted_files = 0u64;
    let mut failed_files = 0u64;
    for def in CATEGORIES {
        if !def.clearable || !def.include_in_clear_all || def.path(paths).is_none() {
            continue;
        }
        match clear_storage_category(paths, def.id) {
            Ok(item) => {
                freed_bytes = freed_bytes.saturating_add(item.freed_bytes);
                deleted_files += item.deleted_files;
                failed_files += item.failed_files;
                items.push(item);
            }
            Err(e) => {
                log::warn!("[storage] 清理分类 {} 失败: {e}", def.id);
                items.push(ClearResult {
                    id: def.id.to_owned(),
                    ok: false,
                    error: Some(e.to_string()),
                    freed_bytes: 0,
                    deleted_files: 0,
                    failed_files: 0,
                });
            }
        }
    }
    Ok(ClearAllResult {
        items,
        freed_bytes,
        deleted_files,
        failed_files,
    })
}

/// 曲库数据库 VACUUM 压缩（维护动作，不是缓存清理）。
#[cfg(feature = "database")]
pub fn vacuum_library_db(db_path: &str) -> Result<VacuumResult, CoreError> {
    let path = Path::new(db_path);
    let before_bytes = measure_file(path).0;
    let conn_arc = crate::database::shared_conn(db_path)?;
    {
        let conn = conn_arc.lock().map_err(|_| CoreError::io("数据库锁异常"))?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        conn.execute_batch("VACUUM;")
            .map_err(|e| CoreError::io(format!("数据库 VACUUM 失败: {e}")))?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    let after_bytes = measure_file(path).0;
    Ok(VacuumResult {
        before_bytes,
        after_bytes,
        saved_bytes: before_bytes.saturating_sub(after_bytes),
    })
}

#[cfg(test)]
#[path = "storage_manager_tests.rs"]
mod tests;

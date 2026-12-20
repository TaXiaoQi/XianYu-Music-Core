use crate::error::CoreError;
// 应用内回收站：三端共用的目录布局、配额与恢复策略（纯 std::fs，无平台依赖）。
//
// 布局：`<trash_root>/<slot>/meta.json` + `<trash_root>/<slot>/<原文件名>`
// slot = `<毫秒时间戳>_<计数器>`，天然按时间排序且避免同名冲突。
// 恢复：目标已存在一律拒绝（绝不覆盖用户文件），由 UI 提示让用户处理。
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{RemovalFailure, RemovalReport};

pub const TRASH_MAX_ENTRIES: usize = 200;
pub const TRASH_MAX_BYTES: u64 = 500 * 1024 * 1024;
pub const TRASH_MAX_AGE_DAYS: u32 = 30;

const META_NAME: &str = "meta.json";
static SLOT_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashEntry {
    /// 槽位目录名（撤销/恢复/清空都以它为句柄）
    pub slot: String,
    pub source_path: String,
    pub name: String,
    pub size: u64,
    pub trashed_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreOutcome {
    Restored,
    /// 原路径已被占用，拒绝覆盖
    TargetExists,
    /// 回收站里的文件已不存在
    Missing,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct QuotaReport {
    pub purged: usize,
    pub remaining: usize,
    pub remaining_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TrashMeta {
    source_path: String,
    name: String,
    size: u64,
    trashed_at_ms: i64,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn ensure_root(root: &Path) -> io::Result<()> {
    if !root.exists() {
        fs::create_dir_all(root)?;
    }
    Ok(())
}

fn new_slot() -> String {
    let seq = SLOT_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}_{}", now_ms(), seq)
}

/// 把真实文件搬进回收站：同卷 rename，跨卷退化为 copy+delete。
/// SAF 文档不在此处理（由端侧平台通道负责）。
pub fn move_in(trash_root: &Path, source: &Path) -> Result<TrashEntry, RemovalFailure> {
    if !source.exists() {
        return Err(RemovalFailure::NotFound);
    }
    ensure_root(trash_root).map_err(|_| RemovalFailure::Trash)?;
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let slot = new_slot();
    let slot_dir = trash_root.join(&slot);
    if fs::create_dir_all(&slot_dir).is_err() {
        return Err(RemovalFailure::Trash);
    }
    let target = slot_dir.join(&name);
    let moved = match fs::rename(source, &target) {
        Ok(()) => Ok(()),
        Err(_) => fs::copy(source, &target).and_then(|_| fs::remove_file(source)),
    };
    if let Err(err) = moved {
        let _ = fs::remove_dir_all(&slot_dir);
        return Err(match err.kind() {
            io::ErrorKind::PermissionDenied => RemovalFailure::PermissionDenied,
            _ => RemovalFailure::Trash,
        });
    }
    let size = fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    let meta = TrashMeta {
        source_path: source.to_string_lossy().to_string(),
        name: name.clone(),
        size,
        trashed_at_ms: now_ms(),
    };
    let meta_json = serde_json::to_vec(&meta).unwrap_or_default();
    if fs::write(slot_dir.join(META_NAME), meta_json).is_err() {
        // 元信息写不进就无法恢复：把文件搬回原位，避免产生「幽灵副本」
        let _ = fs::rename(&target, source);
        let _ = fs::remove_dir_all(&slot_dir);
        return Err(RemovalFailure::Trash);
    }
    Ok(TrashEntry {
        slot,
        source_path: meta.source_path,
        name,
        size,
        trashed_at_ms: meta.trashed_at_ms,
    })
}

/// 槽位名只允许回收站根下的直接子目录名（挡住 `../`、分隔符、盘符等路径穿越）。
fn valid_slot(slot: &str) -> bool {
    !slot.is_empty()
        && slot != "."
        && slot != ".."
        && !slot.contains("..")
        && !slot.contains('/')
        && !slot.contains('\\')
        && !slot.contains(':')
        && !slot.contains('\0')
}

fn read_entry(trash_root: &Path, slot: &str) -> Option<TrashEntry> {
    if !valid_slot(slot) {
        return None;
    }
    let slot_dir = trash_root.join(slot);
    let raw = fs::read(slot_dir.join(META_NAME)).ok()?;
    let meta: TrashMeta = serde_json::from_slice(&raw).ok()?;
    Some(TrashEntry {
        slot: slot.to_string(),
        source_path: meta.source_path,
        name: meta.name,
        size: meta.size,
        trashed_at_ms: meta.trashed_at_ms,
    })
}

/// 回收站全部条目，按搬入时间升序（最旧在前）
pub fn list_trash(trash_root: &Path) -> Vec<TrashEntry> {
    let mut out = Vec::new();
    let Ok(items) = fs::read_dir(trash_root) else {
        return out;
    };
    for item in items.flatten() {
        let Ok(file_type) = item.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let slot = item.file_name().to_string_lossy().to_string();
        if let Some(entry) = read_entry(trash_root, &slot) {
            out.push(entry);
        }
    }
    out.sort_by_key(|e| (e.trashed_at_ms, e.slot.clone()));
    out
}

/// 从回收站恢复到原路径（或指定目标）。目标已存在 → [RestoreOutcome::TargetExists]。
pub fn restore_from_trash(
    trash_root: &Path,
    slot: &str,
    target_override: Option<&str>,
) -> Result<RestoreOutcome, CoreError> {
    let entry = read_entry(trash_root, slot).ok_or_else(|| format!("回收站条目不存在: {slot}"))?;
    let slot_dir = trash_root.join(slot);
    let stored = slot_dir.join(&entry.name);
    if !stored.exists() {
        return Ok(RestoreOutcome::Missing);
    }
    let target = PathBuf::from(target_override.unwrap_or(&entry.source_path));
    if target.exists() {
        return Ok(RestoreOutcome::TargetExists);
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let moved = match fs::rename(&stored, &target) {
        Ok(()) => Ok(()),
        Err(_) => fs::copy(&stored, &target).and_then(|_| fs::remove_file(&stored)),
    };
    moved.map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(&slot_dir);
    Ok(RestoreOutcome::Restored)
}

/// 永久清空指定槽位，返回实际清掉的条数
pub fn purge_trash(trash_root: &Path, slots: &[String]) -> usize {
    let mut purged = 0;
    for slot in slots {
        // 只允许删回收站根下的直接子目录，挡住传入 ../ 之类
        if !valid_slot(slot) {
            continue;
        }
        let slot_dir = trash_root.join(slot);
        if slot_dir.is_dir() && fs::remove_dir_all(&slot_dir).is_ok() {
            purged += 1;
        }
    }
    purged
}

/// 当前占用（条数, 字节）
pub fn trash_usage(trash_root: &Path) -> (usize, u64) {
    let entries = list_trash(trash_root);
    let bytes = entries.iter().map(|e| e.size).sum();
    (entries.len(), bytes)
}

/// 按默认配额收敛（30 天 / 200 条 / 500MB）
pub fn enforce_quota(trash_root: &Path) -> Result<QuotaReport, CoreError> {
    enforce_quota_with_limits(
        trash_root,
        TRASH_MAX_ENTRIES,
        TRASH_MAX_BYTES,
        TRASH_MAX_AGE_DAYS,
    )
}

/// 配额收敛：先清过期，再按最旧优先压到条数/体积上限内。
/// 上限参数化成函数便于单测（生产走 [enforce_quota] 的默认常量）。
pub fn enforce_quota_with_limits(
    trash_root: &Path,
    max_entries: usize,
    max_bytes: u64,
    max_age_days: u32,
) -> Result<QuotaReport, CoreError> {
    let mut entries = list_trash(trash_root);
    let cutoff = now_ms() - (max_age_days as i64) * 24 * 60 * 60 * 1000;
    let expired: Vec<String> = entries
        .iter()
        .filter(|e| e.trashed_at_ms < cutoff)
        .map(|e| e.slot.clone())
        .collect();
    let mut purged = purge_trash(trash_root, &expired);
    if purged > 0 {
        entries = list_trash(trash_root);
    }

    let mut total: u64 = entries.iter().map(|e| e.size).sum();
    let mut count = entries.len();
    for entry in &entries {
        if count <= max_entries && total <= max_bytes {
            break;
        }
        if purge_trash(trash_root, std::slice::from_ref(&entry.slot)) > 0 {
            purged += 1;
            count -= 1;
            total = total.saturating_sub(entry.size);
        }
    }
    Ok(QuotaReport {
        purged,
        remaining: count,
        remaining_bytes: total,
    })
}

/// 把「移入回收站」结果合并进一份 report（端侧把 SAF 条目的平台结果补进来时用）
pub fn merge_trash_report(into: &mut RemovalReport, from: RemovalReport) {
    into.outcomes.extend(from.outcomes);
    if into.note.is_none() {
        into.note = from.note;
    }
}

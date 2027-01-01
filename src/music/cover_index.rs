//! 封面路径持久索引 + 共享连接服务。
//!
//! 目标：列表/播放页封面热路径零 FFI、零 SQLite 打开、零文件存在性检查。
//! - SQLite `cover_index` 表持久化缩略图/高清缓存路径与「无图」状态；
//! - 进程启动时一次加载到内存 `HashMap`，同步查表（`lookup_cover_sync`）；
//! - 异步解析统一走 `database::shared_conn`，解析结果回写 DB + 内存；
//! - 「无图」结论持久化（短 TTL），冷启动不再重读音频标签。

use crate::database::shared_conn;
use crate::error::CoreError;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// 「无图」负缓存有效期（秒）；文件变化/重扫/清缓存会刷新状态，允许重试。
const MISS_TTL_SECS: i64 = 3600;
const PREWARM_MAX_PATHS: usize = 96;

#[derive(Clone, Default)]
struct CoverEntry {
    thumb_path: Option<String>,
    full_path: Option<String>,
    /// 0=未知 1=命中 2=无图
    thumb_state: i64,
    full_state: i64,
    checked_at: i64,
}

struct CachedIndex {
    cache_root: PathBuf,
    entries: Mutex<HashMap<String, CoverEntry>>,
}

static INDEXES: OnceLock<Mutex<HashMap<String, Arc<CachedIndex>>>> = OnceLock::new();

fn indexes() -> &'static Mutex<HashMap<String, Arc<CachedIndex>>> {
    INDEXES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached(db_path: &str) -> Option<Arc<CachedIndex>> {
    indexes()
        .lock()
        .ok()
        .and_then(|map| map.get(db_path).cloned())
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn state_of(entry: &CoverEntry, high_quality: bool) -> (i64, Option<&str>) {
    if high_quality {
        (entry.full_state, entry.full_path.as_deref())
    } else {
        (entry.thumb_state, entry.thumb_path.as_deref())
    }
}

/// 同步查表（热路径零 IO）：
/// - `Some(path)`：命中缓存文件路径；
/// - `Some("")`：持久化「无图」负缓存仍在 TTL 内；
/// - `None`：索引未热 / 未命中 / 负缓存已过期，需要异步解析。
pub fn lookup_cover_sync(db_path: &str, song_path: &str, high_quality: bool) -> Option<String> {
    let idx = cached(db_path)?;
    let entries = idx.entries.lock().ok()?;
    let entry = entries.get(song_path)?;
    let (state, path) = state_of(entry, high_quality);
    if state == 1 {
        return path.filter(|p| !p.is_empty()).map(str::to_owned);
    }
    if state == 2 && now_secs().saturating_sub(entry.checked_at) < MISS_TTL_SECS {
        return Some(String::new());
    }
    None
}

/// 初始化/刷新指定 db 的内存封面索引（一次 SELECT，启动时调用一次）。
pub fn init_cover_index(db_path: &str, cache_root: &Path) -> Result<usize, CoreError> {
    let conn_arc = shared_conn(db_path)?;
    let conn = conn_arc.lock().map_err(|_| "数据库锁异常".to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT ci.song_path,
                    COALESCE(NULLIF(ci.thumb_path, ''), s.cover_thumb_path),
                    ci.full_path,
                    COALESCE(ci.thumb_state, 0),
                    COALESCE(ci.full_state, 0),
                    COALESCE(ci.checked_at, 0)
             FROM cover_index ci
             LEFT JOIN songs s ON s.path = ci.song_path",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            let path: String = row.get(0)?;
            let thumb_raw: Option<String> = row.get(1)?;
            let full_raw: Option<String> = row.get(2)?;
            let mut thumb_state: i64 = row.get(3)?;
            let full_state: i64 = row.get(4)?;
            let checked_at: i64 = row.get(5)?;
            let thumb_path = thumb_raw.filter(|p| !p.is_empty());
            let full_path = full_raw.filter(|p| !p.is_empty());
            // scanner 回写的 songs.cover_thumb_path 视为已知命中。
            if thumb_state == 0 && thumb_path.is_some() {
                thumb_state = 1;
            }
            Ok((
                path,
                CoverEntry {
                    thumb_path,
                    full_path,
                    thumb_state,
                    full_state,
                    checked_at,
                },
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut entries = HashMap::new();
    for row in rows {
        let (path, entry) = row.map_err(|e| e.to_string())?;
        if entry.thumb_state != 0
            || entry.full_state != 0
            || entry.thumb_path.is_some()
            || entry.full_path.is_some()
        {
            entries.insert(path, entry);
        }
    }
    drop(stmt);
    // scanner 直接回写 songs.cover_thumb_path 但还没进 cover_index 的记录也补齐。
    let mut extra_stmt = conn
        .prepare(
            "SELECT s.path, s.cover_thumb_path
             FROM songs s
             WHERE s.cover_thumb_path IS NOT NULL AND s.cover_thumb_path != ''
               AND NOT EXISTS (SELECT 1 FROM cover_index ci WHERE ci.song_path = s.path)",
        )
        .map_err(|e| e.to_string())?;
    let extra_rows = extra_stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    for row in extra_rows {
        let (path, thumb) = row.map_err(|e| e.to_string())?;
        if thumb.is_empty() {
            continue;
        }
        entries.insert(
            path,
            CoverEntry {
                thumb_path: Some(thumb),
                thumb_state: 1,
                ..CoverEntry::default()
            },
        );
    }
    drop(extra_stmt);
    drop(conn);
    let count = entries.len();
    indexes()
        .lock()
        .map_err(|_| "封面索引锁异常".to_string())?
        .insert(
            db_path.to_owned(),
            Arc::new(CachedIndex {
                cache_root: cache_root.to_path_buf(),
                entries: Mutex::new(entries),
            }),
        );
    Ok(count)
}

fn record_result(
    db_path: &str,
    conn: &Connection,
    song_path: &str,
    high_quality: bool,
    path: Option<&str>,
) -> Result<(), CoreError> {
    let now = now_secs();
    let stored: Option<&str> = path.filter(|p| !p.is_empty());
    let state: i64 = if stored.is_some() { 1 } else { 2 };
    if high_quality {
        conn.execute(
            "INSERT INTO cover_index (song_path, full_path, full_state, checked_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(song_path) DO UPDATE SET
                 full_path = excluded.full_path,
                 full_state = excluded.full_state,
                 checked_at = excluded.checked_at",
            rusqlite::params![song_path, stored, state, now],
        )
        .map_err(|e| e.to_string())?;
    } else {
        conn.execute(
            "INSERT INTO cover_index (song_path, thumb_path, thumb_state, checked_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(song_path) DO UPDATE SET
                 thumb_path = excluded.thumb_path,
                 thumb_state = excluded.thumb_state,
                 checked_at = excluded.checked_at",
            rusqlite::params![song_path, stored, state, now],
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(idx) = cached(db_path) {
        if let Ok(mut map) = idx.entries.lock() {
            let entry = map.entry(song_path.to_owned()).or_default();
            if high_quality {
                entry.full_path = stored.map(str::to_owned);
                entry.full_state = state;
            } else {
                entry.thumb_path = stored.map(str::to_owned);
                entry.thumb_state = state;
            }
            entry.checked_at = now;
        }
    }
    Ok(())
}

/// 解析单首歌曲的封面（共享连接 + 回写持久/内存索引）。返回空串表示确认无图。
pub async fn resolve_cover_explicit(
    db_path: &str,
    cache_root: &Path,
    song_path: &str,
    high_quality: bool,
) -> Result<String, CoreError> {
    let conn = shared_conn(db_path)?;
    let result = if high_quality {
        crate::music::covers::get_song_cover(
            cache_root.to_path_buf(),
            conn.clone(),
            song_path.to_owned(),
        )
        .await?
    } else {
        crate::music::covers::get_song_cover_thumbnail(
            cache_root.to_path_buf(),
            conn.clone(),
            song_path.to_owned(),
        )
        .await?
    };
    let stored = if result.is_empty() {
        None
    } else {
        Some(result.as_str())
    };
    {
        let guard = conn.lock().map_err(|_| "数据库锁异常".to_string())?;
        record_result(db_path, &guard, song_path, high_quality, stored)?;
    }
    Ok(result)
}

/// 解析单首歌曲封面（cache_root 来自 `init_cover_index`）。
pub async fn resolve_cover_cached(
    db_path: &str,
    song_path: &str,
    high_quality: bool,
) -> Result<String, CoreError> {
    let cache_root = cached(db_path)
        .map(|idx| idx.cache_root.clone())
        .ok_or_else(|| "封面索引未初始化".to_string())?;
    resolve_cover_explicit(db_path, &cache_root, song_path, high_quality).await
}

/// 批量预取：命中项直接返回，未命中项并发解析（沿用 covers 内部并发信号量）。
/// 返回 `song_path -> 缓存路径`；确认无图的值为空串。
pub async fn prewarm_covers(
    db_path: &str,
    paths: Vec<String>,
) -> Result<HashMap<String, String>, CoreError> {
    let idx = cached(db_path).ok_or_else(|| "封面索引未初始化".to_string())?;
    let cache_root = idx.cache_root.clone();
    let mut out: HashMap<String, String> = HashMap::new();
    let mut pending: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for path in paths.into_iter().take(PREWARM_MAX_PATHS) {
        if !seen.insert(path.clone()) {
            continue;
        }
        match lookup_cover_sync(db_path, &path, false) {
            Some(hit) => {
                out.insert(path, hit);
            }
            None => pending.push(path),
        }
    }
    if pending.is_empty() {
        return Ok(out);
    }
    let mut set = tokio::task::JoinSet::new();
    for path in pending {
        let db = db_path.to_owned();
        let root = cache_root.clone();
        set.spawn(async move {
            let result = resolve_cover_explicit(&db, &root, &path, false).await;
            (path, result)
        });
    }
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((path, Ok(value))) => {
                out.insert(path, value);
            }
            Ok((path, Err(e))) => {
                log::warn!("[cover_index] 批量解析封面失败 {path}: {e}");
            }
            Err(e) => {
                log::warn!("[cover_index] 批量解析任务异常: {e}");
            }
        }
    }
    Ok(out)
}

/// 清空封面缓存后同步失效索引（DB 路径/状态 + 内存表 + songs.cover_thumb_path）。
pub fn clear_cover_index(db_path: &str) -> Result<(), CoreError> {
    let conn_arc = shared_conn(db_path)?;
    {
        let conn = conn_arc.lock().map_err(|_| "数据库锁异常".to_string())?;
        conn.execute("DELETE FROM cover_index", [])
            .map_err(|e| e.to_string())?;
        conn.execute("UPDATE songs SET cover_thumb_path = NULL", [])
            .map_err(|e| e.to_string())?;
    }
    if let Some(idx) = cached(db_path) {
        if let Ok(mut map) = idx.entries.lock() {
            map.clear();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xianyu_cover_index_{name}"));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("library.db");
        let _ = std::fs::remove_file(&db);
        db
    }

    #[test]
    fn lookup_sync_uses_persisted_cover_index() {
        let db = temp_db("sync");
        let db_path = db.to_string_lossy().into_owned();
        let cache_root = db.parent().unwrap().join("cover_cache");
        let conn = crate::database::open_conn(&db_path).unwrap();
        conn.execute(
            "INSERT INTO songs (path, title, cover_thumb_path) VALUES (?1, ?2, ?3)",
            rusqlite::params!["/music/a.flac", "A", "/cache/a_thumb.jpg"],
        )
        .unwrap();
        assert!(lookup_cover_sync(&db_path, "/music/a.flac", false).is_none());
        let count = init_cover_index(&db_path, &cache_root).unwrap();
        assert_eq!(count, 1);
        // scanner 回写的 cover_thumb_path 直接视为命中。
        assert_eq!(
            lookup_cover_sync(&db_path, "/music/a.flac", false).as_deref(),
            Some("/cache/a_thumb.jpg")
        );
        // 高清未解析 → None；解析记录后命中。
        assert!(lookup_cover_sync(&db_path, "/music/a.flac", true).is_none());
        record_result(
            &db_path,
            &conn,
            "/music/a.flac",
            true,
            Some("/cache/a_full.jpg"),
        )
        .unwrap();
        record_result(&db_path, &conn, "/music/a.flac", false, None).unwrap();
        assert_eq!(
            lookup_cover_sync(&db_path, "/music/a.flac", true).as_deref(),
            Some("/cache/a_full.jpg")
        );
        assert_eq!(
            lookup_cover_sync(&db_path, "/music/a.flac", false).as_deref(),
            Some("")
        );
        // 重新初始化（模拟冷启动）从持久化表恢复。
        drop(conn);
        init_cover_index(&db_path, &cache_root).unwrap();
        assert_eq!(
            lookup_cover_sync(&db_path, "/music/a.flac", true).as_deref(),
            Some("/cache/a_full.jpg")
        );
        assert_eq!(
            lookup_cover_sync(&db_path, "/music/a.flac", false).as_deref(),
            Some("")
        );
        clear_cover_index(&db_path).unwrap();
        assert!(lookup_cover_sync(&db_path, "/music/a.flac", true).is_none());
    }
}

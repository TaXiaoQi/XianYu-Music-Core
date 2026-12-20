//! v2 歌单同步 ops 应用单点实现（对齐桌面
//! `XianYu-Music-Desktop/src/services/domain/sync/playlistOpsApply.ts`，
//! 与移动端 `XianYu-Music-Mobile/lib/src/sync/playlist_sync_ops.dart` 同构）。
//!
//! 与 v1 下载合并同构：diff 计算在 Server，本模块把 ops 幂等地应用到本地歌单。
//! 纯函数、无 IO：输入当前歌单状态快照与 ops 数组，输出新状态与统计。
//!
//! ## JSON 契约
//!
//! `state`（当前客户端歌单状态快照）：
//!
//! ```json
//! {
//!   "playlists": [                       // 必需：顶层歌单数组
//!     {
//!       "id": "pl-1",                    // 必需：本地歌单 id
//!       "name": "已有",
//!       "songPaths": ["C:/Music/a.mp3"], // 必需：歌曲路径顺序列表
//!       "songs": [ { "path": "...", "title": "...", "artist": "..." } ],
//!                                        // 可选：歌曲元数据（与 songPaths 同序集合）
//!       "cloudId": "c-1",                // 可选：云端歌单 id
//!       "isCloud": false,
//!       "cloudCoverUrl": "", "isFavorite": false, "createdAt": "...",
//!       "renamedAt": 0,                  // 可选：本地改名时间戳（LWW 用）
//!       "sourcePluginId": "", "sourceUrl": "", "sourceRaw": {}
//!     }
//!   ],
//!   "library": [ { "path": "C:/Music/a.mp3", "title": "Song A", "artist": "Artist", "duration": 180 } ],
//!                                        // 可选：本地曲库快照，用于云端路径 → 本地路径重映射；
//!                                        // 缺省视为空曲库（不做重映射）
//!   "cloudKeep": { "c-1": ["lx://x/1"] },
//!                                        // 可选：客户端 keep 集合（云歌曲元数据可解析的本地路径），
//!                                        // 命中的云歌曲跳过不写（仅本地已有，与 v1 songKeepMap 一致）
//!   "pendingDeleted": { "c-1": ["pending://1"] }
//!                                        // 可选：客户端墓碑集合（本地已删、未上报），命中的云歌曲跳过
//! }
//! ```
//!
//! `ops`（Server 下发的增量操作数组，字段与桌面 `SyncOp` / Dart 一致）：
//!
//! - `{"type":"create_playlist","playlist":{...}}`：playlist 含
//!   `id/name/cloudId/cloudCoverUrl/isFavorite/createdAt/renamedAt/sourcePluginId/sourceUrl/sourceRaw/
//!   songs（SyncSongPayload 数组）/deletedSongPaths（云端墓碑路径）`。
//! - `{"type":"add_songs","cloudId":"c-1","id":"pl-1","songs":[...]}`（id 可选，cloudId 未命中时兜底）。
//! - `{"type":"remove_songs","cloudId":"c-1","id":"pl-1","paths":["p1"]}`。
//! - `{"type":"update_playlist_meta","cloudId":"c-1","id":"pl-1","name":"...","renamedAt":123,
//!   "cloudCoverUrl":"...","sourcePluginId":"...","sourceUrl":"..."}`（字段均可选）。
//!
//! 未知 `type` 的 op 被忽略（向前兼容）。ops 按序逐条应用、相互独立。
//!
//! ## 返回
//!
//! [`ApplyResult`]：`new_state` 为应用后的完整状态（除 `playlists` 外其余字段原样保留）；
//! `created_playlists/merged_playlists/added_songs/removed_songs` 与桌面 `SyncOpsOutcome`
//! 口径一致（added 为可见云歌曲写入数，非净新增去重后口径见 merge 内部）；
//! `extra_songs` 为本模块解析出的本地歌曲（对应桌面 `setExtraSongs`，调用方需并入本地曲库）。

use crate::error::CoreError;
use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

/// v2 歌单同步 ops 应用结果。
#[derive(Debug, Clone)]
pub struct ApplyResult {
    /// 应用后的完整状态快照（与入参 `state` 同形状）。
    pub new_state: Value,
    /// create_playlist 新建歌单数。
    pub created_playlists: u32,
    /// 命中既有歌单的合并次数（create 合并 + add_songs 各计一次）。
    pub merged_playlists: u32,
    /// 各歌单可见云歌曲写入总数（与 v1 downloadedSongs 口径一致，非净新增）。
    pub added_songs: u32,
    /// remove_songs 命中删除的 songPaths 条数。
    pub removed_songs: u32,
    /// 解析出的本地歌曲（对应桌面 `setExtraSongs`，调用方并入本地曲库）。
    pub extra_songs: Vec<Value>,
}

// ==================== 本地曲库匹配（对齐桌面 libraryMatch.ts） ====================

fn norm_meta(s: &str) -> String {
    s.trim().to_lowercase()
}

fn is_local_file_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with("lx://")
        && !path.starts_with("plugin://")
        && !path.starts_with("http://")
        && !path.starts_with("https://")
}

fn normalize_duration_sec(duration: f64) -> f64 {
    if duration <= 0.0 {
        0.0
    } else if duration > 1000.0 {
        (duration / 1000.0).round()
    } else {
        duration.round()
    }
}

#[derive(Default)]
struct LibraryIndex {
    by_path: HashMap<String, Value>,
    by_meta: HashMap<String, Vec<Value>>,
}

impl LibraryIndex {
    fn build(songs: &[Value]) -> Self {
        let mut idx = Self::default();
        for song in songs {
            let Some(path) = song.get("path").and_then(Value::as_str) else {
                continue;
            };
            idx.by_path.insert(path.to_string(), song.clone());
            let key = meta_key_of(song);
            idx.by_meta.entry(key).or_default().push(song.clone());
        }
        idx
    }
}

fn meta_key_of(song: &Value) -> String {
    let title = song
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| song.get("name").and_then(Value::as_str))
        .unwrap_or("");
    let artist = song.get("artist").and_then(Value::as_str).unwrap_or("");
    format!("{}|{}", norm_meta(title), norm_meta(artist))
}

/// 云端路径 → 本地路径解析（对齐桌面 `resolveLocalPath`）。
fn resolve_local_path(index: &LibraryIndex, song: &Value, cloud_path: &str) -> String {
    if !is_local_file_path(cloud_path) {
        return cloud_path.to_string();
    }
    if index.by_path.contains_key(cloud_path) {
        return cloud_path.to_string();
    }
    let key = meta_key_of(song);
    let candidates = match index.by_meta.get(&key) {
        Some(c) if !c.is_empty() => c,
        _ => return cloud_path.to_string(),
    };
    if candidates.len() == 1 {
        return candidates[0]
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or(cloud_path)
            .to_string();
    }
    let duration_sec =
        normalize_duration_sec(song.get("duration").and_then(Value::as_f64).unwrap_or(0.0));
    if duration_sec <= 0.0 {
        return candidates[0]
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or(cloud_path)
            .to_string();
    }
    // 与桌面一致：diff <= bestDiff 时持续替换，同 diff 时取最后一个候选
    let mut best: Option<&Value> = None;
    let mut best_diff = 5.0;
    for c in candidates {
        let diff = (c.get("duration").and_then(Value::as_f64).unwrap_or(0.0) - duration_sec).abs();
        if diff <= best_diff {
            best_diff = diff;
            best = Some(c);
        }
    }
    best.and_then(|s| s.get("path"))
        .and_then(Value::as_str)
        .unwrap_or(cloud_path)
        .to_string()
}

// ==================== 云端歌曲载荷 → 本地歌曲（对齐桌面 syncPayloadToSong 关键字段） ====================

/// 移动端 plugin:// 路径 → lx:// 路径转换（对齐桌面 `tryConvertMobilePluginPathToLx`）。
fn try_convert_plugin_path(path: &str, payload: &Map<String, Value>) -> String {
    if !path.starts_with("plugin://") {
        return path.to_string();
    }
    let without_scheme = &path["plugin://".len()..];
    let Some(slash_idx) = without_scheme.find('/') else {
        return path.to_string();
    };
    let raw_platform = &without_scheme[..slash_idx];
    let raw_song_id = &without_scheme[slash_idx + 1..];
    let platform = urlencoding::decode(raw_platform)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| raw_platform.to_string());
    let song_id = urlencoding::decode(raw_song_id)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| raw_song_id.to_string());
    let lx_source = match platform.as_str() {
        "网易云音乐" | "网易音乐" => "wy",
        "QQ音乐" | "qq音乐" => "tx",
        "酷我音乐" => "kw",
        "酷狗音乐" => "kg",
        "咪咕音乐" => "mg",
        "哔哩哔哩" | "bilibili" => "bilibili",
        _ => return path.to_string(),
    };
    if lx_source.is_empty() || song_id.is_empty() {
        return path.to_string();
    }
    // 桌面：songmid 优先取 musicInfo.songmid / musicInfo.mid，缺省用路径里的 songId
    let songmid = payload
        .get("musicInfo")
        .and_then(|m| m.as_object())
        .and_then(|m| {
            m.get("songmid")
                .or_else(|| m.get("mid"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or(song_id.clone());
    format!("lx://{}/{}", lx_source, urlencoding::encode(&songmid))
}

/// 云端歌曲载荷 → 本地歌曲对象：克隆载荷并覆写关键字段（其余字段原样保留），
/// 对齐桌面 `syncPayloadToSong`（payload 展开 + 字段覆写）。
fn payload_to_song(payload: &Value, index: &LibraryIndex) -> Value {
    let Some(obj) = payload.as_object() else {
        return payload.clone();
    };
    let mut song = obj.clone();
    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| obj.get("name").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let artist = obj
        .get("artist")
        .and_then(Value::as_str)
        .unwrap_or("未知歌手")
        .to_string();
    let raw_duration = obj.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
    let duration = if raw_duration > 10000.0 {
        (raw_duration / 1000.0).round()
    } else {
        raw_duration
    };
    let raw_path = obj.get("path").and_then(Value::as_str).unwrap_or("");
    let converted = try_convert_plugin_path(raw_path, obj);
    let resolved = resolve_local_path(index, payload, &converted);

    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| Value::String(s.to_string()))
        .unwrap_or_else(|| Value::String(title.clone()));
    song.insert("name".into(), name);
    song.insert("title".into(), Value::String(title));
    song.insert("path".into(), Value::String(resolved));
    song.insert("artist".into(), Value::String(artist));
    song.insert("duration".into(), Value::from(duration));
    Value::Object(song)
}

// ==================== 杂项读取工具 ====================

fn non_empty_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn song_paths_of(pl: &Value) -> Vec<String> {
    pl.get("songPaths")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn songs_meta_of(pl: &Value) -> Vec<Value> {
    pl.get("songs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn keep_set(state: &Value, key: &str) -> HashMap<String, HashSet<String>> {
    let mut out = HashMap::new();
    if let Some(map) = state.get(key).and_then(Value::as_object) {
        for (cloud_id, paths) in map {
            if let Some(arr) = paths.as_array() {
                out.insert(
                    cloud_id.clone(),
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect(),
                );
            }
        }
    }
    out
}

// ==================== 改名 LWW ====================

/// 改名 LWW：云端 renamedAt 不小于本地时才采纳云端 name；
/// 旧端/旧服务端快照缺省视为 0，不会覆盖本端未同步的改名。
/// 对齐桌面 `applyRenameLww`（renamedAt 有值时即使缺 name 也回写时间戳）。
fn apply_rename_lww(
    meta: &mut Map<String, Value>,
    existing: &Map<String, Value>,
    cloud_name: Option<&str>,
    cloud_renamed_at: Option<i64>,
) {
    let local_at = existing
        .get("renamedAt")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let Some(at) = cloud_renamed_at else { return };
    if at < local_at {
        return;
    }
    if let Some(name) = cloud_name {
        meta.insert("name".into(), Value::String(name.to_string()));
    }
    meta.insert("renamedAt".into(), Value::from(at));
}

// ==================== 墓碑展开与可见歌曲 ====================

/// 与 v1 下载一致：展开墓碑（含云歌曲元数据可解析的本地路径）并过滤 keep/pending。
/// 返回（可见歌曲、云端路径→本地路径重映射表、展开后墓碑集）。
fn visible_local_songs(
    cloud_songs: &[Value],
    cloud_id: &str,
    deleted_paths: &HashSet<String>,
    index: &LibraryIndex,
    kept: &HashMap<String, HashSet<String>>,
    pending: &HashMap<String, HashSet<String>>,
) -> (Vec<Value>, HashMap<String, String>, HashSet<String>) {
    let mut expanded_deleted = deleted_paths.clone();
    if !deleted_paths.is_empty() {
        for raw in cloud_songs {
            if let Some(p) = raw.get("path").and_then(Value::as_str) {
                if deleted_paths.contains(p) {
                    let restored = payload_to_song(raw, index);
                    let resolved = restored.get("path").and_then(Value::as_str).unwrap_or(p);
                    expanded_deleted.insert(resolved.to_string());
                }
            }
        }
    }

    let empty = HashSet::new();
    let kept_set = kept.get(cloud_id).unwrap_or(&empty);
    let pending_set = pending.get(cloud_id).unwrap_or(&empty);
    let visible: Vec<&Value> = cloud_songs
        .iter()
        .filter(|raw| {
            let Some(p) = raw.get("path").and_then(Value::as_str) else {
                return true;
            };
            if expanded_deleted.contains(p) || pending_set.contains(p) {
                return false;
            }
            !kept_set.contains(p)
        })
        .collect();

    let local_songs: Vec<Value> = visible
        .iter()
        .map(|raw| payload_to_song(raw, index))
        .collect();
    let mut path_remap = HashMap::new();
    for (raw, song) in visible.iter().zip(local_songs.iter()) {
        if let Some(original) = raw.get("path").and_then(Value::as_str) {
            if let Some(new_path) = song.get("path").and_then(Value::as_str) {
                if original != new_path {
                    path_remap.insert(original.to_string(), new_path.to_string());
                }
            }
        }
    }
    (local_songs, path_remap, expanded_deleted)
}

// ==================== 合并写回 ====================

/// 把 meta patch 应用到歌单对象（仅写 patch 中出现的字段；cloudId 同时登记索引）。
fn apply_meta_patch(pl: &mut Value, meta: &Map<String, Value>) -> Option<String> {
    let obj = pl.as_object_mut()?;
    for (k, v) in meta {
        obj.insert(k.clone(), v.clone());
    }
    non_empty_str(pl, "cloudId").map(str::to_string)
}

/// 把云端歌曲增量并入既有歌单（路径重映射/墓碑过滤/按 path 去重追加），返回净增歌曲数。
/// 对齐桌面 `mergeIntoExisting`。
fn merge_into_existing(
    pl: &mut Value,
    local_songs: Vec<Value>,
    path_remap: &HashMap<String, String>,
    expanded_deleted: &HashSet<String>,
    meta: &Map<String, Value>,
) -> u32 {
    let obj = match pl.as_object_mut() {
        Some(o) => o,
        None => return 0,
    };

    let mut song_paths = song_paths_of(&Value::Object(obj.clone()));
    let mut songs_meta = songs_meta_of(&Value::Object(obj.clone()));
    let mut net_added: u32 = 0;

    if !path_remap.is_empty() {
        song_paths = song_paths
            .into_iter()
            .map(|p| path_remap.get(&p).cloned().unwrap_or(p))
            .collect();
    }

    if !expanded_deleted.is_empty() {
        song_paths.retain(|p| !expanded_deleted.contains(p));
        if !songs_meta.is_empty() {
            let kept: Vec<Value> = songs_meta
                .iter()
                .filter(|s| {
                    s.get("path")
                        .and_then(Value::as_str)
                        .is_none_or(|p| !expanded_deleted.contains(p))
                })
                .cloned()
                .collect();
            songs_meta = kept;
        }
    }

    let mut seen: HashSet<String> = song_paths.iter().cloned().collect();
    for song in &local_songs {
        if let Some(p) = song.get("path").and_then(Value::as_str) {
            if !seen.contains(p) {
                song_paths.push(p.to_string());
                seen.insert(p.to_string());
                net_added += 1;
            }
        }
    }

    let mut meta_seen: HashSet<String> = songs_meta
        .iter()
        .filter_map(|s| s.get("path"))
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    for song in &local_songs {
        if let Some(p) = song.get("path").and_then(Value::as_str) {
            if !meta_seen.contains(p) {
                songs_meta.push(song.clone());
                meta_seen.insert(p.to_string());
            }
        }
    }

    obj.insert(
        "songPaths".into(),
        Value::Array(
            song_paths
                .iter()
                .map(|p| Value::String(p.clone()))
                .collect(),
        ),
    );
    if songs_meta.is_empty() {
        obj.remove("songs");
    } else {
        obj.insert("songs".into(), Value::Array(songs_meta));
    }

    apply_meta_patch(pl, meta);
    net_added
}

/// create_playlist 未命中既有歌单时的新歌单构造（对齐桌面 `buildNewPlaylist`）。
fn build_new_playlist(cloud_pl: &Value, local_songs: &[Value]) -> Value {
    let mut pl = Map::new();
    pl.insert(
        "id".into(),
        cloud_pl.get("id").cloned().unwrap_or(Value::Null),
    );
    pl.insert(
        "name".into(),
        cloud_pl
            .get("name")
            .cloned()
            .unwrap_or_else(|| Value::String(String::new())),
    );
    pl.insert(
        "songPaths".into(),
        Value::Array(
            local_songs
                .iter()
                .filter_map(|s| {
                    s.get("path")
                        .and_then(Value::as_str)
                        .map(|p| Value::String(p.to_string()))
                })
                .collect(),
        ),
    );
    if !local_songs.is_empty() {
        pl.insert("songs".into(), Value::Array(local_songs.to_vec()));
    }
    if let Some(c) = cloud_pl.get("cloudId") {
        pl.insert("cloudId".into(), c.clone());
    }
    pl.insert("isCloud".into(), Value::Bool(true));
    pl.insert(
        "cloudCoverUrl".into(),
        Value::String(
            non_empty_str(cloud_pl, "cloudCoverUrl")
                .unwrap_or("")
                .to_string(),
        ),
    );
    if let Some(v) = cloud_pl.get("isFavorite") {
        pl.insert("isFavorite".into(), v.clone());
    }
    if let Some(v) = cloud_pl.get("createdAt") {
        pl.insert("createdAt".into(), v.clone());
    }
    if let Some(v) = cloud_pl.get("renamedAt") {
        pl.insert("renamedAt".into(), v.clone());
    }
    if let Some(v) = non_empty_str(cloud_pl, "sourcePluginId") {
        pl.insert("sourcePluginId".into(), Value::String(v.to_string()));
    }
    if let Some(v) = non_empty_str(cloud_pl, "sourceUrl") {
        pl.insert("sourceUrl".into(), Value::String(v.to_string()));
    }
    // 桌面 truthy 判断：非 null 对象即写入（空对象在 JS 中也为 truthy）
    if cloud_pl
        .get("sourceRaw")
        .map(|v| v.is_object())
        .unwrap_or(false)
    {
        pl.insert(
            "sourceRaw".into(),
            cloud_pl.get("sourceRaw").cloned().unwrap_or(Value::Null),
        );
    }
    Value::Object(pl)
}

// ==================== 主入口 ====================

#[path = "playlist_sync_ops_apply_ops.rs"]
mod apply_ops;
use apply_ops::*;
pub use apply_ops::*;

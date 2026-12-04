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
        return candidates[0].get("path").and_then(Value::as_str).unwrap_or(cloud_path).to_string();
    }
    let duration_sec = normalize_duration_sec(song.get("duration").and_then(Value::as_f64).unwrap_or(0.0));
    if duration_sec <= 0.0 {
        return candidates[0].get("path").and_then(Value::as_str).unwrap_or(cloud_path).to_string();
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
    let platform = urlencoding::decode(raw_platform).map(|c| c.into_owned()).unwrap_or_else(|_| raw_platform.to_string());
    let song_id = urlencoding::decode(raw_song_id).map(|c| c.into_owned()).unwrap_or_else(|_| raw_song_id.to_string());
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
    let artist = obj.get("artist").and_then(Value::as_str).unwrap_or("未知歌手").to_string();
    let raw_duration = obj.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
    let duration = if raw_duration > 10000.0 { (raw_duration / 1000.0).round() } else { raw_duration };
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
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

fn songs_meta_of(pl: &Value) -> Vec<Value> {
    pl.get("songs").and_then(Value::as_array).cloned().unwrap_or_default()
}

fn keep_set(state: &Value, key: &str) -> HashMap<String, HashSet<String>> {
    let mut out = HashMap::new();
    if let Some(map) = state.get(key).and_then(Value::as_object) {
        for (cloud_id, paths) in map {
            if let Some(arr) = paths.as_array() {
                out.insert(
                    cloud_id.clone(),
                    arr.iter().filter_map(Value::as_str).map(str::to_string).collect(),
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
    let local_at = existing.get("renamedAt").and_then(Value::as_i64).unwrap_or(0);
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

    let local_songs: Vec<Value> = visible.iter().map(|raw| payload_to_song(raw, index)).collect();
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
                    s.get("path").and_then(Value::as_str).map_or(true, |p| !expanded_deleted.contains(p))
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

    let mut meta_seen: HashSet<String> =
        songs_meta.iter().filter_map(|s| s.get("path")).filter_map(Value::as_str).map(str::to_string).collect();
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
        Value::Array(song_paths.iter().map(|p| Value::String(p.clone())).collect()),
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
    pl.insert("id".into(), cloud_pl.get("id").cloned().unwrap_or(Value::Null));
    pl.insert(
        "name".into(),
        cloud_pl.get("name").cloned().unwrap_or_else(|| Value::String(String::new())),
    );
    pl.insert(
        "songPaths".into(),
        Value::Array(
            local_songs
                .iter()
                .filter_map(|s| s.get("path").and_then(Value::as_str).map(|p| Value::String(p.to_string())))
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
        Value::String(non_empty_str(cloud_pl, "cloudCoverUrl").unwrap_or("").to_string()),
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
    if cloud_pl.get("sourceRaw").map(|v| v.is_object()).unwrap_or(false) {
        pl.insert("sourceRaw".into(), cloud_pl.get("sourceRaw").cloned().unwrap_or(Value::Null));
    }
    Value::Object(pl)
}

// ==================== 主入口 ====================

/// 应用 v2 歌单同步 ops（纯函数、幂等、无 IO）。契约见模块文档。
pub fn apply_sync_ops(state: &Value, ops: &Value) -> Result<ApplyResult, String> {
    let Some(state_obj) = state.as_object() else {
        return Err("state 必须是 JSON 对象".into());
    };
    let Some(ops_arr) = ops.as_array() else {
        return Err("ops 必须是 JSON 数组".into());
    };
    let playlists_src = match state_obj.get("playlists") {
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err("state.playlists 必须是数组".into()),
        None => return Err("state.playlists 缺失".into()),
    };

    let library: Vec<Value> = state_obj.get("library").and_then(Value::as_array).cloned().unwrap_or_default();
    let index = LibraryIndex::build(&library);
    let kept = keep_set(state, "cloudKeep");
    let pending = keep_set(state, "pendingDeleted");

    let mut playlists = playlists_src;
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut by_cloud_id: HashMap<String, usize> = HashMap::new();
    for (i, pl) in playlists.iter().enumerate() {
        if let Some(id) = non_empty_str(pl, "id") {
            by_id.insert(id.to_string(), i);
        }
        if let Some(c) = non_empty_str(pl, "cloudId") {
            by_cloud_id.insert(c.to_string(), i);
        }
    }

    let mut created: u32 = 0;
    let mut merged: u32 = 0;
    let mut added: u32 = 0;
    let mut removed: u32 = 0;
    let mut extra_songs: Vec<Value> = Vec::new();

    for op in ops_arr {
        let Some(op_obj) = op.as_object() else { continue };
        let Some(op_type) = op_obj.get("type").and_then(Value::as_str) else { continue };
        match op_type {
            "create_playlist" => {
                let Some(cloud_pl) = op_obj.get("playlist").and_then(Value::as_object) else { continue };
                if cloud_pl.is_empty() {
                    continue;
                }
                let cloud_pl = Value::Object(cloud_pl.clone());
                let cloud_id = non_empty_str(&cloud_pl, "cloudId").unwrap_or("").to_string();
                let local_id = non_empty_str(&cloud_pl, "id").map(str::to_string);

                // 匹配既有歌单：cloudId 优先、云端快照 id 兜底（消除跨设备重复建单）
                let existing_idx = cloud_id
                    .non_empty()
                    .and_then(|c| by_cloud_id.get(c).copied())
                    .or_else(|| local_id.as_deref().and_then(|id| by_id.get(id).copied()));

                let cloud_songs: Vec<Value> = cloud_pl
                    .get("songs")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter(|v| v.is_object()).cloned().collect())
                    .unwrap_or_default();
                let deleted_paths: HashSet<String> = cloud_pl
                    .get("deletedSongPaths")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                let (local_songs, path_remap, expanded_deleted) = visible_local_songs(
                    &cloud_songs,
                    &cloud_id,
                    &deleted_paths,
                    &index,
                    &kept,
                    &pending,
                );

                if let Some(idx) = existing_idx {
                    // 跨设备重复建单防护：cloudId/id 已匹配到本地歌单 → 走合并语义
                    let mut meta = Map::new();
                    if non_empty_str(&cloud_pl, "cloudCoverUrl").is_some() {
                        meta.insert("cloudCoverUrl".into(), cloud_pl["cloudCoverUrl"].clone());
                    }
                    if non_empty_str(&cloud_pl, "sourcePluginId").is_some() {
                        meta.insert("sourcePluginId".into(), cloud_pl["sourcePluginId"].clone());
                    }
                    if non_empty_str(&cloud_pl, "sourceUrl").is_some() {
                        meta.insert("sourceUrl".into(), cloud_pl["sourceUrl"].clone());
                    }
                    if cloud_pl.get("sourceRaw").map(|v| v.is_object()).unwrap_or(false) {
                        meta.insert("sourceRaw".into(), cloud_pl["sourceRaw"].clone());
                    }
                    meta.insert("isCloud".into(), Value::Bool(true));
                    if !cloud_id.is_empty() {
                        meta.insert("cloudId".into(), Value::String(cloud_id.clone()));
                    }
                    apply_rename_lww(
                        &mut meta,
                        playlists[idx].as_object().unwrap_or(&Map::new()),
                        non_empty_str(&cloud_pl, "name"),
                        cloud_pl.get("renamedAt").and_then(Value::as_i64),
                    );
                    let n = merge_into_existing(&mut playlists[idx], local_songs.clone(), &path_remap, &expanded_deleted, &meta);
                    if let Some(c) = non_empty_str(&playlists[idx], "cloudId") {
                        by_cloud_id.insert(c.to_string(), idx);
                    }
                    merged += 1;
                    added += local_songs.len() as u32;
                    let _ = n;
                    extra_songs.extend(local_songs);
                } else {
                    let pl = build_new_playlist(&cloud_pl, &local_songs);
                    if let Some(id) = non_empty_str(&pl, "id") {
                        by_id.insert(id.to_string(), playlists.len());
                    }
                    if let Some(c) = non_empty_str(&pl, "cloudId") {
                        by_cloud_id.insert(c.to_string(), playlists.len());
                    }
                    playlists.push(pl);
                    created += 1;
                    added += local_songs.len() as u32;
                    extra_songs.extend(local_songs);
                }
            }

            "add_songs" => {
                let cloud_id = non_empty_str(op, "cloudId").unwrap_or("").to_string();
                let local_id = non_empty_str(op, "id").map(str::to_string);
                let existing_idx = cloud_id
                    .non_empty()
                    .and_then(|c| by_cloud_id.get(c).copied())
                    .or_else(|| local_id.as_deref().and_then(|id| by_id.get(id).copied()));
                let Some(idx) = existing_idx else { continue };
                merged += 1;
                // id 兜底命中的歌单回写 cloudId（对齐 v1 按 id 合并时的行为）
                let mut meta = Map::new();
                if non_empty_str(&playlists[idx], "cloudId").is_none() {
                    meta.insert("cloudId".into(), Value::String(cloud_id.clone()));
                }
                let eff_cloud_id =
                    non_empty_str(&playlists[idx], "cloudId").map(str::to_string).unwrap_or(cloud_id);
                let empty = HashSet::new();
                let kept_set = kept.get(&eff_cloud_id).unwrap_or(&empty);
                let pending_set = pending.get(&eff_cloud_id).unwrap_or(&empty);
                let mut local_songs = Vec::new();
                for raw in op.get("songs").and_then(Value::as_array).into_iter().flatten() {
                    let Some(p) = raw.get("path").and_then(Value::as_str) else {
                        local_songs.push(payload_to_song(raw, &index));
                        continue;
                    };
                    if pending_set.contains(p) || kept_set.contains(p) {
                        continue;
                    }
                    local_songs.push(payload_to_song(raw, &index));
                }
                let empty_remap = HashMap::new();
                let empty_tomb = HashSet::new();
                let net_added = merge_into_existing(&mut playlists[idx], local_songs, &empty_remap, &empty_tomb, &meta);
                if let Some(c) = non_empty_str(&playlists[idx], "cloudId") {
                    by_cloud_id.insert(c.to_string(), idx);
                }
                added += net_added;
            }

            "remove_songs" => {
                let cloud_id = non_empty_str(op, "cloudId").unwrap_or("").to_string();
                let local_id = non_empty_str(op, "id").map(str::to_string);
                let existing_idx = cloud_id
                    .non_empty()
                    .and_then(|c| by_cloud_id.get(c).copied())
                    .or_else(|| local_id.as_deref().and_then(|id| by_id.get(id).copied()));
                let Some(idx) = existing_idx else { continue };
                let tombstones: HashSet<String> = op
                    .get("paths")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                if tombstones.is_empty() {
                    continue;
                }
                let before = song_paths_of(&playlists[idx]).len();
                let mut meta = Map::new();
                if non_empty_str(&playlists[idx], "cloudId").is_none() {
                    meta.insert("cloudId".into(), Value::String(cloud_id.clone()));
                }
                let empty_remap = HashMap::new();
                let net_removed =
                    merge_into_existing(&mut playlists[idx], Vec::new(), &empty_remap, &tombstones, &meta) as u32;
                if let Some(c) = non_empty_str(&playlists[idx], "cloudId") {
                    by_cloud_id.insert(c.to_string(), idx);
                }
                // 桌面口径：removed = 过滤前后 songPaths 条数差
                removed += (before - song_paths_of(&playlists[idx]).len()) as u32;
                let _ = net_removed;
            }

            "update_playlist_meta" => {
                let cloud_id = non_empty_str(op, "cloudId").unwrap_or("").to_string();
                let local_id = non_empty_str(op, "id").map(str::to_string);
                let existing_idx = cloud_id
                    .non_empty()
                    .and_then(|c| by_cloud_id.get(c).copied())
                    .or_else(|| local_id.as_deref().and_then(|id| by_id.get(id).copied()));
                let Some(idx) = existing_idx else { continue };
                let mut meta = Map::new();
                if non_empty_str(&playlists[idx], "cloudId").is_none() {
                    meta.insert("cloudId".into(), Value::String(cloud_id.clone()));
                }
                if op.get("cloudCoverUrl").and_then(Value::as_str).is_some() {
                    meta.insert("cloudCoverUrl".into(), op["cloudCoverUrl"].clone());
                }
                if op.get("sourcePluginId").and_then(Value::as_str).is_some() {
                    meta.insert("sourcePluginId".into(), op["sourcePluginId"].clone());
                }
                if op.get("sourceUrl").and_then(Value::as_str).is_some() {
                    meta.insert("sourceUrl".into(), op["sourceUrl"].clone());
                }
                apply_rename_lww(
                    &mut meta,
                    playlists[idx].as_object().unwrap_or(&Map::new()),
                    non_empty_str(op, "name"),
                    op.get("renamedAt").and_then(Value::as_i64),
                );
                merge_into_existing(&mut playlists[idx], Vec::new(), &HashMap::new(), &HashSet::new(), &meta);
                if let Some(c) = non_empty_str(&playlists[idx], "cloudId") {
                    by_cloud_id.insert(c.to_string(), idx);
                }
            }

            _ => {} // 未知 op 类型忽略（向前兼容）
        }
    }

    let mut new_state = state.clone();
    if let Some(obj) = new_state.as_object_mut() {
        obj.insert("playlists".into(), Value::Array(playlists));
    }

    Ok(ApplyResult {
        new_state,
        created_playlists: created,
        merged_playlists: merged,
        added_songs: added,
        removed_songs: removed,
        extra_songs,
    })
}

trait NonEmptyStr {
    fn non_empty(&self) -> Option<&str>;
}

impl NonEmptyStr for String {
    fn non_empty(&self) -> Option<&str> {
        if self.is_empty() { None } else { Some(self) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn song(path: &str, title: &str, artist: &str, duration: f64) -> Value {
        json!({ "path": path, "title": title, "name": title, "artist": artist, "duration": duration })
    }

    fn state(playlists: Value) -> Value {
        json!({ "playlists": playlists })
    }

    fn run(state_v: &Value, ops: Value) -> ApplyResult {
        apply_sync_ops(state_v, &ops).expect("apply_sync_ops 失败")
    }

    #[test]
    fn create_playlist_新建歌单并解析本地路径() {
        let local = song("C:/Music/a.mp3", "Song A", "Artist", 180.0);
        let st = json!({ "playlists": [], "library": [local] });
        let ops = json!([{
            "type": "create_playlist",
            "playlist": {
                "id": "pl-1", "name": "云端歌单", "cloudId": "c-1", "cloudCoverUrl": "http://cover",
                "isFavorite": true, "createdAt": "2026-01-01",
                "songs": [{ "path": "C:/Music/a.mp3", "title": "Song A", "artist": "Artist" }],
            },
        }]);

        let r = run(&st, ops);

        assert_eq!(r.created_playlists, 1);
        let pl = &r.new_state["playlists"][0];
        assert_eq!(pl["cloudId"], "c-1");
        assert_eq!(pl["isCloud"], true);
        assert_eq!(pl["cloudCoverUrl"], "http://cover");
        assert_eq!(pl["songPaths"], json!(["C:/Music/a.mp3"]));
        assert_eq!(r.extra_songs.len(), 1);
    }

    #[test]
    fn create_playlist_按_cloudId_命中既有歌单时走合并而非重复建单() {
        let st = json!({ "playlists": [{
            "id": "pl-1", "name": "已有", "songPaths": ["C:/Music/old.mp3"], "cloudId": "c-1",
        }] });
        let ops = json!([{
            "type": "create_playlist",
            "playlist": {
                "id": "pl-1", "name": "云端歌单", "cloudId": "c-1",
                "songs": [{ "path": "C:/Music/new.mp3", "title": "New", "artist": "A" }],
            },
        }]);

        let r = run(&st, ops);

        assert_eq!(r.created_playlists, 0);
        assert_eq!(r.merged_playlists, 1);
        let pl = &r.new_state["playlists"][0];
        assert_eq!(pl["songPaths"], json!(["C:/Music/old.mp3", "C:/Music/new.mp3"]));
        assert_eq!(pl["isCloud"], true);
    }

    #[test]
    fn create_playlist_在_cloudId_缺失时按本地_id_兜底匹配() {
        let st = json!({ "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": [] }] });
        let ops = json!([{
            "type": "create_playlist",
            "playlist": { "id": "pl-1", "name": "云端歌单", "cloudId": "c-1", "songs": [] },
        }]);

        let r = run(&st, ops);

        assert_eq!(r.created_playlists, 0);
        assert_eq!(r.merged_playlists, 1);
        assert_eq!(r.new_state["playlists"][0]["cloudId"], "c-1");
    }

    #[test]
    fn add_songs_只追加本地没有的歌曲并按_path_去重() {
        let st = json!({ "playlists": [{
            "id": "pl-1", "name": "已有", "songPaths": ["C:/Music/a.mp3"], "cloudId": "c-1",
            "songs": [song("C:/Music/a.mp3", "Song A", "Artist", 180.0)],
        }] });
        let ops = json!([{
            "type": "add_songs", "cloudId": "c-1",
            "songs": [
                { "path": "C:/Music/a.mp3", "title": "Song A", "artist": "Artist" },
                { "path": "C:/Music/b.mp3", "title": "Song B", "artist": "Artist" },
            ],
        }]);

        let r = run(&st, ops);

        assert_eq!(r.added_songs, 1);
        let pl = &r.new_state["playlists"][0];
        assert_eq!(pl["songPaths"], json!(["C:/Music/a.mp3", "C:/Music/b.mp3"]));
        assert_eq!(pl["songs"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn add_songs_过滤_cloudKeep_与_pendingDeleted_中的歌曲() {
        let st = json!({
            "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": [], "cloudId": "c-1" }],
            "cloudKeep": { "c-1": ["keep://1"] },
            "pendingDeleted": { "c-1": ["pending://1"] },
        });
        let ops = json!([{
            "type": "add_songs", "cloudId": "c-1",
            "songs": [
                { "path": "keep://1" },
                { "path": "pending://1" },
                { "path": "lx://ok/1" },
            ],
        }]);

        let r = run(&st, ops);

        assert_eq!(r.new_state["playlists"][0]["songPaths"], json!(["lx://ok/1"]));
        assert_eq!(r.added_songs, 1);
    }

    #[test]
    fn add_songs_无命中歌单时跳过() {
        let st = json!({ "playlists": [] });
        let ops = json!([{ "type": "add_songs", "cloudId": "missing", "songs": [{ "path": "lx://x/1" }] }]);

        let r = run(&st, ops);

        assert_eq!(r.merged_playlists, 0);
        assert_eq!(r.new_state["playlists"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn add_songs_在_cloudId_未命中时按_id_字段兜底匹配() {
        let st = json!({ "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": [] }] });
        let ops = json!([{
            "type": "add_songs", "cloudId": "c-1", "id": "pl-1",
            "songs": [{ "path": "lx://ok/1" }],
        }]);

        let r = run(&st, ops);

        assert_eq!(r.new_state["playlists"][0]["cloudId"], "c-1");
        assert_eq!(r.added_songs, 1);
    }

    #[test]
    fn id_兜底命中时回写_cloudId_已有一致_cloudId_时不重复写() {
        // 未命中 cloudId：回写
        let st = json!({ "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": [] }] });
        let r = run(&st, json!([{ "type": "add_songs", "cloudId": "c-1", "id": "pl-1", "songs": [] }]));
        assert_eq!(r.new_state["playlists"][0]["cloudId"], "c-1");

        // 已有一致 cloudId：meta 为空，不覆盖
        let st2 = json!({ "playlists": [{ "id": "pl-2", "name": "已有", "songPaths": ["a"], "cloudId": "c-9" }] });
        let r2 = run(&st2, json!([{ "type": "add_songs", "cloudId": "c-9", "songs": [] }]));
        assert_eq!(r2.new_state["playlists"][0]["cloudId"], "c-9");
    }

    #[test]
    fn remove_songs_过滤墓碑路径_songPaths_与_songs_元数据同步清理() {
        let st = json!({ "playlists": [{
            "id": "pl-1", "name": "已有", "songPaths": ["a", "b", "c"], "cloudId": "c-1",
            "songs": [song("a", "A", "x", 1.0), song("b", "B", "x", 1.0), song("c", "C", "x", 1.0)],
        }] });
        let ops = json!([{ "type": "remove_songs", "cloudId": "c-1", "paths": ["a", "c"] }]);

        let r = run(&st, ops);

        assert_eq!(r.removed_songs, 2);
        let pl = &r.new_state["playlists"][0];
        assert_eq!(pl["songPaths"], json!(["b"]));
        let paths: Vec<&str> = pl["songs"].as_array().unwrap().iter().map(|s| s["path"].as_str().unwrap()).collect();
        assert_eq!(paths, vec!["b"]);
    }

    #[test]
    fn update_playlist_meta_只应用_patch_中出现的字段() {
        let st = json!({ "playlists": [{
            "id": "pl-1", "name": "已有", "songPaths": ["a"], "cloudId": "c-1",
            "cloudCoverUrl": "http://old", "sourcePluginId": "p1",
        }] });
        let ops = json!([{
            "type": "update_playlist_meta", "cloudId": "c-1",
            "cloudCoverUrl": "http://new", "sourceUrl": "http://s",
        }]);

        let r = run(&st, ops);

        let pl = &r.new_state["playlists"][0];
        assert_eq!(pl["cloudCoverUrl"], "http://new");
        assert_eq!(pl["sourceUrl"], "http://s");
        assert_eq!(pl["sourcePluginId"], "p1");
        assert_eq!(pl["songPaths"], json!(["a"]));
    }

    #[test]
    fn 混合_ops_顺序应用且相互独立() {
        let st = json!({ "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": ["old"], "cloudId": "c-1" }] });
        let ops = json!([
            { "type": "update_playlist_meta", "cloudId": "c-1", "cloudCoverUrl": "http://cover" },
            { "type": "add_songs", "cloudId": "c-1", "songs": [{ "path": "lx://1" }] },
            { "type": "remove_songs", "cloudId": "c-1", "paths": ["old"] },
            { "type": "create_playlist", "playlist": { "id": "pl-2", "name": "新歌单", "cloudId": "c-2", "songs": [] } },
        ]);

        let r = run(&st, ops);

        assert_eq!(r.merged_playlists, 1);
        assert_eq!(r.created_playlists, 1);
        assert_eq!(r.removed_songs, 1);
        let pl1 = &r.new_state["playlists"][0];
        assert_eq!(pl1["songPaths"], json!(["lx://1"]));
        assert_eq!(pl1["cloudCoverUrl"], "http://cover");
        assert_eq!(r.new_state["playlists"][1]["isCloud"], true);
    }

    #[test]
    fn 改名_lww_旧时间戳不覆盖本地新改名_新时间戳采纳云端() {
        // 云端 renamedAt < 本地 renamedAt：保留本地 name，仅云端新时间戳不生效
        let st = json!({ "playlists": [{
            "id": "pl-1", "name": "本地新名", "songPaths": [], "cloudId": "c-1", "renamedAt": 200,
        }] });
        let ops = json!([{
            "type": "update_playlist_meta", "cloudId": "c-1", "name": "云端旧名", "renamedAt": 100,
        }]);
        let r = run(&st, ops);
        assert_eq!(r.new_state["playlists"][0]["name"], "本地新名");
        assert_eq!(r.new_state["playlists"][0]["renamedAt"], 200);

        // 云端 renamedAt >= 本地：采纳云端 name 与时间戳
        let ops2 = json!([{
            "type": "update_playlist_meta", "cloudId": "c-1", "name": "云端新名", "renamedAt": 300,
        }]);
        let r2 = run(&st, ops2);
        assert_eq!(r2.new_state["playlists"][0]["name"], "云端新名");
        assert_eq!(r2.new_state["playlists"][0]["renamedAt"], 300);

        // 缺省 renamedAt 视为 0：本地已有改名不被覆盖
        let st3 = json!({ "playlists": [{ "id": "pl-1", "name": "本地名", "songPaths": [], "cloudId": "c-1", "renamedAt": 5 }] });
        let ops3 = json!([{ "type": "update_playlist_meta", "cloudId": "c-1", "name": "云端名" }]);
        let r3 = run(&st3, ops3);
        assert_eq!(r3.new_state["playlists"][0]["name"], "本地名");
    }

    #[test]
    fn create_playlist_云端墓碑展开并过滤_pendingDeleted() {
        let st = json!({
            "playlists": [{ "id": "pl-1", "name": "已有", "songPaths": ["local//b.mp3"], "cloudId": "c-1" }],
            "library": [song("local//b.mp3", "Song B", "Artist", 180.0)],
            "pendingDeleted": { "c-1": ["C:/cloud/b.mp3"] },
        });
        let ops = json!([{
            "type": "create_playlist",
            "playlist": {
                "id": "pl-1", "name": "云端歌单", "cloudId": "c-1",
                "songs": [
                    { "path": "C:/cloud/b.mp3", "title": "Song B", "artist": "Artist" },
                    { "path": "C:/cloud/a.mp3", "title": "Song A", "artist": "Artist" },
                ],
                "deletedSongPaths": ["C:/cloud/b.mp3"],
            },
        }]);

        let r = run(&st, ops);

        // 墓碑按曲库匹配展开到本地路径 local//b.mp3，与 pendingDeleted 命中同一路径：
        // 既有 songPaths 中的 b.mp3 被墓碑过滤，可见云歌曲只剩 a
        assert_eq!(r.new_state["playlists"][0]["songPaths"], json!(["C:/cloud/a.mp3"]));
    }

    #[test]
    fn 非法输入返回错误且未知_op_类型被忽略() {
        assert!(apply_sync_ops(&json!(null), &json!([])).is_err());
        assert!(apply_sync_ops(&json!({}), &json!({})).is_err());
        assert!(apply_sync_ops(&json!({ "playlists": "x" }), &json!([])).is_err());

        let st = json!({ "playlists": [] });
        let r = run(&st, json!([
            { "type": "future_op", "x": 1 },
            { "type": "create_playlist", "playlist": { "id": "pl-1", "name": "新歌单", "songs": [] } },
        ]));
        assert_eq!(r.created_playlists, 1);
    }
}

use super::*;

/// 应用 v2 歌单同步 ops（纯函数、幂等、无 IO）。契约见模块文档。
pub fn apply_sync_ops(state: &Value, ops: &Value) -> Result<ApplyResult, CoreError> {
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

    let library: Vec<Value> = state_obj
        .get("library")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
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
        let Some(op_obj) = op.as_object() else {
            continue;
        };
        let Some(op_type) = op_obj.get("type").and_then(Value::as_str) else {
            continue;
        };
        match op_type {
            "create_playlist" => {
                let Some(cloud_pl) = op_obj.get("playlist").and_then(Value::as_object) else {
                    continue;
                };
                if cloud_pl.is_empty() {
                    continue;
                }
                let cloud_pl = Value::Object(cloud_pl.clone());
                let cloud_id = non_empty_str(&cloud_pl, "cloudId")
                    .unwrap_or("")
                    .to_string();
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
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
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
                    if cloud_pl
                        .get("sourceRaw")
                        .map(|v| v.is_object())
                        .unwrap_or(false)
                    {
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
                    let n = merge_into_existing(
                        &mut playlists[idx],
                        local_songs.clone(),
                        &path_remap,
                        &expanded_deleted,
                        &meta,
                    );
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
                let eff_cloud_id = non_empty_str(&playlists[idx], "cloudId")
                    .map(str::to_string)
                    .unwrap_or(cloud_id);
                let empty = HashSet::new();
                let kept_set = kept.get(&eff_cloud_id).unwrap_or(&empty);
                let pending_set = pending.get(&eff_cloud_id).unwrap_or(&empty);
                let mut local_songs = Vec::new();
                for raw in op
                    .get("songs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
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
                let net_added = merge_into_existing(
                    &mut playlists[idx],
                    local_songs,
                    &empty_remap,
                    &empty_tomb,
                    &meta,
                );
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
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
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
                let net_removed = merge_into_existing(
                    &mut playlists[idx],
                    Vec::new(),
                    &empty_remap,
                    &tombstones,
                    &meta,
                );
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
                merge_into_existing(
                    &mut playlists[idx],
                    Vec::new(),
                    &HashMap::new(),
                    &HashSet::new(),
                    &meta,
                );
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

pub(super) trait NonEmptyStr {
    fn non_empty(&self) -> Option<&str>;
}

impl NonEmptyStr for String {
    fn non_empty(&self) -> Option<&str> {
        if self.is_empty() {
            None
        } else {
            Some(self)
        }
    }
}

#[cfg(test)]
#[path = "playlist_sync_ops_tests.rs"]
pub(super) mod tests;

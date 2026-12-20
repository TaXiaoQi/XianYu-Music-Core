use crate::error::CoreError;
// music/library.rs - 音乐库管理

use super::scanner::ScanOptions;
use super::scanner::{
    scan_folder_recursive, scan_single_directory_internal, serialize_string_list,
};
use super::types::{AlbumCatalogItem, ArtistCatalogItem, FolderNode, LibraryFolder, LibrarySong};
use super::utils::{
    clamp_i64_to_u32, descendant_prefixes, i64_to_u64_opt, i64_to_u8_opt, normalize_path,
};
use rusqlite::Connection;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use unicode_normalization::UnicodeNormalization;

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(rename_all = "snake_case")]
pub enum LibrarySongSortMode {
    // LibrarySongSortMode
    Title,
    Artist,
    AddedAt,
    AddedAtAsc,
    FileModifiedAt,
    FileModifiedAtAsc,
}

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(rename_all = "snake_case")]
pub enum FolderSongSortMode {
    // FolderSongSortMode
    Title,
    Name,
    Artist,
    AddedAt,
    AddedAtAsc,
    TrackNumber,
}

#[derive(Debug)]
struct FolderViewSongRow {
    path: String,
    title: String,
    artist: String,
    album: String,
    album_artist: String,
    artist_names: Vec<String>,
    effective_artist_names: Vec<String>,
    added_at: Option<u64>,
    track_number: Option<String>,
    disc_number: Option<String>,
}

pub fn deserialize_string_list(raw: Option<String>) -> Vec<String> {
    raw.and_then(|value| serde_json::from_str::<Vec<String>>(&value).ok())
        .unwrap_or_default()
}

fn is_descendant_path(song_path: &str, folder_path: &str) -> bool {
    song_path == folder_path
        || song_path.starts_with(&format!("{folder_path}\\"))
        || song_path.starts_with(&format!("{folder_path}/"))
}

fn remove_library_folder_from_conn(
    conn: &mut rusqlite::Connection,
    folder_path: &str,
) -> Result<Vec<String>, CoreError> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM library_folders WHERE path = ?1", [folder_path])
        .map_err(|e| e.to_string())?;

    let remaining_roots = {
        let mut stmt = tx
            .prepare("SELECT path FROM library_folders")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect::<Vec<_>>();
        rows
    };

    let (prefix_forward, prefix_back) = descendant_prefixes(folder_path);
    let candidate_paths = {
        let mut stmt = tx
            .prepare(
                "SELECT path
                 FROM songs
                 WHERE path = ?1 
                    OR substr(path, 1, length(?2)) = ?2 
                    OR substr(path, 1, length(?3)) = ?3",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(
                rusqlite::params![folder_path, prefix_forward, prefix_back],
                |row| row.get::<_, String>(0),
            )
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect::<Vec<_>>();
        rows
    };

    let deleted_paths = candidate_paths
        .into_iter()
        .filter(|path| {
            !remaining_roots
                .iter()
                .any(|root| is_descendant_path(path, root))
        })
        .collect::<Vec<_>>();

    {
        let mut delete_stmt = tx
            .prepare("DELETE FROM songs WHERE path = ?1")
            .map_err(|e| e.to_string())?;
        for path in &deleted_paths {
            delete_stmt
                .execute([path])
                .map_err(|e| format!("delete failed for '{}': {}", path, e))?;
        }
    }

    tx.execute(
        "DELETE FROM artists
         WHERE id NOT IN (SELECT DISTINCT artist_id FROM song_artists)",
        [],
    )
    .ok();

    tx.commit().map_err(|e| e.to_string())?;
    Ok(deleted_paths)
}

fn normalize_for_compare(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_string()
}

fn is_direct_child_path(parent_path: &str, child_path: &str) -> bool {
    let normalized_parent = normalize_for_compare(parent_path);
    let normalized_child = child_path.replace('\\', "/");

    match normalized_child.rfind('/') {
        Some(index) => normalized_child[..index] == normalized_parent,
        None => false,
    }
}

fn file_name_from_path(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn song_title_label(title: &str, path: &str) -> String {
    if title.trim().is_empty() {
        file_name_from_path(path)
    } else {
        title.to_string()
    }
}

fn preferred_artist_search_names(row: &FolderViewSongRow) -> Vec<String> {
    if !row.effective_artist_names.is_empty() {
        return row.effective_artist_names.clone();
    }

    if !row.artist_names.is_empty() {
        return row.artist_names.clone();
    }

    vec![row.artist.clone()]
}

fn folder_song_matches_query(row: &FolderViewSongRow, query: &str) -> bool {
    let lowered_query = query.trim().to_lowercase();
    if lowered_query.is_empty() {
        return true;
    }

    file_name_from_path(&row.path)
        .to_lowercase()
        .contains(&lowered_query)
        || row.title.to_lowercase().contains(&lowered_query)
        || row.artist.to_lowercase().contains(&lowered_query)
        || row.album.to_lowercase().contains(&lowered_query)
        || row.album_artist.to_lowercase().contains(&lowered_query)
        || preferred_artist_search_names(row)
            .iter()
            .any(|name| name.to_lowercase().contains(&lowered_query))
}

/// 旧版本把 GBK 标签按 Latin-1 误读后写进了库表（如「ºÚÅÂ²»ÅÂºÚ」），
/// 读取展示侧统一修复。非破坏性：不改库内容；扫描 diff（scanner/diff.rs）
/// 刻意不做此修复，让新旧值差异在下次扫描时用正确解析值回写自愈。
fn repair_stored_tag_text(value: String) -> String {
    crate::music::tags::repair_latin1_mojibake(&value).into_owned()
}

fn repair_stored_tag_list(values: Vec<String>) -> Vec<String> {
    values.into_iter().map(repair_stored_tag_text).collect()
}

/// 一次性数据修复（由 run_migrations 在启动时调用）：旧版本把 GBK 标签按
/// Latin-1 误读后写进了 songs / artists / playback_session 表。对文本列做
/// 确定性修复，仅更新发生变化的行。幂等：修复值是真·Unicode，重复执行
/// 不再变动。
pub fn repair_gbk_tag_mojibake(conn: &Connection) -> Result<(), CoreError> {
    // songs 表：展示字段 + 分组键 + 两个 JSON 名单列
    let mut stmt = conn
		.prepare(
			"SELECT id, title, artist, album, album_artist, album_key, artist_names, effective_artist_names FROM songs",
		)
		.map_err(|e| format!("repair_gbk_tag_mojibake songs select: {}", e))?;
    let mut songs: Vec<(i64, String, String, String, String, String, String, String)> = Vec::new();
    let song_rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                row.get::<_, Option<String>>(5)?.unwrap_or_default(),
                row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                row.get::<_, Option<String>>(7)?.unwrap_or_default(),
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in song_rows {
        songs.push(row.map_err(|e| e.to_string())?);
    }
    drop(stmt);

    {
        let mut update = conn
			.prepare(
				"UPDATE songs SET title = ?1, artist = ?2, album = ?3, album_artist = ?4, album_key = ?5, artist_names = ?6, effective_artist_names = ?7 WHERE id = ?8",
			)
			.map_err(|e| e.to_string())?;
        for (
            id,
            title,
            artist,
            album,
            album_artist,
            album_key,
            artist_names,
            effective_artist_names,
        ) in songs
        {
            let new_title = repair_stored_tag_text(title.clone());
            let new_artist = repair_stored_tag_text(artist.clone());
            let new_album = repair_stored_tag_text(album.clone());
            let new_album_artist = repair_stored_tag_text(album_artist.clone());
            let new_album_key = repair_stored_tag_text(album_key.clone());
            // 名单列序列化失败时保留原值，避免损坏数据
            let heal_names = |raw: &String| -> String {
                serialize_string_list(&repair_stored_tag_list(deserialize_string_list(Some(
                    raw.clone(),
                ))))
                .unwrap_or_else(|_| raw.clone())
            };
            let new_artist_names = heal_names(&artist_names);
            let new_effective_artist_names = heal_names(&effective_artist_names);
            if new_title != title
                || new_artist != artist
                || new_album != album
                || new_album_artist != album_artist
                || new_album_key != album_key
                || new_artist_names != artist_names
                || new_effective_artist_names != effective_artist_names
            {
                update
                    .execute(rusqlite::params![
                        new_title,
                        new_artist,
                        new_album,
                        new_album_artist,
                        new_album_key,
                        new_artist_names,
                        new_effective_artist_names,
                        id
                    ])
                    .map_err(|e| format!("repair_gbk_tag_mojibake songs update: {}", e))?;
            }
        }
    }

    // artists 表：歌手目录名（歌手详情页按 name 精确回查，必须与展示值一致）
    let mut stmt = conn
        .prepare("SELECT id, name FROM artists")
        .map_err(|e| e.to_string())?;
    let mut artists: Vec<(i64, String)> = Vec::new();
    let artist_rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in artist_rows {
        artists.push(row.map_err(|e| e.to_string())?);
    }
    drop(stmt);

    {
        let mut update = conn
            .prepare("UPDATE artists SET name = ?1 WHERE id = ?2")
            .map_err(|e| e.to_string())?;
        for (id, name) in artists {
            let new_name = repair_stored_tag_text(name.clone());
            if new_name != name {
                update
                    .execute(rusqlite::params![new_name, id])
                    .map_err(|e| format!("repair_gbk_tag_mojibake artists update: {}", e))?;
            }
        }
    }

    // playback_session 表：持久化播放队列里排队时快照的 title/artist/album
    let session_data: Option<String> = conn
        .query_row(
            "SELECT data FROM playback_session WHERE id = 1",
            [],
            |row| row.get::<_, Option<String>>(0),
        )
        .unwrap_or(None);
    if let Some(data) = session_data {
        if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&data) {
            let mut changed = false;
            if let Some(meta_map) = value
                .get_mut("queueSongMeta")
                .and_then(|v| v.as_object_mut())
            {
                for (_path, meta) in meta_map.iter_mut() {
                    let is_object = matches!(meta, serde_json::Value::Object(_));
                    if !is_object {
                        continue;
                    }
                    let meta_obj = meta.as_object_mut().expect("checked above");
                    for field in ["title", "artist", "album"] {
                        let is_string =
                            matches!(meta_obj.get(field), Some(serde_json::Value::String(_)));
                        if !is_string {
                            continue;
                        }
                        let text = match meta_obj.get(field) {
                            Some(serde_json::Value::String(text)) => text.clone(),
                            _ => continue,
                        };
                        let repaired =
                            crate::music::tags::repair_latin1_mojibake(&text).into_owned();
                        if repaired != text {
                            meta_obj.insert(field.to_string(), serde_json::Value::String(repaired));
                            changed = true;
                        }
                    }
                }
            }
            if changed {
                let updated = serde_json::to_string(&value)
                    .map_err(|e| format!("repair_gbk_tag_mojibake session serialize: {}", e))?;
                conn.execute(
                    "UPDATE playback_session SET data = ?1 WHERE id = 1",
                    rusqlite::params![updated],
                )
                .map_err(|e| format!("repair_gbk_tag_mojibake session update: {}", e))?;
            }
        }
    }

    Ok(())
}

/// 从 rusqlite::Row 解析 LibrarySong（共享行解析逻辑）
fn parse_song_from_row(row: &rusqlite::Row) -> rusqlite::Result<LibrarySong> {
    let path: String = row.get(1)?;
    let duration = clamp_i64_to_u32(row.get::<_, Option<i64>>(11)?.unwrap_or(0));
    let cover_thumb_path = row.get::<_, Option<String>>(12)?;
    let bitrate = clamp_i64_to_u32(row.get::<_, Option<i64>>(13)?.unwrap_or(0));
    let sample_rate = clamp_i64_to_u32(row.get::<_, Option<i64>>(14)?.unwrap_or(0));
    let bit_depth = i64_to_u8_opt(row.get::<_, Option<i64>>(15)?);
    let track_number = row.get::<_, Option<String>>(20)?;
    let disc_number = row.get::<_, Option<String>>(21)?;
    let added_at_i64 = row.get::<_, Option<i64>>(22)?;
    let file_modified_at_i64 = row.get::<_, Option<i64>>(23)?;
    let artist_names =
        repair_stored_tag_list(deserialize_string_list(row.get::<_, Option<String>>(4)?));
    let effective_artist_names =
        repair_stored_tag_list(deserialize_string_list(row.get::<_, Option<String>>(5)?));

    let name = std::path::Path::new(&path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.clone());

    Ok(LibrarySong {
        id: row.get(0)?,
        name,
        path,
        title: repair_stored_tag_text(row.get::<_, Option<String>>(2)?.unwrap_or_default()),
        artist: repair_stored_tag_text(row.get::<_, Option<String>>(3)?.unwrap_or_default()),
        artist_names,
        effective_artist_names,
        album: repair_stored_tag_text(row.get::<_, Option<String>>(6)?.unwrap_or_default()),
        album_artist: repair_stored_tag_text(row.get::<_, Option<String>>(7)?.unwrap_or_default()),
        album_key: repair_stored_tag_text(row.get::<_, Option<String>>(8)?.unwrap_or_default()),
        is_various_artists_album: row.get::<_, Option<i64>>(9)?.unwrap_or(0) != 0,
        collapse_artist_credits: row.get::<_, Option<i64>>(10)?.unwrap_or(0) != 0,
        duration,
        cover_thumb_path,
        bitrate,
        sample_rate,
        bit_depth,
        format: row.get::<_, Option<String>>(16)?.unwrap_or_default(),
        track_number,
        disc_number,
        added_at: i64_to_u64_opt(added_at_i64),
        file_modified_at: i64_to_u64_opt(file_modified_at_i64),
        cue_source_path: row.get::<_, Option<String>>(24)?,
        cue_start_offset: row.get::<_, Option<i64>>(25)?.map(|v| v as u32),
        cue_end_offset: row.get::<_, Option<i64>>(26)?.map(|v| v as u32),
        source_type: row
            .get::<_, Option<String>>(27)?
            .unwrap_or_else(|| "local".to_string()),
        remote_source_id: row.get::<_, Option<String>>(28)?,
        comment: row.get::<_, Option<String>>(29)?,
    })
}

/// 所有歌曲字段的 SELECT 子句（与 parse_song_from_row 的列顺序一一对应）
const SONG_SELECT_COLUMNS: &str = "id, path, title, artist, artist_names, effective_artist_names, album, album_artist, album_key, is_various_artists_album, collapse_artist_credits, duration, cover_thumb_path, bitrate, sample_rate, bit_depth, format, container, codec, file_size, track_number, disc_number, added_at, file_modified_at, cue_source_path, cue_start_offset, cue_end_offset, source_type, remote_source_id, comment";

fn load_cached_songs(conn: &Connection) -> Result<Vec<LibrarySong>, CoreError> {
    let sql = format!(
        "SELECT {} FROM songs WHERE COALESCE(scan_excluded, 0) = 0 AND COALESCE(excluded_by_user, 0) = 0",
        SONG_SELECT_COLUMNS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map([], parse_song_from_row)
        .map_err(|e| e.to_string())?;

    let mut songs: Vec<LibrarySong> = rows.filter_map(|row| row.ok()).collect();
    songs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(songs)
}

/// 按路径批量查询歌曲（用于前端按需 invoke，减少 canonicalSongs 内存依赖）
fn load_cached_songs_by_paths(
    conn: &Connection,
    paths: &[String],
) -> Result<Vec<LibrarySong>, CoreError> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders: Vec<&str> = paths.iter().map(|_| "?").collect();
    let sql = format!(
        "SELECT {} FROM songs WHERE path IN ({})",
        SONG_SELECT_COLUMNS,
        placeholders.join(", ")
    );
    let params: Vec<&dyn rusqlite::ToSql> =
        paths.iter().map(|p| p as &dyn rusqlite::ToSql).collect();
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params.as_slice(), parse_song_from_row)
        .map_err(|e| e.to_string())?;
    let songs: Vec<LibrarySong> = rows.filter_map(|row| row.ok()).collect();
    Ok(songs)
}

/// 搜索归一化（对齐 BakaMusic search-matcher）：NFKC 全角→半角、转小写、
/// NFKD 去变音符（é→e）、繁转简（周杰倫↔周杰伦 双向兼容）。
fn normalize_search_value(s: &str) -> String {
    let nfkc: String = s.chars().nfkc().collect();
    let no_accent: String = nfkc
        .to_lowercase()
        .chars()
        .nfkd()
        .filter(|c| !('\u{0300}'..='\u{036f}').contains(c))
        .collect();
    fast2s::convert(&no_accent)
}

/// 离散搜索：旧实现整串 `LIKE %query%`，要求连续子串全对上，「周杰伦 晴天」
/// 这种跨歌手/歌名字段的词组搜不到。改为分词 AND 匹配：
/// - 查询按空格拆词，每个词命中任一归一化字段即算（跨字段、顺序无关）
/// - 词也可命中字段去空格后的串（「tinyme」命中「Tiny Me」）
/// - 整串连写命中的歌排前面（强匹配），散词全中的排后面
fn search_cached_songs(
    conn: &Connection,
    query: &str,
    limit: usize,
) -> Result<Vec<LibrarySong>, CoreError> {
    let normalized_query = normalize_search_value(query);
    let tokens: Vec<&str> = normalized_query.split_whitespace().collect();
    if tokens.is_empty() {
        return Ok(Vec::new());
    }
    let whole = normalized_query.replace(' ', "");

    // 被搜字段组：title/artist/album/album_artist/path + 冗余歌手名列，全部归一化
    let haystacks = |song: &LibrarySong| -> Vec<String> {
        let mut v = vec![
            normalize_search_value(&song.title),
            normalize_search_value(&song.artist),
            normalize_search_value(&song.album),
            normalize_search_value(&song.album_artist),
            normalize_search_value(&song.path),
        ];
        for name in song.artist_names.iter().chain(&song.effective_artist_names) {
            v.push(normalize_search_value(name));
        }
        v
    };
    let contains = |hs: &[String], needle: &str| -> bool {
        needle.is_empty()
            || hs
                .iter()
                .any(|v| v.contains(needle) || v.replace(' ', "").contains(needle))
    };

    let sql = format!(
        "SELECT {} FROM songs WHERE COALESCE(scan_excluded, 0) = 0 AND COALESCE(excluded_by_user, 0) = 0",
        SONG_SELECT_COLUMNS
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], parse_song_from_row)
        .map_err(|e| e.to_string())?;

    let mut strong: Vec<LibrarySong> = Vec::new();
    let mut weak: Vec<LibrarySong> = Vec::new();
    for row in rows.filter_map(|row| row.ok()) {
        let song = row;
        let hs = haystacks(&song);
        if !tokens.iter().all(|t| contains(&hs, t)) {
            continue;
        }
        if contains(&hs, &whole) {
            strong.push(song);
        } else {
            weak.push(song);
        }
        if strong.len() + weak.len() >= limit {
            break;
        }
    }
    strong.append(&mut weak);
    Ok(strong)
}

#[path = "library_catalog.rs"]
mod catalog;
use catalog::*;
pub use catalog::*;

#[path = "library_folder_view.rs"]
mod folder_view;
use folder_view::*;
pub use folder_view::*;

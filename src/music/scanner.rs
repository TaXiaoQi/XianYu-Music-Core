use super::tags::extract_text_metadata;
use crate::error::CoreError;
use crate::music::types::Song;
use regex::Regex;
use std::collections::HashSet;
use std::sync::OnceLock;

#[path = "scanner/diff.rs"]
mod diff;
#[path = "scanner/orchestrator.rs"]
mod orchestrator;
#[path = "scanner/parser.rs"]
mod parser;
#[path = "scanner/progress.rs"]
mod progress;
#[path = "scanner/repository.rs"]
mod repository;

pub use orchestrator::AvatarSaver;
pub use orchestrator::{
    group_songs_as_generated_folders, parse_audio_files, parse_music_folder, scan_folder_recursive,
    scan_single_directory_internal,
};
pub use parser::{parse_song_from_fd, parse_song_from_file, parse_song_from_file_with_name};
pub use progress::ScanProgressSink;
pub use repository::apply_scan_changes;

/// 在音乐库中递归查找某个文件夹下的第一首歌曲路径（按路径字典序）。
pub fn find_first_song_in_folder(conn: &rusqlite::Connection, folder_path: &str) -> Option<String> {
    orchestrator::find_first_song_recursive(std::path::Path::new(folder_path), conn)
}

pub(super) const VARIOUS_ARTISTS: &str = "Various Artists";
pub(super) const VARIOUS_ARTISTS_THRESHOLD: usize = 5;
pub(super) const PROGRESS_EMIT_INTERVAL_MS: u64 = 200;

/// Android SAF：Android 侧用 Documents 枚举目录并把每个音频文件打开为 fd，
/// 逐个解析成 Song 后在此做增量入库（按 folder_key 前缀）。复用 diff/repository，
/// 使"新增/变更/删除"与桌面路径扫描保持同样的库内一致性。
///
/// `enumerated_paths`：本轮 Documents 枚举到的全部音频 path_key 全集（含解析
/// 失败但真实存在的文件）。它是文件存在性的可靠信号（DocumentsContract 树
/// 即文件系统清单）：库内该目录下、不在全集中的 content:// 记录 = 文件已被
/// 用户删除，从库中移除——此前 SAF 重扫永不删除，文件删掉后死条目永远留在
/// 库里被收藏/「听过最多」引用（2026-12-05 用户反馈根因）。None = 不对账
///（沿用旧口径）。仅对 content:// 记录生效：::track CUE 分轨由路径扫描管理，
/// 不在对账范围
pub fn commit_saf_scan_songs(
    conn: &mut rusqlite::Connection,
    folder_key: &str,
    songs: Vec<Song>,
    options: &ScanOptions,
    enumerated_paths: Option<Vec<String>>,
) -> Result<(), CoreError> {
    let snapshot = diff::load_db_snapshot_for_folder(conn, folder_key)?;

    let mut to_add = Vec::new();
    let mut to_update = Vec::new();
    let mut to_include = Vec::new();
    let mut to_exclude = Vec::new();
    for song in songs {
        let duration_ok = options.minimum_duration_seconds == 0
            || song.duration == 0
            || song.duration >= options.minimum_duration_seconds;
        let size_ok = options.minimum_file_size_bytes == 0
            || song.file_size >= options.minimum_file_size_bytes;
        let path = song.path.clone();
        match snapshot.get(&path) {
            Some(db) => {
                let changed = db.file_modified_at != song.file_modified_at.map(|v| v as i64)
                    || db.file_size != song.file_size as i64;
                if changed {
                    to_update.push(song);
                }
            }
            None => to_add.push(song),
        }
        if duration_ok && size_ok {
            to_include.push(path);
        } else {
            to_exclude.push(path);
        }
    }

    // 删除对账：本轮枚举全集之外的 content:// 记录即已删除文件。解析失败但
    // 仍在全集内的文件保留（防一次解析异常把歌删光），与路径扫描的 ENOENT
    // 确认口径对齐（diff.rs is_confirmed_missing_on_disk）
    let mut to_delete: Vec<String> = Vec::new();
    if let Some(paths) = enumerated_paths.as_ref() {
        let enumerated: std::collections::HashSet<&str> =
            paths.iter().map(|p| p.as_str()).collect();
        to_delete.extend(
            snapshot
                .keys()
                .filter(|path| {
                    path.starts_with("content://")
                        && !path.contains("::track")
                        && !enumerated.contains(path.as_str())
                })
                .cloned(),
        );
    }

    repository::apply_scan_changes(conn, &to_add, &to_update, &to_delete, None)?;
    repository::mark_scan_exclusions(conn, &to_include, &to_exclude)
}
pub(super) const DB_PROGRESS_BATCH: usize = 100;

pub(super) const UNKNOWN_ARTIST: &str = "未知歌手";
pub(super) const UNKNOWN_ALBUM: &str = "未知专辑";

#[derive(Clone, Debug, Default)]
pub struct ScanOptions {
    pub minimum_duration_seconds: u32,
    /// 单文件体积门槛（字节），0 表示不按体积过滤。
    pub minimum_file_size_bytes: u64,
    /// 允许入库的扩展名白名单（小写，无点）。None 表示不限制（沿用全部受支持格式）。
    pub allowed_extensions: Option<Vec<String>>,
}

impl ScanOptions {
    // ScanOptions
    pub fn from_minimum_duration_seconds(value: Option<u32>) -> Self {
        Self {
            minimum_duration_seconds: value.unwrap_or(0),
            minimum_file_size_bytes: 0,
            allowed_extensions: None,
        }
    }

    /// 追加单文件体积门槛；不给就按 0（不过滤）处理。
    pub fn with_minimum_file_size_bytes(mut self, value: Option<u64>) -> Self {
        self.minimum_file_size_bytes = value.unwrap_or(0);
        self
    }

    /// 同时指定最小时长与扩展名白名单。
    /// `allowed` 中的扩展名会转为小写去点；空 Vec 视为不限制（None 语义）。
    pub fn new(minimum_duration_seconds: Option<u32>, allowed: Option<Vec<String>>) -> Self {
        let allowed_extensions = allowed.and_then(|list| {
            let normalized: Vec<String> = list
                .into_iter()
                .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|e| !e.is_empty())
                .collect();
            if normalized.is_empty() {
                None
            } else {
                Some(normalized)
            }
        });
        Self {
            minimum_duration_seconds: minimum_duration_seconds.unwrap_or(0),
            minimum_file_size_bytes: 0,
            allowed_extensions,
        }
    }

    /// 判断某扩展名是否允许入库：先看是否受支持，再看白名单（若有）。
    pub fn is_ext_allowed(&self, ext: &str) -> bool {
        if !super::utils::is_supported_library_extension(ext) {
            return false;
        }
        match &self.allowed_extensions {
            Some(list) => list.iter().any(|e| e == ext),
            None => true,
        }
    }
}

pub(super) use super::utils::{clamp_i64_to_u32, i64_to_bool, i64_to_u64_opt, i64_to_u8_opt};

pub(super) fn u64_to_i64_saturated(v: u64) -> i64 {
    if v > i64::MAX as u64 {
        i64::MAX
    } else {
        v as i64
    }
}

pub(super) fn u64_opt_to_i64_saturated(v: Option<u64>) -> Option<i64> {
    v.map(u64_to_i64_saturated)
}

pub(super) fn deserialize_string_list(raw: Option<String>) -> Vec<String> {
    raw.and_then(|value| serde_json::from_str::<Vec<String>>(&value).ok())
        .unwrap_or_default()
}

pub(super) fn serialize_string_list(values: &[String]) -> Result<String, CoreError> {
    serde_json::to_string(values)
        .map_err(|error| error.to_string())
        .map_err(CoreError::from)
}

pub(super) fn is_missing_text(value: &str, placeholder: &str) -> bool {
    let trimmed = value.trim();
    trimmed.is_empty() || trimmed == placeholder
}

fn pick_tag_value(current: &str, candidate: Option<&str>, placeholder: &str) -> Option<String> {
    if !is_missing_text(current, placeholder) {
        return None;
    }

    candidate
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn pick_optional_tag_value(current: &str, candidate: Option<&str>) -> Option<String> {
    if !current.trim().is_empty() {
        return None;
    }

    candidate
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn artist_split_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r"(?i)[;,&/、]|feat\.|\s+with\s+").expect("artist split regex"))
}

pub fn split_artist_names(artist: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();

    for part in artist_split_regex().split(artist) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }

        let dedupe_key = trimmed.to_lowercase();
        if seen.insert(dedupe_key) {
            result.push(trimmed.to_string());
        }
    }

    if result.is_empty() && !artist.trim().is_empty() {
        result.push(artist.trim().to_string());
    }

    result
}

pub(super) fn primary_artist_name(song: &Song) -> String {
    song.artist_names
        .first()
        .cloned()
        .unwrap_or_else(|| song.artist.clone())
}

pub fn get_song_single_valid_artist(song: &Song) -> Option<String> {
    let names = if song.artist_names.is_empty() {
        vec![UNKNOWN_ARTIST.to_string()]
    } else {
        song.artist_names.clone()
    };

    if names.len() != 1 {
        return None;
    }

    let artist_name = names[0].trim();
    if artist_name.is_empty()
        || artist_name.eq_ignore_ascii_case(UNKNOWN_ARTIST)
        || artist_name.eq_ignore_ascii_case("Unknown Artist")
        || artist_name.eq_ignore_ascii_case("Unknown")
        || artist_name.eq_ignore_ascii_case(VARIOUS_ARTISTS)
    {
        return None;
    }

    Some(artist_name.to_string())
}

pub(super) fn normalize_album_key_part(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        fallback.to_ascii_lowercase()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

pub(super) fn build_album_key(album: &str, album_artist: &str) -> String {
    format!(
        "{}::{}",
        normalize_album_key_part(album, UNKNOWN_ALBUM),
        normalize_album_key_part(album_artist, VARIOUS_ARTISTS)
    )
}

pub(super) fn fill_text_fields_from_tags(
    tagged_file: &impl lofty::file::TaggedFileExt,
    artist: &mut String,
    album: &mut String,
    title: &mut String,
    album_artist: &mut String,
) {
    let metadata = extract_text_metadata(tagged_file);

    if let Some(value) = pick_tag_value(artist, metadata.artist.as_deref(), UNKNOWN_ARTIST) {
        *artist = value;
    }

    if let Some(value) = pick_tag_value(album, metadata.album.as_deref(), UNKNOWN_ALBUM) {
        *album = value;
    }

    if let Some(value) = pick_optional_tag_value(title, metadata.title.as_deref()) {
        *title = value;
    }

    if let Some(value) = pick_optional_tag_value(album_artist, metadata.album_artist.as_deref()) {
        *album_artist = value;
    }
}

/// 由数据库路径推导封面缓存目录（`{db_dir}/cover_cache/covers`）。
///
/// 与前端 `coverCacheRootProvider`（`{appDataDir}/cover_cache`）保持同构，
/// 供常规扫描在扫描期同步提取缩略图回写 `cover_thumb_path`，避免列表滚动时
/// 前端逐行懒提取（FFI + 解码 + 写盘）造成卡顿。
pub fn derive_cover_cache_dir(db_path: &str) -> Option<std::path::PathBuf> {
    let db = std::path::Path::new(db_path);
    let cache_root = db.parent()?.join("cover_cache");
    Some(crate::music::covers::get_cover_cache_dir(&cache_root))
}

#[cfg(test)]
#[path = "scanner_tests.rs"]
mod tests;

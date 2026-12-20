use super::*;

pub(super) fn parse_track_or_disc_number(val: &Option<String>) -> Option<i32> {
    val.as_ref().and_then(|s| {
        let digits: String = s
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        digits.parse::<i32>().ok()
    })
}

pub fn get_library_song_paths_for_folder_view(
    conn: &Connection,
    folder_path: String,
    query: Option<String>,
    sort_mode: FolderSongSortMode,
) -> Result<Vec<String>, CoreError> {
    let normalized_folder = normalize_path(&folder_path);
    let (prefix_forward, prefix_back) = descendant_prefixes(&normalized_folder);
    let mut stmt = conn
        .prepare(
            "SELECT path, title, artist, artist_names, effective_artist_names, album, album_artist, added_at, track_number, disc_number
             FROM songs
             WHERE COALESCE(scan_excluded, 0) = 0 AND COALESCE(excluded_by_user, 0) = 0
               AND (path = ?1
                OR substr(path, 1, length(?2)) = ?2
                OR substr(path, 1, length(?3)) = ?3)",
        )
        .map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map(
            rusqlite::params![normalized_folder, prefix_forward, prefix_back],
            |row| {
                Ok(FolderViewSongRow {
                    path: row.get::<_, String>(0)?,
                    title: repair_stored_tag_text(
                        row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    ),
                    artist: repair_stored_tag_text(
                        row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    ),
                    artist_names: repair_stored_tag_list(deserialize_string_list(
                        row.get::<_, Option<String>>(3)?,
                    )),
                    effective_artist_names: repair_stored_tag_list(deserialize_string_list(
                        row.get::<_, Option<String>>(4)?,
                    )),
                    album: repair_stored_tag_text(
                        row.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    ),
                    album_artist: repair_stored_tag_text(
                        row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                    ),
                    added_at: i64_to_u64_opt(row.get::<_, Option<i64>>(7)?),
                    track_number: row.get::<_, Option<String>>(8)?,
                    disc_number: row.get::<_, Option<String>>(9)?,
                })
            },
        )
        .map_err(|e| e.to_string())?;

    let lowered_query = query.map(|value| value.trim().to_lowercase());
    let mut song_rows: Vec<FolderViewSongRow> = rows
        .filter_map(Result::ok)
        .filter(|row| is_direct_child_path(&normalized_folder, &row.path))
        .filter(|row| {
            lowered_query
                .as_deref()
                .map(|value| folder_song_matches_query(row, value))
                .unwrap_or(true)
        })
        .collect();

    song_rows.sort_by(|left, right| match sort_mode {
        FolderSongSortMode::Title => song_title_label(&left.title, &left.path)
            .to_lowercase()
            .cmp(&song_title_label(&right.title, &right.path).to_lowercase()),
        FolderSongSortMode::Name => file_name_from_path(&left.path)
            .to_lowercase()
            .cmp(&file_name_from_path(&right.path).to_lowercase()),
        FolderSongSortMode::Artist => left
            .artist
            .to_lowercase()
            .cmp(&right.artist.to_lowercase())
            .then_with(|| {
                song_title_label(&left.title, &left.path)
                    .to_lowercase()
                    .cmp(&song_title_label(&right.title, &right.path).to_lowercase())
            }),
        FolderSongSortMode::AddedAt => right
            .added_at
            .unwrap_or_default()
            .cmp(&left.added_at.unwrap_or_default())
            .then_with(|| {
                song_title_label(&left.title, &left.path)
                    .to_lowercase()
                    .cmp(&song_title_label(&right.title, &right.path).to_lowercase())
            }),
        FolderSongSortMode::AddedAtAsc => left
            .added_at
            .unwrap_or_default()
            .cmp(&right.added_at.unwrap_or_default())
            .then_with(|| {
                song_title_label(&left.title, &left.path)
                    .to_lowercase()
                    .cmp(&song_title_label(&right.title, &right.path).to_lowercase())
            }),
        FolderSongSortMode::TrackNumber => {
            let left_disc = parse_track_or_disc_number(&left.disc_number);
            let right_disc = parse_track_or_disc_number(&right.disc_number);

            let disc_cmp = match (left_disc, right_disc) {
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (Some(_), None) => std::cmp::Ordering::Less,
                (Some(l), Some(r)) => l.cmp(&r),
                (None, None) => std::cmp::Ordering::Equal,
            };
            disc_cmp
                .then_with(|| {
                    let left_track = parse_track_or_disc_number(&left.track_number);
                    let right_track = parse_track_or_disc_number(&right.track_number);
                    match (left_track, right_track) {
                        (None, Some(_)) => std::cmp::Ordering::Greater,
                        (Some(_), None) => std::cmp::Ordering::Less,
                        (Some(l), Some(r)) => l.cmp(&r),
                        (None, None) => std::cmp::Ordering::Equal,
                    }
                })
                .then_with(|| {
                    song_title_label(&left.title, &left.path)
                        .to_lowercase()
                        .cmp(&song_title_label(&right.title, &right.path).to_lowercase())
                })
                .then_with(|| left.path.cmp(&right.path))
        }
    });

    Ok(song_rows.into_iter().map(|row| row.path).collect())
}

/// 扫描所有音乐库文件夹，返回全部歌曲。
///
/// 传入 `Arc<Mutex<Connection>>` 以便扫描内部跨 await 共享连接。
pub fn scan_library(
    db_conn: Arc<Mutex<Connection>>,
    minimum_duration_seconds: Option<u32>,
    minimum_file_size_bytes: Option<u64>,
    cover_cache_dir: Option<PathBuf>,
) -> Result<Vec<LibrarySong>, CoreError> {
    let options = ScanOptions::from_minimum_duration_seconds(minimum_duration_seconds)
        .with_minimum_file_size_bytes(minimum_file_size_bytes);

    let folder_paths: Vec<String> = {
        let conn = db_conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT path FROM library_folders")
            .map_err(|e| e.to_string())?;
        let rows: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();
        dedupe_library_roots(rows)
    };

    let folder_total = folder_paths.len();
    for (index, folder) in folder_paths.into_iter().enumerate() {
        let _ = scan_single_directory_internal(
            folder,
            db_conn.clone(),
            None,
            None,
            index + 1,
            folder_total.max(1),
            options.clone(),
            cover_cache_dir.clone(),
        );
    }

    let conn = db_conn.lock().map_err(|e| e.to_string())?;
    load_cached_songs(&conn)
}

pub fn get_library_hierarchy(conn: &Connection) -> Result<Vec<FolderNode>, CoreError> {
    let mut stmt = conn
        .prepare("SELECT path FROM library_folders ORDER BY added_at DESC")
        .map_err(|e| e.to_string())?;
    let roots: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect();

    let roots = dedupe_library_roots(roots);

    // SAF 根（content:// tree）无法用文件系统 read_dir 构建层级，改为按歌曲
    // path（`{tree}/document/{docId}`）在内存中聚合出目录树。
    let has_saf_root = roots.iter().any(|r| r.starts_with("content://"));
    let all_song_paths: Vec<String> = if has_saf_root {
        let mut s = conn
            .prepare("SELECT path FROM songs WHERE COALESCE(scan_excluded, 0) = 0 AND COALESCE(excluded_by_user, 0) = 0")
            .map_err(|e| e.to_string())?;
        let rows = s
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect::<Vec<_>>();
        rows
    } else {
        Vec::new()
    };

    let mut tree = Vec::new();
    for root in roots {
        if root.starts_with("content://") {
            if let Some(node) = build_saf_folder_tree(&root, &all_song_paths) {
                tree.push(node);
            }
        } else {
            let root_path = PathBuf::from(&root);
            if let Some(root_node) = scan_folder_recursive(root_path.clone(), 0, 1, conn) {
                tree.push(root_node);
            }
        }
    }

    Ok(tree)
}

/// SAF 树的中间聚合节点（按目录组织，songs 为该目录下的直接文件）。
pub(super) struct SafDirNode {
    name: String,
    path: String,
    songs: Vec<String>,
    children: BTreeMap<String, SafDirNode>,
}

/// 对单个 `content://` tree 根，从全部歌曲 path 聚合出完整目录树。
/// 根节点 path = `{tree}/document/{rootDocId}`，以便后代路径匹配命中全部歌曲。
pub(super) fn build_saf_folder_tree(root: &str, all_song_paths: &[String]) -> Option<FolderNode> {
    let tree_uri = root.trim_end_matches('/');
    let root_doc_id = saf_tree_root_doc_id(tree_uri)?;
    let root_node_path = format!("{tree_uri}/document/{root_doc_id}");
    let prefix = format!("{root_node_path}/");

    let mut dir_root = SafDirNode {
        name: saf_tree_label(&root_doc_id),
        path: root_node_path,
        songs: Vec::new(),
        children: BTreeMap::new(),
    };

    for song_path in all_song_paths {
        let relative = match song_path.strip_prefix(&prefix) {
            Some(rel) if !rel.is_empty() => rel,
            _ => continue,
        };
        // split_last 返回 (末段=文件名, 其余=[目录...])，目录才是要展开的段。
        let parts: Vec<&str> = relative.split('/').collect();
        let (_file, dirs) = match parts.split_last() {
            Some(v) => v,
            None => continue,
        };
        let mut cur = &mut dir_root;
        for seg in dirs {
            let seg_name = (*seg).to_string();
            cur = cur
                .children
                .entry(seg_name.clone())
                .or_insert_with(|| SafDirNode {
                    name: seg_name.clone(),
                    path: format!("{}/{}", cur.path, seg_name),
                    songs: Vec::new(),
                    children: BTreeMap::new(),
                });
        }
        cur.songs.push(song_path.clone());
    }

    if dir_root.songs.is_empty() && dir_root.children.is_empty() {
        return None;
    }
    Some(saf_dir_to_node(&dir_root))
}

/// 把聚合目录转成 [`FolderNode`]，song_count = 子树直接/间接歌曲总数。
pub(super) fn saf_dir_to_node(node: &SafDirNode) -> FolderNode {
    let mut song_count = node.songs.len();
    let mut cover_song_path = node.songs.first().cloned();
    let children = node
        .children
        .values()
        .map(saf_dir_to_node)
        .collect::<Vec<_>>();
    for child in &children {
        song_count += child.song_count;
        if cover_song_path.is_none() {
            cover_song_path = child.cover_song_path.clone();
        }
    }
    FolderNode {
        name: node.name.clone(),
        path: node.path.clone(),
        children,
        child_count: node.children.len(),
        children_loaded: true,
        song_count,
        cover_song_path,
        is_expanded: false,
    }
}

/// 取 tree URI 的根 documentId（末段，解码百分号）。
pub(super) fn saf_tree_root_doc_id(tree_uri: &str) -> Option<String> {
    let last = tree_uri.rsplit('/').next()?;
    Some(percent_decode(last))
}

/// 根目录显示名：取根 documentId 去掉「卷名:」前缀后的最后一段。
pub(super) fn saf_tree_label(root_doc_id: &str) -> String {
    let base = root_doc_id.rsplit('/').next().unwrap_or(root_doc_id);
    match base.split_once(':') {
        Some((_, label)) if !label.trim().is_empty() => label.to_string(),
        _ => base.to_string(),
    }
}

/// 极简百分号解码（RFC 3986），源为 SAF URI 的字符编码。
pub(super) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn get_folder_children(
    conn: &Connection,
    folder_path: String,
) -> Result<Vec<FolderNode>, CoreError> {
    let normalized_folder = normalize_path(&folder_path);
    let root_path = PathBuf::from(&normalized_folder);
    let read_dir = std::fs::read_dir(&root_path).map_err(|e| e.to_string())?;
    let mut subdirs: Vec<PathBuf> = read_dir
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();

    subdirs.sort_by(|left, right| {
        let left_name = left
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| left.to_string_lossy().into_owned());
        let right_name = right
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| right.to_string_lossy().into_owned());
        left_name.cmp(&right_name)
    });

    let children = subdirs
        .into_iter()
        .filter_map(|path| scan_folder_recursive(path, 0, 0, conn))
        .collect();

    Ok(children)
}

/// 解析文件夹视图排序模式字符串到枚举。
pub fn parse_folder_song_sort_mode(s: &str) -> Result<FolderSongSortMode, CoreError> {
    match s {
        "title" => Ok(FolderSongSortMode::Title),
        "name" => Ok(FolderSongSortMode::Name),
        "artist" => Ok(FolderSongSortMode::Artist),
        "addedAt" => Ok(FolderSongSortMode::AddedAt),
        "addedAtAsc" => Ok(FolderSongSortMode::AddedAtAsc),
        "trackNumber" => Ok(FolderSongSortMode::TrackNumber),
        other => Err(CoreError::from(format!("未知排序模式: {other}"))),
    }
}

#[cfg(test)]
#[path = "library_tests.rs"]
pub(super) mod tests;

use super::*;

pub fn get_library_folders(conn: &Connection) -> Result<Vec<LibraryFolder>, CoreError> {
    let mut stmt = conn
        .prepare("SELECT path FROM library_folders ORDER BY added_at DESC")
        .map_err(|e| e.to_string())?;

    let paths: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect();

    let paths = dedupe_library_roots(paths);

    let mut song_stmt = conn
        .prepare("SELECT path FROM songs WHERE COALESCE(scan_excluded, 0) = 0 AND COALESCE(excluded_by_user, 0) = 0")
        .map_err(|e| e.to_string())?;
    let song_paths: Vec<String> = song_stmt
        .query_map([], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect();

    let mut folders = Vec::with_capacity(paths.len());
    for folder_path in paths {
        let count = song_paths
            .iter()
            .filter(|song_path| is_descendant_path(song_path, &folder_path))
            .count();

        folders.push(LibraryFolder {
            path: folder_path,
            song_count: count,
        });
    }
    Ok(folders)
}

pub fn add_library_folder(conn: &Connection, path: String) -> Result<(), CoreError> {
    let normalized = normalize_path(&path);
    let key = folder_path_key(&normalized);
    if key.is_empty() {
        return Ok(());
    }

    let existing: Vec<String> = conn
        .prepare("SELECT path FROM library_folders")
        .map_err(|e| e.to_string())?
        .query_map([], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .filter_map(|row| row.ok())
        .collect();

    // 同一个真实目录（含仅大小写不同）或已被更上层目录覆盖：无需重复登记。
    for root in &existing {
        let root_key = folder_path_key(root);
        if root_key.is_empty() {
            continue;
        }
        if key == root_key || key.starts_with(&format!("{root_key}/")) {
            return Ok(());
        }
    }

    // 新目录是部分已登记目录的祖先：用上层目录替换下层登记（歌曲记录保留）。
    for root in &existing {
        let root_key = folder_path_key(root);
        if root_key.starts_with(&format!("{key}/")) {
            conn.execute("DELETE FROM library_folders WHERE path = ?1", [root])
                .ok();
        }
    }

    conn.execute(
        "INSERT OR REPLACE INTO library_folders (path, added_at) VALUES (?1, ?2)",
        [
            &normalized,
            &SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                .to_string(),
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 路径大小写不敏感键：用于识别 `Download` / `download` 这类同一目录的重复登记。
pub(super) fn folder_path_key(path: &str) -> String {
    path.trim_end_matches(['/', '\\'])
        .replace('\\', "/")
        .to_ascii_lowercase()
}

/// 去掉重复、互相包含的登记目录，避免目录页把同一批歌曲重复计数。
pub(super) fn dedupe_library_roots(roots: Vec<String>) -> Vec<String> {
    let mut kept: Vec<(String, String)> = Vec::new();
    for root in roots {
        let key = folder_path_key(&root);
        if key.is_empty() {
            continue;
        }
        let covered = kept
            .iter()
            .any(|(_, existing)| key == *existing || key.starts_with(&format!("{existing}/")));
        if covered {
            continue;
        }
        kept.retain(|(_, existing)| !existing.starts_with(&format!("{key}/")));
        kept.push((root, key));
    }
    kept.into_iter().map(|(root, _)| root).collect()
}

pub fn remove_library_folder(conn: &mut Connection, path: String) -> Result<(), CoreError> {
    let normalized = normalize_path(&path);
    remove_library_folder_from_conn(conn, &normalized)?;
    Ok(())
}

pub fn get_library_songs_cached(conn: &Connection) -> Result<Vec<LibrarySong>, CoreError> {
    load_cached_songs(conn)
}

/// 用户手动「从曲库移除」（记录级操作：文件、收藏、歌单条目都不动）：
/// `exclude_paths` 把 excluded_by_user 置 1 从曲库隐去，`include_paths`
/// 恢复为 0。与 scan_excluded（时长/体积门槛）分列存放——扫描不会按门槛
/// 重算这一列，`apply_insert_batch` 的 ON CONFLICT 也不写它，因此隐藏状态
/// 跨重扫持久；想恢复时走同一函数即可。
pub fn set_songs_user_excluded(
    conn: &Connection,
    include_paths: &[String],
    exclude_paths: &[String],
) -> Result<usize, CoreError> {
    if include_paths.is_empty() && exclude_paths.is_empty() {
        return Ok(0);
    }
    let mut stmt = conn
        .prepare("UPDATE songs SET excluded_by_user = ?1 WHERE path = ?2")
        .map_err(|e| e.to_string())?;
    let mut affected = 0usize;
    for path in exclude_paths {
        affected += stmt
            .execute(rusqlite::params![1i64, path])
            .map_err(|e| format!("hide failed for '{}': {}", path, e))?;
    }
    for path in include_paths {
        affected += stmt
            .execute(rusqlite::params![0i64, path])
            .map_err(|e| format!("restore failed for '{}': {}", path, e))?;
    }
    Ok(affected)
}

/// 已被用户移出曲库的歌曲（文件仍在磁盘上），供「已隐藏的歌曲」恢复。
pub fn list_user_excluded_songs(conn: &Connection) -> Result<Vec<LibrarySong>, CoreError> {
    let sql = format!(
        "SELECT {} FROM songs WHERE COALESCE(excluded_by_user, 0) = 1",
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

pub fn get_library_songs_by_paths(
    conn: &Connection,
    paths: Vec<String>,
) -> Result<Vec<LibrarySong>, CoreError> {
    load_cached_songs_by_paths(conn, &paths)
}

pub fn search_library_songs(
    conn: &Connection,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<LibrarySong>, CoreError> {
    let max_results = limit.unwrap_or(200);
    search_cached_songs(conn, &query, max_results)
}

pub fn get_library_artist_catalog(conn: &Connection) -> Result<Vec<ArtistCatalogItem>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT artists.id,
                    artists.name,
                    COUNT(song_artists.song_id) AS song_count,
                    COALESCE((
                        SELECT songs.path
                        FROM song_artists AS nested_song_artists
                        JOIN songs ON songs.id = nested_song_artists.song_id
                        WHERE nested_song_artists.artist_id = artists.id
                          AND COALESCE(songs.scan_excluded, 0) = 0
                        AND COALESCE(songs.excluded_by_user, 0) = 0
                        ORDER BY songs.added_at DESC, songs.id ASC
                        LIMIT 1
                    ), ''),
                    artists.avatar_path
             FROM artists
             JOIN song_artists ON song_artists.artist_id = artists.id
             JOIN songs ON songs.id = song_artists.song_id
             WHERE COALESCE(songs.scan_excluded, 0) = 0
             AND COALESCE(songs.excluded_by_user, 0) = 0
             GROUP BY artists.id, artists.name
             ORDER BY artists.name COLLATE NOCASE ASC",
        )
        .map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map([], |row| {
            Ok(ArtistCatalogItem {
                id: row.get::<_, i64>(0)?,
                name: row.get::<_, String>(1)?,
                count: clamp_i64_to_u32(row.get::<_, i64>(2)?),
                first_song_path: row.get::<_, String>(3)?,
                avatar_path: row.get::<_, Option<String>>(4)?,
            })
        })
        .map_err(|e| e.to_string())?;

    Ok(rows.filter_map(Result::ok).collect())
}

pub fn get_library_album_catalog(conn: &Connection) -> Result<Vec<AlbumCatalogItem>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT
                COALESCE(NULLIF(TRIM(album_key), ''), '') AS album_key,
                COALESCE(NULLIF(TRIM(album), ''), 'Unknown') AS album_name,
                COALESCE(NULLIF(TRIM(album_artist), ''), NULLIF(TRIM(artist), ''), 'Unknown') AS album_artist_name,
                COUNT(*) AS song_count,
                COALESCE((
                    SELECT nested.path
                    FROM songs AS nested
                    WHERE (
                        COALESCE(NULLIF(TRIM(nested.album_key), ''), '') = COALESCE(NULLIF(TRIM(songs.album_key), ''), '')
                        AND COALESCE(NULLIF(TRIM(nested.album), ''), 'Unknown') = COALESCE(NULLIF(TRIM(songs.album), ''), 'Unknown')
                        AND COALESCE(NULLIF(TRIM(nested.album_artist), ''), NULLIF(TRIM(nested.artist), ''), 'Unknown')
                            = COALESCE(NULLIF(TRIM(songs.album_artist), ''), NULLIF(TRIM(songs.artist), ''), 'Unknown')
                        AND COALESCE(nested.scan_excluded, 0) = 0
                        AND COALESCE(nested.excluded_by_user, 0) = 0
                    )
                    ORDER BY nested.added_at DESC, nested.id ASC
                    LIMIT 1
                ), '') AS first_song_path
             FROM songs
             WHERE COALESCE(scan_excluded, 0) = 0 AND COALESCE(excluded_by_user, 0) = 0
             GROUP BY
                COALESCE(NULLIF(TRIM(album_key), ''), ''),
                COALESCE(NULLIF(TRIM(album), ''), 'Unknown'),
                COALESCE(NULLIF(TRIM(album_artist), ''), NULLIF(TRIM(artist), ''), 'Unknown')
             ORDER BY album_name COLLATE NOCASE ASC, album_artist_name COLLATE NOCASE ASC",
        )
        .map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map([], |row| {
            let album_key = row.get::<_, String>(0)?;
            let album_name = row.get::<_, String>(1)?;
            let album_artist_name = row.get::<_, String>(2)?;
            let key = if album_key.trim().is_empty() {
                format!(
                    "{}::{}",
                    album_name.to_ascii_lowercase(),
                    album_artist_name.to_ascii_lowercase()
                )
            } else {
                album_key
            };

            Ok(AlbumCatalogItem {
                key,
                name: album_name,
                count: clamp_i64_to_u32(row.get::<_, i64>(3)?),
                artist: album_artist_name,
                first_song_path: row.get::<_, String>(4)?,
            })
        })
        .map_err(|e| e.to_string())?;

    Ok(rows.filter_map(Result::ok).collect())
}

pub fn get_library_song_paths_by_artist(
    conn: &Connection,
    artist_name: String,
) -> Result<Vec<String>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT songs.path
             FROM songs
             JOIN song_artists ON song_artists.song_id = songs.id
             JOIN artists ON artists.id = song_artists.artist_id
             WHERE artists.name = ?1 COLLATE NOCASE
               AND COALESCE(songs.scan_excluded, 0) = 0
                        AND COALESCE(songs.excluded_by_user, 0) = 0
             GROUP BY songs.id, songs.path
             ORDER BY COALESCE(NULLIF(TRIM(songs.title), ''), songs.path) COLLATE NOCASE ASC",
        )
        .map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map([artist_name], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;

    Ok(rows.filter_map(Result::ok).collect())
}

pub fn get_library_song_paths_by_album(
    conn: &Connection,
    album_key: String,
) -> Result<Vec<String>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT path
             FROM songs
             WHERE LOWER(
                COALESCE(
                  NULLIF(TRIM(album_key), ''),
                  COALESCE(NULLIF(TRIM(album), ''), 'Unknown') || '::' ||
                  COALESCE(NULLIF(TRIM(album_artist), ''), NULLIF(TRIM(artist), ''), 'Unknown')
                )
             ) = LOWER(?1)
               AND COALESCE(scan_excluded, 0) = 0
             ORDER BY COALESCE(NULLIF(TRIM(title), ''), path) COLLATE NOCASE ASC",
        )
        .map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map([album_key], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;

    Ok(rows.filter_map(Result::ok).collect())
}

pub fn get_library_song_paths_for_all_view(
    conn: &Connection,
    query: Option<String>,
    artist_filter: Option<String>,
    album_filter: Option<String>,
    sort_mode: LibrarySongSortMode,
) -> Result<Vec<String>, CoreError> {
    let mut sql = String::from(
        "SELECT songs.path
         FROM songs
         WHERE COALESCE(songs.scan_excluded, 0) = 0
             AND COALESCE(songs.excluded_by_user, 0) = 0",
    );
    let mut params: Vec<String> = Vec::new();

    if let Some(artist_name) = artist_filter
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        sql.push_str(
            " AND EXISTS (
                SELECT 1
                FROM song_artists
                JOIN artists ON artists.id = song_artists.artist_id
                WHERE song_artists.song_id = songs.id
                  AND artists.name = ? COLLATE NOCASE
            )",
        );
        params.push(artist_name);
    }

    if let Some(album_key) = album_filter
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        sql.push_str(
            " AND LOWER(
                COALESCE(
                  NULLIF(TRIM(songs.album_key), ''),
                  COALESCE(NULLIF(TRIM(songs.album), ''), 'Unknown') || '::' ||
                  COALESCE(NULLIF(TRIM(songs.album_artist), ''), NULLIF(TRIM(songs.artist), ''), 'Unknown')
                )
            ) = LOWER(?)",
        );
        params.push(album_key);
    }

    if let Some(search_query) = query
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
    {
        let like = format!("%{}%", search_query);
        sql.push_str(
            " AND (
                LOWER(COALESCE(songs.title, '')) LIKE ?
                OR LOWER(COALESCE(songs.artist, '')) LIKE ?
                OR LOWER(COALESCE(songs.album, '')) LIKE ?
                OR LOWER(COALESCE(songs.album_artist, '')) LIKE ?
                OR LOWER(COALESCE(songs.path, '')) LIKE ?
                OR EXISTS (
                    SELECT 1
                    FROM song_artists
                    JOIN artists ON artists.id = song_artists.artist_id
                    WHERE song_artists.song_id = songs.id
                      AND LOWER(artists.name) LIKE ?
                )
            )",
        );
        for _ in 0..6 {
            params.push(like.clone());
        }
    }

    match sort_mode {
        LibrarySongSortMode::Title => {
            sql.push_str(
                " ORDER BY COALESCE(NULLIF(TRIM(songs.title), ''), songs.path) COLLATE NOCASE ASC",
            );
        }
        LibrarySongSortMode::Artist => {
            sql.push_str(
                " ORDER BY COALESCE(NULLIF(TRIM(songs.artist), ''), 'Unknown') COLLATE NOCASE ASC,
                         COALESCE(NULLIF(TRIM(songs.title), ''), songs.path) COLLATE NOCASE ASC",
            );
        }
        LibrarySongSortMode::AddedAt => {
            sql.push_str(
                " ORDER BY COALESCE(songs.added_at, 0) DESC,
                         COALESCE(NULLIF(TRIM(songs.title), ''), songs.path) COLLATE NOCASE ASC",
            );
        }
        LibrarySongSortMode::AddedAtAsc => {
            sql.push_str(
                " ORDER BY COALESCE(songs.added_at, 0) ASC,
                         COALESCE(NULLIF(TRIM(songs.title), ''), songs.path) COLLATE NOCASE ASC",
            );
        }
        LibrarySongSortMode::FileModifiedAt => {
            sql.push_str(
                " ORDER BY COALESCE(songs.file_modified_at, 0) DESC,
                         COALESCE(NULLIF(TRIM(songs.title), ''), songs.path) COLLATE NOCASE ASC",
            );
        }
        LibrarySongSortMode::FileModifiedAtAsc => {
            sql.push_str(
                " ORDER BY COALESCE(songs.file_modified_at, 0) ASC,
                         COALESCE(NULLIF(TRIM(songs.title), ''), songs.path) COLLATE NOCASE ASC",
            );
        }
    }

    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params.iter()), |row| {
            row.get::<_, String>(0)
        })
        .map_err(|e| e.to_string())?;

    Ok(rows.filter_map(Result::ok).collect())
}

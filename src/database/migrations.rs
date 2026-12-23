use crate::error::CoreError;
use rusqlite::Connection;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// 迁移/建表软失败时打印日志而不是静默 `.ok()` 吞掉错误，避免后续查询才以
/// "no such column"/"no such table" 失败、现场无法定位根因。
fn soft_exec(conn: &Connection, sql: &str) {
    if let Err(e) = conn.execute(sql, []) {
        log::warn!(
            "[db-migrate] SQL 执行失败: {e} | {}",
            sql.lines().next().unwrap_or("")
        );
    }
}

fn get_table_columns(conn: &Connection, table_name: &str) -> Result<Vec<String>, CoreError> {
    let query = format!("PRAGMA table_info({table_name})");
    let result = conn
        .prepare(&query)
        .map_err(|e| e.to_string())?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .filter_map(|result| result.ok())
        .collect::<Vec<_>>();
    Ok(result)
}

fn migrate_library_folders(conn: &Connection) -> Result<(), CoreError> {
    let lib_columns = get_table_columns(conn, "library_folders")?;

    if !lib_columns.iter().any(|column| column == "path") {
        soft_exec(conn, "DROP TABLE IF EXISTS library_folders");
        soft_exec(
            conn,
            "CREATE TABLE library_folders (
                path TEXT PRIMARY KEY, 
                added_at INTEGER 
            )",
        );
    }

    Ok(())
}

fn migrate_song_columns(conn: &Connection) -> Result<(), CoreError> {
    let columns = get_table_columns(conn, "songs")?;

    if !columns.iter().any(|column| column == "bitrate") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN bitrate INTEGER");
    }
    if !columns.iter().any(|column| column == "cover_thumb_path") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN cover_thumb_path TEXT");
    }
    if !columns.iter().any(|column| column == "artist_names") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN artist_names TEXT");
    }
    if !columns
        .iter()
        .any(|column| column == "effective_artist_names")
    {
        soft_exec(
            conn,
            "ALTER TABLE songs ADD COLUMN effective_artist_names TEXT",
        );
    }
    if !columns.iter().any(|column| column == "album_artist") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN album_artist TEXT");
    }
    if !columns.iter().any(|column| column == "album_key") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN album_key TEXT");
    }
    if !columns
        .iter()
        .any(|column| column == "is_various_artists_album")
    {
        soft_exec(
            conn,
            "ALTER TABLE songs ADD COLUMN is_various_artists_album INTEGER DEFAULT 0",
        );
    }
    if !columns
        .iter()
        .any(|column| column == "collapse_artist_credits")
    {
        soft_exec(
            conn,
            "ALTER TABLE songs ADD COLUMN collapse_artist_credits INTEGER DEFAULT 0",
        );
    }
    if !columns.iter().any(|column| column == "sample_rate") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN sample_rate INTEGER");
    }
    if !columns.iter().any(|column| column == "bit_depth") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN bit_depth INTEGER");
    }
    if !columns.iter().any(|column| column == "format") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN format TEXT");
    }
    if !columns.iter().any(|column| column == "container") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN container TEXT");
    }
    if !columns.iter().any(|column| column == "codec") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN codec TEXT");
    }
    if !columns.iter().any(|column| column == "file_size") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN file_size INTEGER");
    }
    if !columns.iter().any(|column| column == "track_number") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN track_number TEXT");
    }
    if !columns.iter().any(|column| column == "disc_number") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN disc_number TEXT");
    }
    if !columns.iter().any(|column| column == "added_at") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN added_at INTEGER");
    }
    if !columns.iter().any(|column| column == "file_modified_at") {
        soft_exec(
            conn,
            "ALTER TABLE songs ADD COLUMN file_modified_at INTEGER",
        );
    }
    if !columns.iter().any(|column| column == "source_type") {
        soft_exec(
            conn,
            "ALTER TABLE songs ADD COLUMN source_type TEXT NOT NULL DEFAULT 'local'",
        );
    }
    if !columns.iter().any(|column| column == "remote_source_id") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN remote_source_id TEXT");
    }
    if !columns.iter().any(|column| column == "remote_uri") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN remote_uri TEXT");
    }
    if !columns.iter().any(|column| column == "remote_etag") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN remote_etag TEXT");
    }
    if !columns.iter().any(|column| column == "cache_path") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN cache_path TEXT");
    }
    if !columns.iter().any(|column| column == "cue_source_path") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN cue_source_path TEXT");
    }
    if !columns.iter().any(|column| column == "cue_start_offset") {
        soft_exec(
            conn,
            "ALTER TABLE songs ADD COLUMN cue_start_offset INTEGER",
        );
    }
    if !columns.iter().any(|column| column == "cue_end_offset") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN cue_end_offset INTEGER");
    }
    if !columns.iter().any(|column| column == "comment") {
        soft_exec(conn, "ALTER TABLE songs ADD COLUMN comment TEXT");
    }
    // 扫描过滤（时长/体积门槛）不再物理删除，改为标记 excluded，曲库读取时忽略。
    if !columns.iter().any(|column| column == "scan_excluded") {
        soft_exec(
            conn,
            "ALTER TABLE songs ADD COLUMN scan_excluded INTEGER NOT NULL DEFAULT 0",
        );
    }
    // 用户手动「从曲库移除」：与 scan_excluded 分开存放，扫描不会按门槛重算它，
    // 也不会被重扫覆盖（apply_insert_batch 的 ON CONFLICT 不写该列），
    // 保证隐藏状态持久、可在「已隐藏的歌曲」里恢复。
    if !columns.iter().any(|column| column == "excluded_by_user") {
        soft_exec(
            conn,
            "ALTER TABLE songs ADD COLUMN excluded_by_user INTEGER NOT NULL DEFAULT 0",
        );
    }

    Ok(())
}

fn migrate_remote_library_tables(conn: &Connection) -> Result<(), CoreError> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS remote_sources (
            id TEXT PRIMARY KEY, 
            name TEXT NOT NULL, 
            provider TEXT NOT NULL, 
            base_url TEXT NOT NULL, 
            username TEXT, 
            password TEXT, 
            root_path TEXT NOT NULL DEFAULT '/', 
            enabled INTEGER NOT NULL DEFAULT 1, 
            last_sync_at INTEGER, 
            last_sync_error TEXT, 
            created_at INTEGER NOT NULL, 
            updated_at INTEGER NOT NULL 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS remote_files (
            source_id TEXT NOT NULL, 
            remote_path TEXT NOT NULL, 
            remote_uri TEXT NOT NULL, 
            name TEXT NOT NULL, 
            size INTEGER NOT NULL DEFAULT 0, 
            etag TEXT,
            modified_at TEXT, 
            is_audio INTEGER NOT NULL DEFAULT 0, 
            indexed_at INTEGER NOT NULL, 
            PRIMARY KEY (source_id, remote_path), 
            FOREIGN KEY(source_id) REFERENCES remote_sources(id) ON DELETE CASCADE 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_songs_remote_source_id ON songs(remote_source_id)",
    );
    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_remote_files_source_id ON remote_files(source_id)",
    );

    Ok(())
}

fn timestamp_from_path(path: &str) -> Option<i64> {
    let metadata = fs::metadata(Path::new(path)).ok()?;
    let created = metadata
        .created()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64);
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64);

    created.or(modified)
}

fn normalize_song_added_at(conn: &Connection) -> Result<(), CoreError> {
    let mut select_stmt = conn
        .prepare(
            "SELECT path FROM songs WHERE added_at IS NULL OR TRIM(CAST(added_at AS TEXT)) = ''",
        )
        .map_err(|error| error.to_string())?;
    let rows = select_stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| error.to_string())?;
    let song_paths: Vec<String> = rows.filter_map(|row| row.ok()).collect();
    drop(select_stmt);

    let mut update_stmt = conn
        .prepare(
            "UPDATE songs
             SET added_at = ?1
             WHERE path = ?2 AND (added_at IS NULL OR TRIM(CAST(added_at AS TEXT)) = '')",
        )
        .map_err(|error| error.to_string())?;

    for path in song_paths {
        let Some(timestamp) = timestamp_from_path(&path) else {
            continue;
        };

        update_stmt
            .execute(rusqlite::params![timestamp, path])
            .map_err(|error| error.to_string())?;
    }

    Ok(())
}

fn migrate_play_history(conn: &Connection) -> Result<(), CoreError> {
    let columns = get_table_columns(conn, "play_history")?;

    if !columns.iter().any(|column| column == "played_seconds") {
        conn.execute(
            "ALTER TABLE play_history ADD COLUMN played_seconds INTEGER DEFAULT 0",
            [],
        )
        .map_err(|e| format!("migrate play_history.played_seconds: {e}"))?;
    }

    if !columns.iter().any(|column| column == "song_id") {
        conn.execute("ALTER TABLE play_history ADD COLUMN song_id INTEGER", [])
            .map_err(|e| format!("migrate play_history.song_id: {e}"))?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_play_history_song_id ON play_history(song_id)",
            [],
        )
        .map_err(|e| format!("create idx_play_history_song_id: {e}"))?;
    }

    Ok(())
}

fn merge_legacy_sidebar_roots(conn: &Connection) {
    soft_exec(
        conn,
        "INSERT OR IGNORE INTO library_folders (path, added_at)
         SELECT path, added_at FROM sidebar_folders",
    );
}

fn migrate_song_loudness(conn: &Connection) -> Result<(), CoreError> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS song_loudness ( 
            song_id INTEGER PRIMARY KEY, 
            song_path TEXT NOT NULL, 
            loudness_lufs REAL, 
            estimated_loudness_lufs REAL, 
            sample_peak REAL, 
            true_peak REAL, 
            tag_track_gain_db REAL, 
            tag_track_peak REAL, 
            tag_album_gain_db REAL, 
            tag_album_peak REAL, 
            tag_r128_track_gain_db REAL, 
            tag_r128_album_gain_db REAL, 
            file_size INTEGER NOT NULL, 
            file_modified_at INTEGER NOT NULL, 
            file_hash TEXT, 
            scan_source TEXT NOT NULL DEFAULT 'none', 
            analyzer_name TEXT, 
            analyzer_version INTEGER NOT NULL DEFAULT 1, 
            scan_status TEXT NOT NULL DEFAULT 'pending', 
            scanned_at INTEGER, 
            error_message TEXT, 
            FOREIGN KEY(song_id) REFERENCES songs(id) ON DELETE CASCADE, 
            CONSTRAINT check_scan_source CHECK (scan_source IN ('none', 'tag_replaygain', 'tag_r128', 'file_analysis')), 
            CONSTRAINT check_scan_status CHECK (scan_status IN ('pending', 'scanning', 'scanned', 'failed')) 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_song_loudness_song_id ON song_loudness(song_id)",
    );

    Ok(())
}

fn migrate_artists_columns(conn: &Connection) -> Result<(), CoreError> {
    let columns = get_table_columns(conn, "artists")?;

    if !columns.iter().any(|column| column == "avatar_path") {
        conn.execute("ALTER TABLE artists ADD COLUMN avatar_path TEXT", [])
            .map_err(|e| format!("Failed to add avatar_path to artists: {}", e))?;
    }

    Ok(())
}

fn migrate_playback_session(conn: &Connection) -> Result<(), CoreError> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS playback_session (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            data TEXT NOT NULL,
            updated_at INTEGER NOT NULL 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    Ok(())
}

pub fn run_migrations(conn: &Connection) -> Result<(), CoreError> {
    migrate_library_folders(conn)?;
    merge_legacy_sidebar_roots(conn);
    migrate_song_columns(conn)?;
    migrate_remote_library_tables(conn)?;
    normalize_song_added_at(conn)?;
    migrate_play_history(conn)?;
    migrate_song_loudness(conn)?;
    migrate_artists_columns(conn)?;
    migrate_playback_session(conn)?;
    migrate_song_backgrounds(conn)?;
    // GBK 标签乱码修复为容错调用：修复失败不阻断启动，下次启动重试
    if let Err(e) = crate::database::repair::repair_gbk_tag_mojibake(conn) {
        log::warn!("[migrations] repair_gbk_tag_mojibake failed: {}", e);
    }
    Ok(())
}

fn migrate_song_backgrounds(conn: &Connection) -> Result<(), CoreError> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS song_backgrounds (
            song_path TEXT PRIMARY KEY,
            background_path TEXT NOT NULL
        )",
        [],
    )
    .map_err(|e| format!("Failed to create song_backgrounds table: {}", e))?;
    Ok(())
}

#[cfg(test)]
#[path = "migrations_tests.rs"]
mod tests;

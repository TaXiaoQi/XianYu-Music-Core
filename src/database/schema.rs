use crate::error::CoreError;
use rusqlite::Connection;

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

pub fn configure_connection(conn: &Connection) -> Result<(), CoreError> {
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| e.to_string())?;
    // 多连接并发写（统计/会话/下载历史）时等待写锁而非立即报 busy，
    // 消除「database is locked」偶发失败
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "temp_store", "MEMORY")
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn ensure_base_schema(conn: &Connection) -> Result<(), CoreError> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS songs (
            id INTEGER PRIMARY KEY, 
            path TEXT NOT NULL UNIQUE, 
            title TEXT,
            artist TEXT, 
            artist_names TEXT, 
            effective_artist_names TEXT, 
            album TEXT,
            album_artist TEXT, 
            album_key TEXT, 
            is_various_artists_album INTEGER DEFAULT 0, 
            collapse_artist_credits INTEGER DEFAULT 0, 
            duration INTEGER, 
            cover_path TEXT, 
            cover_thumb_path TEXT, 
            bitrate INTEGER, 
            sample_rate INTEGER, 
            bit_depth INTEGER, 
            format TEXT, 
            container TEXT, 
            codec TEXT,
            file_size INTEGER, 
            track_number TEXT, 
            disc_number TEXT, 
            added_at INTEGER, 
            file_modified_at INTEGER, 
            source_type TEXT NOT NULL DEFAULT 'local', 
            remote_source_id TEXT, 
            remote_uri TEXT, 
            remote_etag TEXT, 
            cache_path TEXT, 
            cue_source_path TEXT, 
            cue_start_offset INTEGER, 
            cue_end_offset INTEGER, 
            comment TEXT,
            scan_excluded INTEGER NOT NULL DEFAULT 0,
            excluded_by_user INTEGER NOT NULL DEFAULT 0
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    // 封面路径持久索引：缩略图/高清路径与「无图」状态跨重启保留，
    // 同步查表热路径不再触发 FFI / SQLite / 文件存在性检查。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS cover_index (
            song_path TEXT PRIMARY KEY,
            thumb_path TEXT,
            full_path TEXT,
            thumb_state INTEGER NOT NULL DEFAULT 0,
            full_state INTEGER NOT NULL DEFAULT 0,
            checked_at INTEGER NOT NULL DEFAULT 0
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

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
        "CREATE TABLE IF NOT EXISTS song_backgrounds (
            song_path TEXT PRIMARY KEY,
            background_path TEXT NOT NULL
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

    conn.execute(
        "CREATE TABLE IF NOT EXISTS artists (
            id INTEGER PRIMARY KEY, 
            name TEXT NOT NULL COLLATE NOCASE UNIQUE, 
            avatar_path TEXT 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS song_artists (
            song_id INTEGER NOT NULL, 
            artist_id INTEGER NOT NULL, 
            sort_order INTEGER NOT NULL DEFAULT 0, 
            PRIMARY KEY (song_id, artist_id), 
            FOREIGN KEY(song_id) REFERENCES songs(id) ON DELETE CASCADE, 
            FOREIGN KEY(artist_id) REFERENCES artists(id) ON DELETE CASCADE 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_song_artists_artist_id ON song_artists(artist_id)",
    );

    conn.execute(
        "CREATE TABLE IF NOT EXISTS library_folders (
            path TEXT PRIMARY KEY, 
            added_at INTEGER 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS sidebar_folders (
            path TEXT PRIMARY KEY, 
            added_at INTEGER 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    soft_exec(
        conn,
        "CREATE TABLE IF NOT EXISTS play_history (
            id INTEGER PRIMARY KEY, 
            song_path TEXT NOT NULL, 
            played_at INTEGER NOT NULL, 
            event TEXT DEFAULT 'play',
            played_seconds INTEGER DEFAULT 0,
            song_id INTEGER
        )",
    );

    conn.execute(
        "CREATE TABLE IF NOT EXISTS statistics_meta (
            key TEXT PRIMARY KEY, 
            value TEXT NOT NULL 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS global_stats (
            id INTEGER PRIMARY KEY CHECK (id = 1), 
            total_play_count INTEGER NOT NULL DEFAULT 0, 
            total_play_time_ms INTEGER NOT NULL DEFAULT 0, 
            first_played_at TEXT, 
            last_played_at TEXT 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS song_stats (
            id INTEGER PRIMARY KEY, 
            strict_identity_key TEXT NOT NULL UNIQUE, 
            title TEXT,
            artist TEXT, 
            album TEXT,
            duration_ms INTEGER NOT NULL DEFAULT 0, 
            track_number INTEGER, 
            play_count INTEGER NOT NULL DEFAULT 0, 
            play_time_ms INTEGER NOT NULL DEFAULT 0, 
            full_play_count INTEGER NOT NULL DEFAULT 0, 
            skip_count INTEGER NOT NULL DEFAULT 0, 
            first_played_at TEXT, 
            last_played_at TEXT 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS daily_stats (
            date TEXT PRIMARY KEY, 
            play_count INTEGER NOT NULL DEFAULT 0, 
            play_time_ms INTEGER NOT NULL DEFAULT 0, 
            unique_songs INTEGER NOT NULL DEFAULT 0, 
            unique_artists INTEGER NOT NULL DEFAULT 0 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS hourly_stats (
            hour INTEGER PRIMARY KEY, 
            play_count INTEGER NOT NULL DEFAULT 0, 
            play_time_ms INTEGER NOT NULL DEFAULT 0 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS daily_unique_song_entries (
            date TEXT NOT NULL, 
            song_identity_key TEXT NOT NULL, 
            PRIMARY KEY (date, song_identity_key) 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS daily_unique_artist_entries (
            date TEXT NOT NULL, 
            artist_key TEXT NOT NULL, 
            PRIMARY KEY (date, artist_key) 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS recent_plays (
            id INTEGER PRIMARY KEY, 
            recent_dedupe_key TEXT NOT NULL UNIQUE, 
            played_at TEXT NOT NULL, 
            title TEXT,
            artist TEXT, 
            album TEXT,
            duration_ms INTEGER NOT NULL DEFAULT 0, 
            listened_ms INTEGER NOT NULL DEFAULT 0, 
            is_full_play INTEGER NOT NULL DEFAULT 0, 
            is_skip INTEGER NOT NULL DEFAULT 0 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS imported_exports_log (
            export_id TEXT PRIMARY KEY, 
            imported_at TEXT NOT NULL 
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_songs_added_at ON songs(added_at)",
    );
    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_songs_album_key ON songs(album_key)",
    );
    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_songs_album_artist ON songs(album_artist)",
    );
    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_play_history_played_at ON play_history(played_at)",
    );
    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_song_stats_play_count ON song_stats(play_count DESC)",
    );
    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_song_stats_play_time_ms ON song_stats(play_time_ms DESC)",
    );
    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_recent_plays_played_at ON recent_plays(played_at DESC)",
    );
    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_songs_remote_source_id ON songs(remote_source_id)",
    );
    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_songs_cue_source_path ON songs(cue_source_path)",
    );
    soft_exec(
        conn,
        "CREATE INDEX IF NOT EXISTS idx_remote_files_source_id ON remote_files(source_id)",
    );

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

    // 播放会话状态表（单行，id=1）
    // Rust 负责播放会话的持久化与多窗口共享，将队列/当前歌曲/进度/模式等状态持久化到 SQLite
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

/// 确保设置 kv 表存在（供统计库初始化、备份、重置等共用）。
pub fn ensure_settings_kv_schema(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS settings_kv (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at INTEGER NOT NULL DEFAULT 0
        );",
    )
    .map_err(|e| e.to_string())
    .map_err(CoreError::from)
}

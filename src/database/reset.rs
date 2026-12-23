//! 清空所有应用数据（数据库表 + 封面/状态目录）。

use crate::error::CoreError;
use rusqlite::Connection;
use std::fs;
use std::path::Path;

/// 清空所有库表，并清理封面与状态目录（阻塞）。
///
/// 覆盖 schema 定义的全部业务表（曲库/歌单/统计/播放会话/远程源/响度/设置），
/// 确保「清空应用数据」不残留已删除歌曲的统计与会话脏数据。
pub fn clear_all_app_data(conn: &mut Connection, data_dir: &Path) -> Result<(), CoreError> {
    crate::database::schema::ensure_base_schema(conn)?;
    crate::database::schema::ensure_settings_kv_schema(conn)?;

    let tx = conn.transaction().map_err(|e| e.to_string())?;

    tx.execute_batch(
        "
        DELETE FROM song_artists;
        DELETE FROM song_loudness;
        DELETE FROM play_history;
        DELETE FROM songs;
        DELETE FROM artists;
        DELETE FROM library_folders;
        DELETE FROM sidebar_folders;
        DELETE FROM statistics_meta;
        DELETE FROM global_stats;
        DELETE FROM song_stats;
        DELETE FROM daily_stats;
        DELETE FROM hourly_stats;
        DELETE FROM daily_unique_song_entries;
        DELETE FROM daily_unique_artist_entries;
        DELETE FROM recent_plays;
        DELETE FROM imported_exports_log;
        DELETE FROM playback_session;
        DELETE FROM remote_files;
        DELETE FROM remote_sources;
        DELETE FROM song_backgrounds;
        DELETE FROM settings_kv;
        ",
    )
    .map_err(|e| e.to_string())?;

    tx.commit().map_err(|e| e.to_string())?;

    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
        .map_err(|e| e.to_string())?;

    let cover_dir = data_dir.join("covers");
    if cover_dir.exists() {
        fs::remove_dir_all(&cover_dir).map_err(|e| e.to_string())?;
    }

    // 清理文件系统存储的歌单数据（大歌单超过 localStorage 配额时使用）
    let state_dir = data_dir.join("state");
    if state_dir.exists() {
        fs::remove_dir_all(&state_dir).map_err(|e| e.to_string())?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::schema::{configure_connection, ensure_base_schema};
    use rusqlite::Connection;

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn clear_all_app_data_empties_all_tables_and_dirs() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        ensure_base_schema(&conn).unwrap();
        crate::database::schema::ensure_settings_kv_schema(&conn).unwrap();

        conn.execute("INSERT INTO artists (id, name) VALUES (1, 'Artist')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO songs (path, title, container, codec) VALUES ('/x.flac', 'T', 'flac', 'flac')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO playback_session (id, data, updated_at) VALUES (1, '{}', 0)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO settings_kv (key, value) VALUES ('k', '1')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO song_stats (strict_identity_key) VALUES ('x')",
            [],
        )
        .unwrap();

        // 使用独立临时目录，绝不能拿系统临时目录根当 data_dir 删除
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path();
        fs::create_dir_all(data_dir.join("covers")).unwrap();
        fs::create_dir_all(data_dir.join("state")).unwrap();
        fs::write(data_dir.join("covers/a.jpg"), b"x").unwrap();
        fs::write(data_dir.join("state/a.json"), b"{}").unwrap();

        clear_all_app_data(&mut conn, data_dir).unwrap();

        for table in [
            "songs",
            "artists",
            "song_artists",
            "song_loudness",
            "play_history",
            "library_folders",
            "sidebar_folders",
            "statistics_meta",
            "global_stats",
            "song_stats",
            "daily_stats",
            "hourly_stats",
            "daily_unique_song_entries",
            "daily_unique_artist_entries",
            "recent_plays",
            "imported_exports_log",
            "playback_session",
            "remote_files",
            "remote_sources",
            "song_backgrounds",
            "settings_kv",
        ] {
            assert_eq!(count(&conn, table), 0, "表 {table} 未清空");
        }
        assert!(!data_dir.join("covers").exists());
        assert!(!data_dir.join("state").exists());
    }
}

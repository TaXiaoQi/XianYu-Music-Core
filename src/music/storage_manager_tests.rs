use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_root(name: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("xianyu_storage_{name}_{nonce}"));
    fs::create_dir_all(&dir).expect("create temp root");
    dir
}

fn write_file(path: &Path, len: usize) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, vec![b'x'; len]).expect("write file");
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[test]
fn report_excludes_nested_categories_from_temp_files() {
    let root = temp_root("report");
    let temp_dir = root.join("cache");
    let remote = temp_dir.join("remote-audio");
    let video = temp_dir.join("video-background");
    write_file(&remote.join("a.bin"), 10);
    write_file(&video.join("b.bin"), 20);
    write_file(&temp_dir.join("loose").join("c.bin"), 7);
    let paths = StoragePaths {
        temp_dir: Some(s(&temp_dir)),
        remote_audio_dir: Some(s(&remote)),
        video_background_dir: Some(s(&video)),
        ..StoragePaths::default()
    };
    let report = storage_report(&paths).expect("report");
    let find = |id: &str| {
        report
            .categories
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .expect("category present")
    };
    assert_eq!(find("remote_audio").bytes, 10);
    assert_eq!(find("video_background").bytes, 20);
    // temp_files 不重复计入 remote_audio / video_background
    assert_eq!(find("temp_files").bytes, 7);
    assert_eq!(find("temp_files").files, 1);
    assert_eq!(report.clearable_bytes, 37);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn clear_temp_files_keeps_nested_specialised_categories() {
    let root = temp_root("clear_temp");
    let temp_dir = root.join("cache");
    let remote = temp_dir.join("remote-audio");
    write_file(&remote.join("keep.bin"), 11);
    write_file(&temp_dir.join("loose.bin"), 5);
    let paths = StoragePaths {
        temp_dir: Some(s(&temp_dir)),
        remote_audio_dir: Some(s(&remote)),
        ..StoragePaths::default()
    };
    let result = clear_storage_category(&paths, "temp_files").expect("clear temp");
    assert_eq!(result.freed_bytes, 5);
    assert!(result.ok);
    assert!(remote.join("keep.bin").exists());
    assert!(!temp_dir.join("loose.bin").exists());
    // 清理专属分类后消失
    let result = clear_storage_category(&paths, "remote_audio").expect("clear remote");
    assert_eq!(result.freed_bytes, 11);
    assert!(temp_dir.exists(), "清理只清子项，保留根目录");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn clear_all_never_touches_library_database_or_rejects_unknown() {
    let root = temp_root("db_guard");
    let db = root.join("library.db");
    write_file(&db, 33);
    let snap = root.join("library_snapshot.bin");
    write_file(&snap, 9);
    let paths = StoragePaths {
        db_path: Some(s(&db)),
        snapshot_path: Some(s(&snap)),
        ..StoragePaths::default()
    };
    let report = storage_report(&paths).expect("report");
    let db_row = report
        .categories
        .iter()
        .find(|c| c.id == "library_db")
        .expect("db row");
    assert_eq!(db_row.bytes, 33);
    assert!(!db_row.clearable);

    let all = clear_all_storage_caches(&paths).expect("clear all");
    assert_eq!(all.freed_bytes, 9);
    assert!(db.exists(), "曲库本体不可被清理");
    assert!(!snap.exists());

    assert!(clear_storage_category(&paths, "library_db").is_err());
    assert!(clear_storage_category(&paths, "unknown").is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn unsafe_root_or_relative_path_rejected() {
    let paths = StoragePaths {
        temp_dir: Some(String::new()),
        ..StoragePaths::default()
    };
    assert!(clear_storage_category(&paths, "temp_files").is_err());
    let paths = StoragePaths {
        temp_dir: Some("relative/cache".into()),
        ..StoragePaths::default()
    };
    assert!(clear_storage_category(&paths, "temp_files").is_err());
    let root_only = if cfg!(windows) { "C:\\" } else { "/" };
    let paths = StoragePaths {
        temp_dir: Some(root_only.into()),
        ..StoragePaths::default()
    };
    assert!(clear_storage_category(&paths, "temp_files").is_err());
}

#[cfg(feature = "database")]
#[test]
fn clear_cover_cache_removes_files_and_invalidates_cover_index() {
    let root = temp_root("cover_clear");
    let db = root.join("library.db");
    let db_path = s(&db);
    let cover_root = root.join("cover_cache");
    write_file(&cover_root.join("covers").join("entity.jpg"), 16);
    let conn = crate::database::open_conn(&db_path).expect("open db");
    conn.execute(
        "INSERT INTO songs (path, title, cover_thumb_path) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            "/music/a.flac",
            "A",
            s(&cover_root.join("covers").join("entity.jpg"))
        ],
    )
    .expect("insert song");
    conn.execute(
        "INSERT INTO cover_index (song_path, thumb_path, thumb_state, checked_at) VALUES (?1, ?2, 1, 1)",
        rusqlite::params!["/music/a.flac", s(&cover_root.join("covers").join("entity.jpg"))],
    )
    .expect("insert index");
    let _ = super::super::cover_index::init_cover_index(&db_path, &cover_root);

    let paths = StoragePaths {
        cover_cache_dir: Some(s(&cover_root)),
        db_path: Some(db_path.clone()),
        ..StoragePaths::default()
    };
    let result = clear_storage_category(&paths, "cover_cache").expect("clear cover cache");
    assert_eq!(result.freed_bytes, 16);
    assert!(result.ok);
    assert!(!cover_root.join("covers").exists());

    let idx_rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM cover_index", [], |row| row.get(0))
        .expect("count cover_index");
    assert_eq!(idx_rows, 0);
    let thumb: Option<String> = conn
        .query_row(
            "SELECT cover_thumb_path FROM songs WHERE path='/music/a.flac'",
            [],
            |row| row.get(0),
        )
        .expect("read thumb");
    assert!(thumb.is_none());
    assert!(
        super::super::cover_index::lookup_cover_sync(&db_path, "/music/a.flac", false).is_none()
    );
    let _ = fs::remove_dir_all(&root);
}

#[cfg(all(feature = "database", feature = "music_library"))]
#[test]
fn vacuum_runs_on_real_db() {
    let root = temp_root("vacuum");
    let db = root.join("library.db");
    let db_path = s(&db);
    let _ = crate::database::open_conn(&db_path).expect("open db");
    let result = vacuum_library_db(&db_path).expect("vacuum");
    assert_eq!(result.before_bytes, result.after_bytes + result.saved_bytes);
    assert!(db.exists());
    let _ = fs::remove_dir_all(&root);
}

use super::*;
use rusqlite::Connection;

fn create_minimal_schema(conn: &Connection) {
    conn.execute(
        "CREATE TABLE library_folders (
                path TEXT PRIMARY KEY, 
                added_at INTEGER 
            )",
        [],
    )
    .expect("create library_folders");
    conn.execute(
        "CREATE TABLE songs (
                id INTEGER PRIMARY KEY, 
                path TEXT NOT NULL UNIQUE, 
                title TEXT,
                artist TEXT, 
                album TEXT
            )",
        [],
    )
    .expect("create songs");
}

fn create_cached_song_schema(conn: &Connection) {
    conn.execute(
        "CREATE TABLE songs (
                id INTEGER PRIMARY KEY, 
                path TEXT NOT NULL UNIQUE, 
                title TEXT,
                artist TEXT, 
                artist_names TEXT, 
                effective_artist_names TEXT, 
                album TEXT,
                album_artist TEXT, 
                album_key TEXT, 
                is_various_artists_album INTEGER, 
                collapse_artist_credits INTEGER, 
                duration INTEGER, 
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
                cue_source_path TEXT, 
                cue_start_offset INTEGER, 
                cue_end_offset INTEGER, 
                source_type TEXT, 
                remote_source_id TEXT, 
                comment TEXT,
                scan_excluded INTEGER NOT NULL DEFAULT 0,
                excluded_by_user INTEGER NOT NULL DEFAULT 0
            )",
        [],
    )
    .expect("create cached song schema");
}

fn insert_song(conn: &Connection, path: &str) {
    conn.execute(
        "INSERT INTO songs (path, title, artist, album) VALUES (?1, 'Title', 'Artist', 'Album')",
        [path],
    )
    .expect("insert song");
}

#[test]
fn removing_library_folder_deletes_only_descendant_songs() {
    let mut conn = Connection::open_in_memory().expect("open in-memory db");
    create_minimal_schema(&conn);
    conn.execute(
        "INSERT INTO library_folders (path, added_at) VALUES (?1, 1), (?2, 2)",
        ["/library/a", "/library/ab"],
    )
    .expect("insert library folders");
    insert_song(&conn, "/library/a/root.flac");
    insert_song(&conn, "/library/a/sub/nested.flac");
    insert_song(&conn, "/library/ab/kept.flac");

    remove_library_folder_from_conn(&mut conn, "/library/a").expect("remove folder");

    let remaining: Vec<String> = conn
        .prepare("SELECT path FROM songs ORDER BY path")
        .expect("prepare remaining songs")
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query remaining songs")
        .filter_map(Result::ok)
        .collect();
    let folders: Vec<String> = conn
        .prepare("SELECT path FROM library_folders ORDER BY path")
        .expect("prepare remaining folders")
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query remaining folders")
        .filter_map(Result::ok)
        .collect();

    assert_eq!(remaining, vec!["/library/ab/kept.flac"]);
    assert_eq!(folders, vec!["/library/ab"]);
}

#[test]
fn cached_library_songs_include_comment() {
    let conn = Connection::open_in_memory().expect("open in-memory db");
    create_cached_song_schema(&conn);
    conn.execute(
        "INSERT INTO songs (path, title, artist, album, comment)
             VALUES (?1, 'Title', 'Artist', 'Album', 'Live version')",
        ["/library/song.flac"],
    )
    .expect("insert cached song");

    let songs = load_cached_songs(&conn).expect("load cached songs");

    assert_eq!(songs.len(), 1);
    assert_eq!(songs[0].comment.as_deref(), Some("Live version"));
}

#[test]
fn test_parse_track_or_disc_number() {
    assert_eq!(parse_track_or_disc_number(&Some("02".to_string())), Some(2));
    assert_eq!(
        parse_track_or_disc_number(&Some("1/12".to_string())),
        Some(1)
    );
    assert_eq!(
        parse_track_or_disc_number(&Some("Disc 2".to_string())),
        Some(2)
    );
    assert_eq!(parse_track_or_disc_number(&Some("A".to_string())), None);
    assert_eq!(parse_track_or_disc_number(&None), None);
}

#[test]
fn test_track_number_sort_logic() {
    let mut songs = vec![
        FolderViewSongRow {
            path: "/a/song1.flac".to_string(),
            title: "Song 1".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            album_artist: "Artist".to_string(),
            artist_names: vec![],
            effective_artist_names: vec![],
            added_at: None,
            track_number: Some("1".to_string()),
            disc_number: Some("2".to_string()),
        },
        FolderViewSongRow {
            path: "/a/song2.flac".to_string(),
            title: "Song 2".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            album_artist: "Artist".to_string(),
            artist_names: vec![],
            effective_artist_names: vec![],
            added_at: None,
            track_number: Some("2".to_string()),
            disc_number: Some("1".to_string()),
        },
        FolderViewSongRow {
            path: "/a/song3.flac".to_string(),
            title: "Song 3".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            album_artist: "Artist".to_string(),
            artist_names: vec![],
            effective_artist_names: vec![],
            added_at: None,
            track_number: Some("1".to_string()),
            disc_number: Some("1".to_string()),
        },
        FolderViewSongRow {
            path: "/a/song4.flac".to_string(),
            title: "Song 4".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            album_artist: "Artist".to_string(),
            artist_names: vec![],
            effective_artist_names: vec![],
            added_at: None,
            track_number: None,
            disc_number: Some("1".to_string()),
        },
    ];

    songs.sort_by(|left, right| {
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
    });

    assert_eq!(songs[0].path, "/a/song3.flac");
    assert_eq!(songs[1].path, "/a/song2.flac");
    assert_eq!(songs[2].path, "/a/song4.flac");
    assert_eq!(songs[3].path, "/a/song1.flac");
}

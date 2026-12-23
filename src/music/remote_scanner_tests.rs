use super::*;

#[test]
fn dir_cover_candidates_fixed_names_first_then_album_named() {
    // 固定名优先（保持声明序），目录名非编码时不加同名词变体
    let candidates = dir_cover_candidates("/music/叶惠敏精选");
    assert_eq!(
        candidates.first().map(String::as_str),
        Some("/music/叶惠敏精选/cover.jpg")
    );
    assert_eq!(candidates.len(), DIR_COVER_NAMES.len());
    // 中文 %XX 编码目录：追加「目录名.扩展名」变体（声影同款）
    let candidates = dir_cover_candidates("/music/%E5%8F%B6%E6%83%A0%E6%95%8F");
    assert_eq!(candidates.len(), DIR_COVER_NAMES.len() + 4);
    assert_eq!(
        candidates.last().map(String::as_str),
        Some("/music/%E5%8F%B6%E6%83%A0%E6%95%8F/叶惠敏.webp")
    );
}

#[test]
fn album_falls_back_past_generic_folders_and_decodes_percent() {
    // 中文目录 %XX 编码解码
    assert_eq!(
        album_from_remote_path("/music/%E5%8F%B6%E6%83%A0%E6%95%8F/demo.flac"),
        "叶惠敏".to_string()
    );
    // 泛目录名向上一级回退
    assert_eq!(
        album_from_remote_path("/音乐/周杰伦/晴天.flac"),
        "周杰伦".to_string()
    );
    // 整条路径都是泛目录 → 未知专辑
    assert_eq!(
        album_from_remote_path("/music/temp/demo.flac"),
        "未知专辑".to_string()
    );
    // 普通两级目录行为与旧版一致
    assert_eq!(
        album_from_remote_path("/叶惠敏/晴天/demo.flac"),
        "晴天".to_string()
    );
}

fn remote_file(etag: Option<&str>, size: u64, modified_at: Option<&str>) -> RemoteFileEntry {
    RemoteFileEntry {
        remote_path: "/demo.flac".to_string(),
        name: "demo.flac".to_string(),
        size,
        etag: etag.map(ToOwned::to_owned),
        modified_at: modified_at.map(ToOwned::to_owned),
        is_dir: false,
    }
}

fn remote_source() -> RemoteSourceCredentials {
    RemoteSourceCredentials {
        id: "source".to_string(),
        name: "Source".to_string(),
        provider: "webdav".to_string(),
        base_url: "https://example.com".to_string(),
        username: None,
        password: None,
        root_path: "/".to_string(),
        enabled: true,
        last_sync_at: None,
        last_sync_error: None,
        created_at: 0,
        updated_at: 0,
    }
}

fn complete_remote_song() -> Song {
    let mut song = song_from_remote_file(
        &remote_source(),
        &remote_file(Some("etag-a"), 1024, Some("Mon, 04 May 2026 10:00:00 GMT")),
    );
    song.duration = 180;
    song.bitrate = 320;
    song.sample_rate = 44_100;
    song
}

#[test]
fn unchanged_remote_file_with_existing_song_does_not_need_refresh() {
    let snapshot = RemoteSongSnapshot {
        etag: Some("etag-a".to_string()),
        size: 1024,
        modified_at: Some("Mon, 04 May 2026 10:00:00 GMT".to_string()),
        song: Some(complete_remote_song()),
    };

    assert!(!remote_file_needs_refresh(
        Some(&snapshot),
        &remote_file(Some("etag-a"), 2048, Some("changed"))
    ));
}

#[test]
fn first_index_song_uses_remote_file_without_requiring_metadata_download() {
    let source = remote_source();
    let file = remote_file(
        Some("etag-a"),
        12_345,
        Some("Mon, 04 May 2026 10:00:00 GMT"),
    );

    let song = song_for_remote_index(&source, &file);

    assert_eq!(song.path, "remote://source/demo.flac");
    assert_eq!(song.title, "demo");
    assert_eq!(song.file_size, 12_345);
    assert_eq!(song.duration, 0);
    assert_eq!(song.bitrate, 0);
    assert_eq!(song.sample_rate, 0);
}

#[test]
fn first_index_song_uses_parent_folder_as_album_fallback() {
    let source = remote_source();
    let mut file = remote_file(Some("etag-a"), 12_345, None);
    file.remote_path = "/Artist/Album/demo.flac".to_string();

    let song = song_for_remote_index(&source, &file);

    assert_eq!(song.album, "Album");
    assert_eq!(song.album_key, "album::未知歌手");
}

#[test]
fn filename_metadata_fallback_splits_title_and_artist() {
    let source = remote_source();
    let mut file = remote_file(Some("etag-a"), 12_345, None);
    file.remote_path = "/Album/爱琴海-周杰伦.mp3".to_string();
    file.name = "爱琴海-周杰伦.mp3".to_string();
    let mut song = song_from_remote_file(&source, &file);

    apply_filename_metadata_fallback(&mut song, &file);

    assert_eq!(song.title, "爱琴海");
    assert_eq!(song.artist, "周杰伦");
    assert_eq!(song.artist_names, vec!["周杰伦".to_string()]);
    assert_eq!(song.album, "Album");
    assert_eq!(song.album_artist, "周杰伦");
    assert_eq!(song.album_key, "album::周杰伦");
}

#[test]
fn incomplete_remote_song_needs_refresh_even_when_etag_matches() {
    let snapshot = RemoteSongSnapshot {
        etag: Some("etag-a".to_string()),
        size: 1024,
        modified_at: Some("Mon, 04 May 2026 10:00:00 GMT".to_string()),
        song: Some(song_from_remote_file(
            &remote_source(),
            &remote_file(Some("etag-a"), 1024, Some("Mon, 04 May 2026 10:00:00 GMT")),
        )),
    };

    assert!(remote_file_needs_refresh(
        Some(&snapshot),
        &remote_file(Some("etag-a"), 1024, Some("Mon, 04 May 2026 10:00:00 GMT"))
    ));
}

#[test]
fn changed_remote_file_needs_refresh() {
    let snapshot = RemoteSongSnapshot {
        etag: Some("etag-a".to_string()),
        size: 1024,
        modified_at: Some("Mon, 04 May 2026 10:00:00 GMT".to_string()),
        song: None,
    };

    assert!(remote_file_needs_refresh(
        Some(&snapshot),
        &remote_file(Some("etag-b"), 1024, Some("Mon, 04 May 2026 10:00:00 GMT"))
    ));
}

#[test]
fn remote_file_without_existing_song_needs_refresh() {
    let snapshot = RemoteSongSnapshot {
        etag: Some("etag-a".to_string()),
        size: 1024,
        modified_at: Some("Mon, 04 May 2026 10:00:00 GMT".to_string()),
        song: None,
    };

    assert!(remote_file_needs_refresh(
        Some(&snapshot),
        &remote_file(Some("etag-a"), 1024, Some("Mon, 04 May 2026 10:00:00 GMT"))
    ));
}

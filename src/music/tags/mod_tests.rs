use super::{
    clean_text, extract_detail_metadata, extract_embedded_lyrics, extract_text_metadata,
    find_embedded_picture, read_tagged_file_from_path, read_tagged_file_from_path_for_scan,
    repair_latin1_mojibake, EmbedMetadataRequest,
};
use id3::frame::{Frame, Picture as Id3Picture, PictureType as Id3PictureType};
use id3::TagLike;
use id3::Version;
use lofty::file::{FileType, TaggedFile, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::properties::FileProperties;
use lofty::tag::{ItemKey, ItemValue, Tag, TagItem, TagType};
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

fn make_tagged_file(tags: Vec<Tag>) -> TaggedFile {
    TaggedFile::new(FileType::Wav, FileProperties::default(), tags)
}

#[test]
fn embed_metadata_request_accepts_frontend_camel_case_payload() {
    let json = serde_json::json!({
            "filePath": "D:\\Music\\song.mp3",
            "title": "测试歌曲",
            "artist": "测试歌手",
            "albumArtist": "测试专辑艺术家",
            "trackNumber": "7",
            "discNumber": "1",
            "coverMime": "image/png"
    });

    let request: EmbedMetadataRequest =
        serde_json::from_value(json).expect("frontend payload should deserialize");

    assert_eq!(request.file_path, "D:\\Music\\song.mp3");
    assert_eq!(request.title.as_deref(), Some("测试歌曲"));
    assert_eq!(request.artist.as_deref(), Some("测试歌手"));
    assert_eq!(request.album_artist.as_deref(), Some("测试专辑艺术家"));
    assert_eq!(request.track_number.as_deref(), Some("7"));
    assert_eq!(request.disc_number.as_deref(), Some("1"));
    assert_eq!(request.cover_mime.as_deref(), Some("image/png"));
}

fn minimal_wav_bytes() -> Vec<u8> {
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&38u32.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&44_100u32.to_le_bytes());
    wav.extend_from_slice(&88_200u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&2u32.to_le_bytes());
    wav.extend_from_slice(&[0, 0]);
    wav
}

fn create_id3_prefixed_wav_bytes(with_picture: bool) -> Vec<u8> {
    let mut id3_tag = id3::Tag::new();
    id3_tag.set_title("Fallback WAV");

    if with_picture {
        id3_tag.add_frame(Id3Picture {
            mime_type: "image/png".to_string(),
            picture_type: Id3PictureType::CoverFront,
            description: "front".to_string(),
            data: vec![137, 80, 78, 71],
        });
    }

    let mut bytes = Vec::new();
    id3_tag
        .write_to(&mut bytes, Version::Id3v24)
        .expect("id3 tag should serialize");
    bytes.extend_from_slice(&minimal_wav_bytes());
    bytes
}

fn create_mp3_with_id3v2_and_gbk_id3v1_bytes() -> Vec<u8> {
    let mut id3_tag = id3::Tag::new();
    id3_tag.set_title("爱琴海");
    id3_tag.set_artist("周杰伦");
    id3_tag.set_album("太阳之子");

    let mut bytes = Vec::new();
    id3_tag
        .write_to(&mut bytes, Version::Id3v23)
        .expect("id3v2 tag should serialize");

    bytes.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
    bytes.extend(std::iter::repeat(0).take(413));

    let mut id3v1 = [0u8; 128];
    id3v1[..3].copy_from_slice(b"TAG");
    id3v1[3..9].copy_from_slice(&[0xB0, 0xAE, 0xC7, 0xD9, 0xBA, 0xA3]);
    id3v1[33..39].copy_from_slice(&[0xD6, 0xDC, 0xBD, 0xDC, 0xC2, 0xD7]);
    id3v1[63..71].copy_from_slice(&[0xCC, 0xAB, 0xD1, 0xF4, 0xD6, 0xAE, 0xD7, 0xD3]);
    bytes.extend_from_slice(&id3v1);

    bytes
}

fn create_mp3_with_non_ascii_id3_timestamp_bytes() -> Vec<u8> {
    let mut id3_tag = id3::Tag::new();
    id3_tag.set_title("Timestamp Demo");
    id3_tag.set_artist("Artist");
    id3_tag.add_frame(Frame::text("TDRC", "２０２４"));

    let mut bytes = Vec::new();
    id3_tag
        .write_to(&mut bytes, Version::Id3v24)
        .expect("id3v2 tag should serialize");
    bytes.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
    bytes.extend(std::iter::repeat(0).take(413));

    bytes
}

#[test]
fn prefers_id3v2_text_over_riff_info() {
    let mut riff = Tag::new(TagType::RiffInfo);
    riff.insert_text(ItemKey::TrackTitle, "RIFF Title".to_string());
    riff.insert_text(ItemKey::TrackArtist, "RIFF Artist".to_string());
    riff.insert_text(ItemKey::AlbumTitle, "RIFF Album".to_string());

    let mut id3 = Tag::new(TagType::Id3v2);
    id3.insert_text(ItemKey::TrackTitle, "ID3 Title".to_string());
    id3.insert_text(ItemKey::TrackArtist, "ID3 Artist".to_string());
    id3.insert_text(ItemKey::AlbumTitle, "ID3 Album".to_string());

    let metadata = extract_text_metadata(&make_tagged_file(vec![riff, id3]));

    assert_eq!(metadata.title.as_deref(), Some("ID3 Title"));
    assert_eq!(metadata.artist.as_deref(), Some("ID3 Artist"));
    assert_eq!(metadata.album.as_deref(), Some("ID3 Album"));
}

#[test]
fn falls_back_to_riff_info_text() {
    let mut riff = Tag::new(TagType::RiffInfo);
    riff.insert_text(ItemKey::TrackTitle, "Wave Title".to_string());
    riff.insert_text(ItemKey::TrackArtist, "Wave Artist".to_string());
    riff.insert_text(ItemKey::AlbumTitle, "Wave Album".to_string());

    let metadata = extract_text_metadata(&make_tagged_file(vec![riff]));

    assert_eq!(metadata.title.as_deref(), Some("Wave Title"));
    assert_eq!(metadata.artist.as_deref(), Some("Wave Artist"));
    assert_eq!(metadata.album.as_deref(), Some("Wave Album"));
}

#[test]
fn extracts_lyrics_from_comment_when_it_contains_lrc() {
    let mut id3 = Tag::new(TagType::Id3v2);
    id3.insert(TagItem::new(
        ItemKey::Comment,
        ItemValue::Text("[00:01.00]line one\n[00:02.00]line two".to_string()),
    ));

    let lyrics = extract_embedded_lyrics(&make_tagged_file(vec![id3]));

    assert_eq!(
        lyrics.as_deref(),
        Some("[00:01.00]line one\n[00:02.00]line two")
    );
}

#[test]
fn extracts_track_and_disc_numbers_from_detail_metadata() {
    let mut id3 = Tag::new(TagType::Id3v2);
    id3.insert_text(ItemKey::TrackNumber, "7".to_string());
    id3.insert_text(ItemKey::DiscNumber, "2".to_string());

    let metadata = extract_detail_metadata(&make_tagged_file(vec![id3]));

    assert_eq!(metadata.track_number.as_deref(), Some("7"));
    assert_eq!(metadata.disc_number.as_deref(), Some("2"));
}

#[test]
fn prefers_front_cover_picture() {
    let mut id3 = Tag::new(TagType::Id3v2);
    id3.push_picture(Picture::new_unchecked(
        PictureType::CoverBack,
        Some(MimeType::Jpeg),
        None,
        vec![1, 2, 3],
    ));

    let mut riff = Tag::new(TagType::RiffInfo);
    riff.push_picture(Picture::new_unchecked(
        PictureType::CoverFront,
        Some(MimeType::Png),
        None,
        vec![4, 5, 6],
    ));

    let tagged_file = make_tagged_file(vec![id3, riff]);
    let picture = find_embedded_picture(&tagged_file).expect("picture should exist");

    assert_eq!(picture.pic_type(), PictureType::CoverFront);
    assert_eq!(picture.data(), &[4, 5, 6]);
}

#[test]
fn reads_wav_with_leading_id3v2_header_via_fallback() {
    let temp_name = format!(
        "xianyu_id3_prefixed_{}.wav",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let temp_path = std::env::temp_dir().join(temp_name);

    fs::write(&temp_path, create_id3_prefixed_wav_bytes(false))
        .expect("temp wav should be written");

    let extension_only = Probe::open(&temp_path).expect("probe should open").read();
    assert!(extension_only.is_err());

    let tagged_file =
        read_tagged_file_from_path(&temp_path).expect("fallback parser should read the wav");
    assert_eq!(tagged_file.file_type(), FileType::Wav);

    let _ = fs::remove_file(temp_path);
}

#[test]
fn mp3_text_prefers_id3v2_over_id3v1_tail() {
    let temp_name = format!(
        "xianyu_id3v2_priority_{}.mp3",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let temp_path = std::env::temp_dir().join(temp_name);

    fs::write(&temp_path, create_mp3_with_id3v2_and_gbk_id3v1_bytes())
        .expect("temp mp3 should be written");

    let tagged_file =
        read_tagged_file_from_path_for_scan(&temp_path).expect("mp3 tags should be read");
    let metadata = extract_text_metadata(&tagged_file);

    assert_eq!(metadata.title.as_deref(), Some("爱琴海"));
    assert_eq!(metadata.artist.as_deref(), Some("周杰伦"));
    assert_eq!(metadata.album.as_deref(), Some("太阳之子"));

    let _ = fs::remove_file(temp_path);
}

#[test]
fn reads_mp3_text_when_id3_timestamp_contains_non_ascii_characters() {
    let temp_name = format!(
        "xianyu_bad_timestamp_{}.mp3",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let temp_path = std::env::temp_dir().join(temp_name);

    fs::write(&temp_path, create_mp3_with_non_ascii_id3_timestamp_bytes())
        .expect("temp mp3 should be written");

    let tagged_file = read_tagged_file_from_path_for_scan(&temp_path)
        .expect("fallback parser should ignore the invalid timestamp frame");
    let metadata = extract_text_metadata(&tagged_file);

    assert_eq!(metadata.title.as_deref(), Some("Timestamp Demo"));
    assert_eq!(metadata.artist.as_deref(), Some("Artist"));

    let _ = fs::remove_file(temp_path);
}

#[test]
fn scan_reader_skips_cover_art_for_wav_fallback() {
    let temp_name = format!(
        "xianyu_id3_prefixed_cover_{}.wav",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let temp_path = std::env::temp_dir().join(temp_name);

    fs::write(&temp_path, create_id3_prefixed_wav_bytes(true)).expect("temp wav should be written");

    let full_tagged_file =
        read_tagged_file_from_path(&temp_path).expect("full parser should retain pictures");
    let scan_tagged_file = read_tagged_file_from_path_for_scan(&temp_path)
        .expect("scan parser should still read text tags");

    assert!(find_embedded_picture(&full_tagged_file).is_some());
    assert!(find_embedded_picture(&scan_tagged_file).is_none());

    let _ = fs::remove_file(temp_path);
}

#[test]
fn repairs_gbk_misread_as_latin1() {
    // 「黑怕不怕黑」的 GBK 字节被按 Latin-1 逐字节映射后的样子（反馈日志原文）
    assert_eq!(repair_latin1_mojibake("ºÚÅÂ²»ÅÂºÚ"), "黑怕不怕黑");
    assert_eq!(clean_text("ºÚÅÂ²»ÅÂºÚ").as_deref(), Some("黑怕不怕黑"));
    // 「爱琴海」GBK: B0 AE C7 D9 BA A3
    assert_eq!(repair_latin1_mojibake("°®ÇÙº£"), "爱琴海");
}

#[test]
fn repairs_utf8_stored_in_latin1_field() {
    // 「爱」的 UTF-8 字节 E7 88 B1 被按 Latin-1 读成 ç + U+0088 + ±
    assert_eq!(repair_latin1_mojibake("ç\u{88}\u{B1}"), "爱");
}

#[test]
fn keeps_genuine_unicode_and_latin1_text() {
    // 真·Unicode 原样保留
    assert_eq!(repair_latin1_mojibake("周杰伦"), "周杰伦");
    assert_eq!(repair_latin1_mojibake("Hello"), "Hello");
    // 真 Latin-1：GBK 解不出（吐 U+FFFD）时保持原样
    assert_eq!(repair_latin1_mojibake("Café"), "Café");
    assert_eq!(repair_latin1_mojibake("Beyoncé"), "Beyoncé");
}

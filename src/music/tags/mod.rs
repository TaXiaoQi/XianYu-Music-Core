pub use id3::TagLike;
pub use lofty::config::ParseOptions;
pub use lofty::file::{FileType, TaggedFile, TaggedFileExt};
pub use lofty::picture::{MimeType, Picture, PictureType};
pub use lofty::probe::Probe;
pub use lofty::properties::FileProperties;
pub use lofty::tag::{Accessor, ItemKey, ItemValue, Tag, TagItem, TagType};
pub use std::fs::File;
pub use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
pub use std::path::Path;

mod salvage;
mod transactional;
mod write;
pub use transactional::edit_tags;

use salvage::*;
pub use write::*;
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct TagTextMetadata {
    // TagTextMetadata
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct TagDetailMetadata {
    // TagDetailMetadata
    pub genre: Option<String>,
    pub year: Option<String>,
    pub track_number: Option<String>,
    pub disc_number: Option<String>,
    pub comment: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedLyricsMatch {
    // EmbeddedLyricsMatch
    pub tag_type: TagType,
    pub item_key: ItemKey,
    pub description: String,
    pub text: String,
}

pub fn read_tagged_file_from_path(path: &Path) -> lofty::error::Result<TaggedFile> {
    read_tagged_file_from_path_with_cover_mode(path, true)
}

pub fn read_tagged_file_from_path_for_scan(path: &Path) -> lofty::error::Result<TaggedFile> {
    read_tagged_file_from_path_with_cover_mode(path, false)
}

fn read_tagged_file_from_path_with_cover_mode(
    path: &Path,
    read_cover_art: bool,
) -> lofty::error::Result<TaggedFile> {
    let options = ParseOptions::new().read_cover_art(read_cover_art);

    // QMC 加密文件（mflac/mgg/qmc0 等）需要先解密再解析标签，
    // 否则 lofty 拿到的是密文，无法识别格式和读取元数据。
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        if crate::player::qmc2::is_qmc_extension(ext) {
            if let Some(tagged) = read_qmc_tagged_file(path, options) {
                return Ok(tagged);
            }
            // 解密失败时回落到直接读（仍可能成功读出部分标签）
        }
    }

    match Probe::open(path)?
        .guess_file_type()?
        .options(options)
        .read()
    {
        Ok(mut tagged_file) => {
            prefer_leading_id3v2_text(path, &mut tagged_file);
            Ok(tagged_file)
        }
        Err(original_err) if is_wav_path(path) => {
            read_salvaged_wav_tags(path, read_cover_art).map_err(|_| original_err)
        }
        Err(original_err) if is_mpeg_path(path) => {
            read_salvaged_id3_tags(path, read_cover_art).map_err(|_| original_err)
        }
        Err(original_err) if is_bad_timestamp_error(&original_err) => {
            read_salvaged_id3_tags(path, read_cover_art).map_err(|_| original_err)
        }
        Err(original_err) => Err(original_err),
    }
}

/// 将 QMC 加密文件解密后交给 lofty 读取标签。
/// 先尝试流式解密读取器（内存效率高），按解密后格式提示文件类型。
pub fn extract_text_metadata<T>(tagged_file: &T) -> TagTextMetadata
where
    T: TaggedFileExt + ?Sized,
{
    let mut metadata = TagTextMetadata::default();

    for tag in ordered_tags(tagged_file) {
        if metadata.title.is_none() {
            metadata.title = read_title(tag);
        }

        if metadata.artist.is_none() {
            metadata.artist = read_artist(tag);
        }

        if metadata.album.is_none() {
            metadata.album = read_album(tag);
        }

        if metadata.album_artist.is_none() {
            metadata.album_artist = read_album_artist(tag);
        }

        if metadata.title.is_some()
            && metadata.artist.is_some()
            && metadata.album.is_some()
            && metadata.album_artist.is_some()
        {
            break;
        }
    }

    metadata
}

pub fn extract_detail_metadata<T>(tagged_file: &T) -> TagDetailMetadata
where
    T: TaggedFileExt + ?Sized,
{
    let mut metadata = TagDetailMetadata::default();

    for tag in ordered_tags(tagged_file) {
        if metadata.genre.is_none() {
            metadata.genre = tag
                .genre()
                .as_deref()
                .and_then(clean_text)
                .or_else(|| read_tag_text(tag, &[], &["GENRE", "TCON", "IGNR"]));
        }

        if metadata.year.is_none() {
            metadata.year = tag
                .get_string(&ItemKey::RecordingDate)
                .and_then(clean_text)
                .or_else(|| read_tag_text(tag, &[], &["DATE", "YEAR", "TYER", "TDRC", "ICRD"]));
        }

        if metadata.track_number.is_none() {
            metadata.track_number = tag.track().map(|value| value.to_string()).or_else(|| {
                read_tag_text(
                    tag,
                    &[ItemKey::TrackNumber],
                    &["TRACKNUMBER", "TRCK", "TRACK", "ITRK", "IPRT"],
                )
            });
        }

        if metadata.disc_number.is_none() {
            metadata.disc_number = tag.disk().map(|value| value.to_string()).or_else(|| {
                read_tag_text(
                    tag,
                    &[ItemKey::DiscNumber],
                    &["DISCNUMBER", "DISC", "DISK", "TPOS"],
                )
            });
        }

        if metadata.comment.is_none() {
            metadata.comment = tag
                .get_string(&ItemKey::Comment)
                .and_then(clean_text)
                .or_else(|| {
                    tag.items().find_map(|item| match item.key() {
                        ItemKey::Comment | ItemKey::Description => item_text(item),
                        ItemKey::Unknown(key)
                            if matches!(
                                key.to_ascii_uppercase().as_str(),
                                "COMMENT" | "COMMENTS" | "DESCRIPTION"
                            ) =>
                        {
                            item_text(item)
                        }
                        _ => None,
                    })
                });
        }

        if metadata.genre.is_some()
            && metadata.year.is_some()
            && metadata.track_number.is_some()
            && metadata.disc_number.is_some()
            && metadata.comment.is_some()
        {
            break;
        }
    }

    metadata
}

pub fn extract_embedded_lyrics<T>(tagged_file: &T) -> Option<String>
where
    T: TaggedFileExt + ?Sized,
{
    extract_embedded_lyrics_match(tagged_file).map(|lyrics_match| lyrics_match.text)
}

pub fn extract_embedded_lyrics_match<T>(tagged_file: &T) -> Option<EmbeddedLyricsMatch>
where
    T: TaggedFileExt + ?Sized,
{
    let tags = ordered_tags(tagged_file);

    for tag in &tags {
        if let Some(lyrics) = tag.get_string(&ItemKey::Lyrics).and_then(clean_text) {
            return Some(EmbeddedLyricsMatch {
                tag_type: tag.tag_type(),
                item_key: ItemKey::Lyrics,
                description: String::new(),
                text: lyrics,
            });
        }
    }

    for tag in &tags {
        for item in tag.items() {
            let Some(text) = item_text(item) else {
                continue;
            };

            let is_explicit_lyrics_field = match item.key() {
                ItemKey::Comment | ItemKey::Description => true,
                ItemKey::Unknown(key) => looks_like_lyrics_key(key),
                _ => false,
            } || looks_like_lyrics_description(item.description());

            if is_explicit_lyrics_field && seems_like_lyrics_text(&text) {
                return Some(EmbeddedLyricsMatch {
                    tag_type: tag.tag_type(),
                    item_key: item.key().clone(),
                    description: item.description().to_string(),
                    text,
                });
            }
        }
    }

    for tag in &tags {
        for item in tag.items() {
            let Some(text) = item_text(item) else {
                continue;
            };

            if contains_lrc_timestamp(&text) {
                return Some(EmbeddedLyricsMatch {
                    tag_type: tag.tag_type(),
                    item_key: item.key().clone(),
                    description: item.description().to_string(),
                    text,
                });
            }
        }
    }

    None
}

pub fn find_embedded_picture<T>(tagged_file: &T) -> Option<&Picture>
where
    T: TaggedFileExt + ?Sized,
{
    let tags = ordered_tags(tagged_file);

    for tag in &tags {
        if let Some(picture) = tag
            .pictures()
            .iter()
            .find(|picture| picture.pic_type() == PictureType::CoverFront)
        {
            return Some(picture);
        }
    }

    for tag in &tags {
        if let Some(picture) = tag.pictures().first() {
            return Some(picture);
        }
    }

    None
}

pub fn find_embedded_artist_picture<T>(tagged_file: &T) -> Option<&Picture>
where
    T: TaggedFileExt + ?Sized,
{
    let tags = ordered_tags(tagged_file);

    for tag in &tags {
        if let Some(picture) = tag
            .pictures()
            .iter()
            .find(|picture| picture.pic_type() == PictureType::Artist)
        {
            return Some(picture);
        }
    }

    None
}

pub fn contains_lrc_timestamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0usize;

    while index < bytes.len() {
        if bytes[index] == b'[' {
            let mut cursor = index + 1;
            let mut minutes_digits = 0usize;

            while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                minutes_digits += 1;
                cursor += 1;
            }

            if minutes_digits > 0 && cursor < bytes.len() && bytes[cursor] == b':' {
                cursor += 1;

                if cursor + 1 < bytes.len()
                    && bytes[cursor].is_ascii_digit()
                    && bytes[cursor + 1].is_ascii_digit()
                {
                    cursor += 2;

                    if cursor < bytes.len() && bytes[cursor] == b'.' {
                        cursor += 1;
                        let mut fraction_digits = 0usize;
                        while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                            fraction_digits += 1;
                            cursor += 1;
                        }

                        if fraction_digits > 0 && cursor < bytes.len() && bytes[cursor] == b']' {
                            return true;
                        }
                    } else if cursor < bytes.len() && bytes[cursor] == b']' {
                        return true;
                    }
                }
            }
        }

        index += 1;
    }

    false
}

pub fn ordered_tags<T>(tagged_file: &T) -> Vec<&Tag>
where
    T: TaggedFileExt + ?Sized,
{
    let mut tags = Vec::new();

    push_unique_tag(&mut tags, tagged_file.tag(TagType::Id3v2));
    push_unique_tag(&mut tags, tagged_file.primary_tag());
    push_unique_tag(&mut tags, tagged_file.tag(TagType::RiffInfo));

    for tag in tagged_file.tags() {
        push_unique_tag(&mut tags, Some(tag));
    }

    tags
}

pub fn push_unique_tag<'a>(tags: &mut Vec<&'a Tag>, candidate: Option<&'a Tag>) {
    let Some(candidate) = candidate else {
        return;
    };

    if !tags
        .iter()
        .any(|existing| std::ptr::eq(*existing, candidate))
    {
        tags.push(candidate);
    }
}

pub fn read_title(tag: &Tag) -> Option<String> {
    tag.title()
        .as_deref()
        .and_then(clean_text)
        .or_else(|| read_tag_text(tag, &[ItemKey::TrackTitle], &["TITLE", "INAM"]))
}

pub fn read_artist(tag: &Tag) -> Option<String> {
    tag.artist().as_deref().and_then(clean_text).or_else(|| {
        read_tag_text(
            tag,
            &[
                ItemKey::TrackArtist,
                ItemKey::AlbumArtist,
                ItemKey::Performer,
                ItemKey::Composer,
            ],
            &["ARTIST", "IART", "AUTHOR"],
        )
    })
}

pub fn read_album(tag: &Tag) -> Option<String> {
    tag.album().as_deref().and_then(clean_text).or_else(|| {
        read_tag_text(
            tag,
            &[ItemKey::AlbumTitle, ItemKey::OriginalAlbumTitle],
            &["ALBUM", "IPRD"],
        )
    })
}

pub fn read_album_artist(tag: &Tag) -> Option<String> {
    read_tag_text(
        tag,
        &[
            ItemKey::AlbumArtist,
            ItemKey::TrackArtist,
            ItemKey::Performer,
        ],
        &["ALBUMARTIST", "ALBUM ARTIST", "TPE2", "IART"],
    )
}

pub fn read_tag_text(tag: &Tag, keys: &[ItemKey], unknown_keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(text) = tag.get_string(key).and_then(clean_text) {
            return Some(text);
        }
    }

    tag.items().find_map(|item| match item.key() {
        ItemKey::Unknown(key)
            if unknown_keys
                .iter()
                .any(|candidate| key.eq_ignore_ascii_case(candidate)) =>
        {
            item_text(item)
        }
        _ => None,
    })
}

pub fn item_text(item: &TagItem) -> Option<String> {
    item.value()
        .text()
        .or_else(|| item.value().locator())
        .and_then(clean_text)
}

pub fn clean_text(value: &str) -> Option<String> {
    let trimmed = value.trim_matches('\0').trim();
    (!trimmed.is_empty()).then(|| repair_latin1_mojibake(trimmed).into_owned())
}

/// 修复被按 Latin-1 误读的中文标签乱码（如「ºÚÅÂ²»ÅÂºÚ」→「黑怕不怕黑」）。
/// 老式中文打轨器常把 GBK 字节写进 ID3v2.3 的编码字节 0（ISO-8859-1）或
/// ID3v1 定长字段，解析端逐字节映射成 Latin-1 字符后即成乱码。判定与修复：
/// 1. 纯 ASCII 或含超出 Latin-1 范围的字符 → 真·Unicode，原样返回；
/// 2. 字节序列恰为合法 UTF-8 → 打轨器把 UTF-8 塞进了 Latin-1 字段，按
///    UTF-8 还原（如「ç\u{88}\u{B1}」→「爱」）；
/// 3. 其余含高位字节的按 GBK 解码，仅当无替换符（encoding_rs 对非法序列
///    吐 U+FFFD）且结果含 CJK 字符才采用，避免「Café」「Beyoncé」这类
///    真 Latin-1 文本被误转（法语/西语老标签理论上存在被误转的边角，
///    中文库里 GBK 乱码的量级远大于此，取舍与 decode_riff_info_text 一致）。
pub fn repair_latin1_mojibake(value: &str) -> std::borrow::Cow<'_, str> {
    if value.is_ascii() {
        return std::borrow::Cow::Borrowed(value);
    }
    let mut bytes = Vec::with_capacity(value.len());
    for ch in value.chars() {
        let code = ch as u32;
        if code > 0xFF {
            // 真·Unicode（中文/日文/emoji 等），不是 Latin-1 误读
            return std::borrow::Cow::Borrowed(value);
        }
        bytes.push(code as u8);
    }
    if let Ok(s) = std::str::from_utf8(&bytes) {
        return std::borrow::Cow::Owned(s.to_string());
    }
    if bytes.iter().any(|&b| b >= 0x81) {
        // 不走带 BOM 嗅探的 decode()：GBK 首对字节恰为 FF FE 时会被误判成 UTF-16
        let (decoded, had_errors) = encoding_rs::GBK.decode_without_bom_handling(&bytes);
        if !had_errors && decoded.chars().any(is_cjk_char) {
            return std::borrow::Cow::Owned(decoded.into_owned());
        }
    }
    std::borrow::Cow::Borrowed(value)
}

fn is_cjk_char(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF   // 假名
        | 0x3400..=0x4DBF // CJK 扩展 A
        | 0x4E00..=0x9FFF // CJK 统一表意
        | 0xAC00..=0xD7AF // 谚文
        | 0xF900..=0xFAFF // CJK 兼容表意
        | 0xFF00..=0xFFEF // 全角字符
    )
}

pub fn looks_like_lyrics_key(raw_key: &str) -> bool {
    matches!(
        raw_key.to_ascii_uppercase().as_str(),
        "LYRICS" | "LYRIC" | "LRC" | "KLYRIC" | "UNSYNCEDLYRICS" | "SYNCEDLYRICS"
    )
}

pub fn looks_like_lyrics_description(description: &str) -> bool {
    let normalized = description.trim().to_ascii_uppercase();
    !normalized.is_empty() && (normalized.contains("LYRIC") || normalized.contains("LRC"))
}

pub fn seems_like_lyrics_text(text: &str) -> bool {
    contains_lrc_timestamp(text) || text.lines().filter(|line| !line.trim().is_empty()).count() >= 2
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;

use crate::music::lyric_formats::{
    decrypt_qrc_hex, parse_eslrc, parse_lys, parse_qrc, parse_yrc, LyricLine as SourceLine,
};
use regex::Regex;
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

mod io;
mod lx_convert;
mod lyric_boundary;
mod lyric_encrypted;
mod parse;
mod semantic;
mod tracks;
mod types;

pub use lyric_boundary::normalize_line_boundaries;

pub use crate::music::lyrics_codec::decode_lyrics_file_bytes;
pub use io::{
    get_song_lyrics, get_song_lyrics_for_edit, get_song_lyrics_payload, read_lyrics_file,
    save_song_lyrics,
};
pub use lx_convert::*;
pub use lyric_encrypted::lyric_looks_encrypted;
pub use parse::*;
pub use semantic::*;
pub use tracks::*;
pub use types::*;

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;

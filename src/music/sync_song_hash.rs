//! 歌单同步 song_hash 回退式比较键（单点实现）。
//!
//! 移植自 Server `server/src/handlers/sync_merge.rs:227-314` 的
//! `song_diff_key` / `recompute_diff_key` / `fallback_is_online`，
//! 与桌面端 `src/services/domain/playlistSyncSong.ts` 的
//! `isOnlineSong` / `buildSongHashEntry`（客户端基准）对齐。
//!
//! 协议规则（三端一致）：
//! - 客户端 `song_hash` 为合法 32 位小写 hex 且与服务端重算一致 → 采用；
//! - 重算不一致 → 以服务端重算为准；无法重算 → 保留客户端值；
//! - 无 / 非法 hash → 回退：在线曲目 `md5(path)`，本地 `md5("{title|name}|{artist}|local")`。
//!
//! 在线判定（`fallback_is_online`）：`source_type` 为 remote/plugin，
//! 或 path 前缀为 `remote://` / `lx://` / `plugin://` / `http://` / `https://`。

use serde_json::Value;

/// path 是否为在线同步路径（与桌面 isOnlineSong 的协议前缀清单一致）。
pub fn is_online_sync_path(path: &str) -> bool {
    path.starts_with("remote://")
        || path.starts_with("lx://")
        || path.starts_with("plugin://")
        || path.starts_with("http://")
        || path.starts_with("https://")
}

/// 结合 source_type 与 path 的在线判定（Server fallback_is_online 移植）。
pub fn fallback_is_online(source_type: Option<&str>, path: &str) -> bool {
    matches!(source_type, Some("remote") | Some("plugin")) || is_online_sync_path(path)
}

/// song_hash 合法形态：32 位小写 hex（md5 输出）。
pub fn is_valid_song_hash_format(h: &str) -> bool {
    h.len() == 32
        && h.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn md5_hex(text: &str) -> String {
    md5_hex_parts(&[text.as_bytes()])
}

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

fn md5_hex_parts(parts: &[&[u8]]) -> String {
    let mut ctx = md5::Context::new();
    for part in parts {
        ctx.consume(part);
    }
    let digest = ctx.compute();
    let mut out = String::with_capacity(32);
    for b in digest.0 {
        out.push(HEX_DIGITS[(b >> 4) as usize] as char);
        out.push(HEX_DIGITS[(b & 0x0f) as usize] as char);
    }
    out
}

fn first_non_empty_str<'a>(song: &'a Value, keys: &[&str]) -> &'a str {
    for k in keys {
        if let Some(s) = song.get(*k).and_then(Value::as_str) {
            if !s.is_empty() {
                return s;
            }
        }
    }
    ""
}

/// 服务端复刻客户端 fallback 算法重算比较键。
/// 返回 None 表示输入不足以重算（无 path 且无 title/name，无法判定归属）。
pub fn recompute_diff_key(song: &Value) -> Option<String> {
    let path = song.get("path").and_then(Value::as_str).unwrap_or("");
    if !path.is_empty() && fallback_is_online(song.get("source_type").and_then(Value::as_str), path)
    {
        return Some(md5_hex(path));
    }
    let name = first_non_empty_str(song, &["title", "name"]);
    if name.is_empty() {
        return None;
    }
    let artist = song.get("artist").and_then(Value::as_str).unwrap_or("");
    Some(md5_hex_parts(&[
        name.as_bytes(),
        b"|",
        artist.as_bytes(),
        b"|local",
    ]))
}

/// 歌单同步比较键单点：优先校验客户端 song_hash，失败则回退重算。
///
/// 无 / 非法 song_hash 时走与旧行为一致的兜底（无 title 时仍产出
/// `md5("|artist|local")`，避免空键导致去重串桶）。
pub fn song_diff_key(song: &Value) -> String {
    if let Some(h) = song
        .get("song_hash")
        .and_then(Value::as_str)
        .filter(|h| !h.is_empty())
    {
        if !is_valid_song_hash_format(h) {
            // hash 格式非法 → 忽略客户端值
        } else {
            return match recompute_diff_key(song) {
                Some(server_key) if server_key == h => h.to_string(),
                Some(server_key) => server_key,
                None => h.to_string(),
            };
        }
    }
    recompute_diff_key(song).unwrap_or_else(|| {
        let artist = song.get("artist").and_then(Value::as_str).unwrap_or("");
        md5_hex_parts(&[b"|", artist.as_bytes(), b"|local"])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn md5_matches_known_vectors() {
        assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
    }

    #[test]
    fn song_diff_key_accepts_matching_client_hash() {
        let song = json!({"path": "lx://wy/1", "song_hash": md5_hex("lx://wy/1")});
        assert_eq!(song_diff_key(&song), md5_hex("lx://wy/1"));
    }

    #[test]
    fn song_diff_key_mismatch_prefers_server_recompute() {
        let bogus = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let song = json!({"path": "lx://wy/1", "song_hash": bogus});
        assert_eq!(song_diff_key(&song), md5_hex("lx://wy/1"));

        let song2 = json!({"title": "Song", "artist": "A", "song_hash": bogus});
        assert_eq!(song_diff_key(&song2), md5_hex("Song|A|local"));
    }

    #[test]
    fn song_diff_key_rejects_invalid_hash_format() {
        for bad in [
            "client-hash",
            "ABCDEF0123456789ABCDEF0123456789",
            "abc123",
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        ] {
            let song = json!({"path": "lx://wy/1", "song_hash": bad});
            assert_eq!(song_diff_key(&song), md5_hex("lx://wy/1"), "bad={}", bad);
        }
    }

    #[test]
    fn song_diff_key_keeps_client_hash_when_unverifiable() {
        let h = "0123456789abcdef0123456789abcdef";
        let song = json!({"artist": "A", "song_hash": h});
        assert_eq!(song_diff_key(&song), h);
    }

    #[test]
    fn is_valid_song_hash_format_cases() {
        assert!(is_valid_song_hash_format(
            "0123456789abcdef0123456789abcdef"
        ));
        assert!(!is_valid_song_hash_format(
            "0123456789ABCDEF0123456789ABCDEF"
        ));
        assert!(!is_valid_song_hash_format(
            "0123456789abcdef0123456789abcde"
        ));
        assert!(!is_valid_song_hash_format(
            "0123456789abcdef0123456789abcdef0"
        ));
        assert!(!is_valid_song_hash_format(
            "0123456789abcdef0123456789abcdeg"
        ));
        assert!(!is_valid_song_hash_format(""));
    }

    #[test]
    fn song_diff_key_online_falls_back_to_path_md5() {
        let song = json!({"path": "lx://wy/1", "syncType": "online"});
        assert_eq!(song_diff_key(&song), md5_hex("lx://wy/1"));
        let song2 = json!({"source_type": "remote", "path": "remote://a"});
        assert_eq!(song_diff_key(&song2), md5_hex("remote://a"));
        let song3 = json!({"path": "https://example.com/a.mp3"});
        assert_eq!(song_diff_key(&song3), md5_hex("https://example.com/a.mp3"));
    }

    #[test]
    fn song_diff_key_local_falls_back_to_name_artist() {
        let song = json!({"path": "C:/m/f.mp3", "title": "Song", "name": "Song", "artist": "A"});
        assert_eq!(song_diff_key(&song), md5_hex("Song|A|local"));
        let song2 = json!({"path": "C:/m/f.mp3", "title": "", "name": "Song2", "artist": ""});
        assert_eq!(song_diff_key(&song2), md5_hex("Song2||local"));
    }

    #[test]
    fn is_online_sync_path_prefixes() {
        for p in [
            "remote://a",
            "lx://wy/1",
            "plugin://kw/2",
            "http://x/y",
            "https://x/y",
        ] {
            assert!(is_online_sync_path(p), "{}", p);
        }
        for p in ["C:/m/f.mp3", "/home/a.flac", "local://x", ""] {
            assert!(!is_online_sync_path(p), "{}", p);
        }
    }

    #[test]
    fn no_hash_no_title_uses_empty_name_bucket() {
        let song = json!({"artist": "A"});
        assert_eq!(song_diff_key(&song), md5_hex("|A|local"));
    }
}

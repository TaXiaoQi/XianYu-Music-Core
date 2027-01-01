//! 曲库五段数据单次加载（bundle）+ 二进制快照落盘。
//!
//! - `load_bundle`：同一连接（调用方共享）一次性查齐 songs/folders/artists/
//!   albums/hierarchy 五份 JSON 并计算内容指纹，替代 5 次 FFI 往返；
//! - `write_snapshot`：把五段 JSON + 指纹写入紧凑二进制容器（原子换名），
//!   Dart 冷启动直接读文件并在后台 isolate 解码，主线程零 JSON 解析；
//! - 快照是派生只读缓存，内容指纹不一致时调用方回退 DB 结果并重写。

use crate::error::CoreError;
use crate::music::library::{
    get_library_album_catalog, get_library_artist_catalog, get_library_folders,
    get_library_hierarchy, get_library_songs_cached,
};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SNAPSHOT_MAGIC: &[u8; 8] = b"XYLIBS01";
const SNAPSHOT_VERSION: u32 = 1;
const SECTION_COUNT: usize = 5;

/// 五段曲库 JSON 的内容指纹：长度前缀 + 字节喂 SHA-256。
pub fn hash_parts(parts: &[String]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    hex::encode(hasher.finalize())
}

/// 查询曲库五段 JSON 并返回 `(parts, hash)`。
pub fn load_bundle(conn: &Connection) -> Result<(Vec<String>, String), CoreError> {
    let songs = get_library_songs_cached(conn)?;
    let folders = get_library_folders(conn)?;
    let artists = get_library_artist_catalog(conn)?;
    let albums = get_library_album_catalog(conn)?;
    let hierarchy = get_library_hierarchy(conn)?;
    let parts = vec![
        serde_json::to_string(&songs).map_err(|e| e.to_string())?,
        serde_json::to_string(&folders).map_err(|e| e.to_string())?,
        serde_json::to_string(&artists).map_err(|e| e.to_string())?,
        serde_json::to_string(&albums).map_err(|e| e.to_string())?,
        serde_json::to_string(&hierarchy).map_err(|e| e.to_string())?,
    ];
    let hash = hash_parts(&parts);
    Ok((parts, hash))
}

fn temp_sibling_of(path: &Path) -> std::path::PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    path.with_file_name(format!("{name}.{nonce}.tmp"))
}

/// 序列化为快照二进制负载：magic + version + hash + 五段长度前缀 UTF-8。
pub fn encode_snapshot(parts: &[String], hash: &str) -> Result<Vec<u8>, CoreError> {
    if parts.len() != SECTION_COUNT {
        return Err(format!("快照段数必须为 {SECTION_COUNT}").into());
    }
    let total: usize = parts.iter().map(|p| p.len() + 8).sum::<usize>() + 16 + hash.len();
    let mut buf = Vec::with_capacity(total);
    buf.extend_from_slice(SNAPSHOT_MAGIC);
    buf.extend_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
    let hash_bytes = hash.as_bytes();
    buf.extend_from_slice(&(hash_bytes.len() as u32).to_le_bytes());
    buf.extend_from_slice(hash_bytes);
    for part in parts {
        buf.extend_from_slice(&(part.len() as u64).to_le_bytes());
        buf.extend_from_slice(part.as_bytes());
    }
    Ok(buf)
}

/// 解析快照二进制负载并校验 magic/version/指纹；任何异常都返回错误由调用方回退 DB。
pub fn decode_snapshot(bytes: &[u8]) -> Result<(Vec<String>, String), CoreError> {
    let mut pos = 0usize;
    let take = |pos: &mut usize, n: usize| -> Result<&[u8], CoreError> {
        let end = pos.checked_add(n).ok_or("快照越界")?;
        if end > bytes.len() {
            return Err("快照数据不完整".into());
        }
        let slice = &bytes[*pos..end];
        *pos = end;
        Ok(slice)
    };
    if take(&mut pos, 8)? != SNAPSHOT_MAGIC {
        return Err("快照 magic 不匹配".into());
    }
    let version = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap_or([0; 4]));
    if version != SNAPSHOT_VERSION {
        return Err(format!("快照版本不受支持: {version}").into());
    }
    let hash_len = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap_or([0; 4])) as usize;
    let hash = String::from_utf8(take(&mut pos, hash_len)?.to_vec()).map_err(|e| e.to_string())?;
    let mut parts = Vec::with_capacity(SECTION_COUNT);
    for _ in 0..SECTION_COUNT {
        let len = u64::from_le_bytes(
            take(&mut pos, 8)?
                .try_into()
                .map_err(|_| "快照长度字段损坏")?,
        ) as usize;
        let slice = take(&mut pos, len)?;
        let text = String::from_utf8(slice.to_vec()).map_err(|e| e.to_string())?;
        parts.push(text);
    }
    if pos != bytes.len() {
        return Err("快照尾部存在多余数据".into());
    }
    if hash_parts(&parts) != hash {
        return Err("快照指纹校验失败".into());
    }
    Ok((parts, hash))
}

/// 原子写入快照：同目录临时文件 + rename；失败清理临时文件。
pub fn write_snapshot(path: &Path, parts: &[String], hash: &str) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let payload = encode_snapshot(parts, hash)?;
    let tmp = temp_sibling_of(path);
    if let Err(e) = fs::write(&tmp, &payload) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string().into());
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string().into());
    }
    Ok(())
}

/// 读取并校验快照文件。
pub fn read_snapshot(path: &Path) -> Result<(Vec<String>, String), CoreError> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    decode_snapshot(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_roundtrip_and_tamper_rejection() {
        let parts = vec![
            "[{\"path\":\"/a.flac\"}]".to_string(),
            "[{\"path\":\"/music\"}]".to_string(),
            "[]".to_string(),
            "[]".to_string(),
            "[]".to_string(),
        ];
        let hash = hash_parts(&parts);
        let dir = std::env::temp_dir().join("xianyu_library_snapshot_test");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("snapshot.bin");
        write_snapshot(&path, &parts, &hash).unwrap();
        let (decoded, decoded_hash) = read_snapshot(&path).unwrap();
        assert_eq!(decoded, parts);
        assert_eq!(decoded_hash, hash);

        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        assert!(decode_snapshot(&bytes).is_err());
        let _ = fs::remove_file(&path);
    }
}

//! 网盘缓存索引/范围搜索的本地关键词过滤单点。
//!
//! 语义逐条对齐两端同名实现：
//! - 桌面 `XianYu-Music-Desktop/src/services/cloud/cloudScopedQuery.ts` 的
//!   `filterCachedAudio`（非目录 + CloudFile.isAudio + 文件名 contains 忽略大小写）。
//! - 移动端 `XianYu-Music-Mobile/lib/src/cloud/cloud_scoped_query.dart` 的
//!   `filterCachedAudio`（同上，CloudFile.isAudio 见 cloud_types.dart）。
//!
//! 端上运行时仍保留本地实现（Dart 高频调用、桌面 TS 零成本），本模块为
//! 防漂移单点：两端行为差异点通过 `tests/fixtures/scoped_query_vectors.json`
//! 锁定，`UPDATE_FIXTURES=1` 重新生成后需同步拷贝到两端 fixture 目录。

/// 端上 `CloudFile.isAudio` 使用的 19 项清单（桌面 cloudTypes.ts `audioExts`
/// fallback / 移动端与 Watch cloud_types.dart `audioExts`）。
///
/// 与 `music::utils::AUDIO_EXTENSIONS_UNION`（21 项）的关系：该并集额外包含
/// `webm` / `mp4`（来自桌面 backupImportParse 等本地文件场景）。网盘浏览两端
/// 清单均不含这两项，为保持两端语义逐条对齐，此处按 19 项收敛；差异点在
/// fixture 的 `is_audio_name_vectors` 中以 `clip.webm` 向量锁定。
pub const CLOUD_AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "m4a", "aac", "ogg", "ape", "dsf", "dff", "wma", "opus", "aiff", "aif",
    "alac", "wv", "tak", "tta", "ac3", "dts",
];

/// 轻量云盘文件条目：仅过滤判定所需字段（桌面/移动端 CloudFile 的子集）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedCloudFile {
    pub id: String,
    pub name: String,
    pub is_dir: bool,
}

impl ScopedCloudFile {
    pub fn new(id: &str, name: &str, is_dir: bool) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            is_dir,
        }
    }
}

/// 文件名是否为网盘音频条目（对齐两端 `CloudFile.isAudio`）：
/// 小写化后取最后一个 `.` 之后的扩展名判等；无点或以点结尾为 false；
/// 隐藏文件形态 `.mp3`（dot == 0）与两端行为一致，视为音频。
pub fn is_cloud_audio_name(name: &str) -> bool {
    let n = name.to_lowercase();
    match n.rfind('.') {
        None => false,
        Some(dot) if dot == n.len() - 1 => false,
        Some(dot) => CLOUD_AUDIO_EXTENSIONS.contains(&&n[dot + 1..]),
    }
}

/// 缓存索引条目的本地关键词过滤（两端 `filterCachedAudio` 同名语义）：
/// keyword trim + 小写化后为空返回空列表；否则保留
/// 非目录、音频扩展名、文件名（小写化）contains 关键词的条目。
pub fn filter_cached_audio<'a>(
    files: &'a [ScopedCloudFile],
    keyword: &str,
) -> Vec<&'a ScopedCloudFile> {
    let kw = keyword.trim().to_lowercase();
    if kw.is_empty() {
        return Vec::new();
    }
    files
        .iter()
        .filter(|f| {
            !f.is_dir && is_cloud_audio_name(&f.name) && f.name.to_lowercase().contains(&kw)
        })
        .collect()
}

/// JSON 版本 filterCachedAudio：兼容桌面 CloudFile JSON（id/name/isDir 或 is_dir）；
/// 保留原始对象字段，过滤规则完全复用 [is_cloud_audio_name]。
pub fn filter_cached_audio_json(
    files_json: &str,
    keyword: &str,
) -> Result<String, crate::error::CoreError> {
    let files: Vec<serde_json::Value> = serde_json::from_str(files_json)
        .map_err(|e| format!("scoped_query files_json 解析失败: {e}"))?;
    let kw = keyword.trim().to_lowercase();
    if kw.is_empty() {
        return Ok("[]".to_string());
    }
    let mut out = Vec::new();
    for file in files {
        let Some(obj) = file.as_object() else {
            continue;
        };
        let is_dir = obj
            .get("isDir")
            .or_else(|| obj.get("is_dir"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let name = obj
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if !is_dir && is_cloud_audio_name(name) && name.to_lowercase().contains(&kw) {
            out.push(file);
        }
    }
    serde_json::to_string(&out).map_err(|e| format!("scoped_query 序列化失败: {e}").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_audio_清单与两端CloudFile一致() {
        assert_eq!(CLOUD_AUDIO_EXTENSIONS.len(), 19);
        // Core utils 并集多出的 webm/mp4 不在网盘清单内（两端已锁差异点）。
        assert!(!CLOUD_AUDIO_EXTENSIONS.contains(&"webm"));
        assert!(!CLOUD_AUDIO_EXTENSIONS.contains(&"mp4"));
    }

    #[test]
    fn is_audio_大小写与边界() {
        assert!(is_cloud_audio_name("Song One.mp3"));
        assert!(is_cloud_audio_name("TRACK.MP3"));
        assert!(is_cloud_audio_name("a.b.mp3")); // 多扩展名取最后一段
        assert!(is_cloud_audio_name(".mp3")); // 隐藏文件形态，两端均为 true
        assert!(!is_cloud_audio_name("name.")); // 以点结尾
        assert!(!is_cloud_audio_name("noext"));
        assert!(!is_cloud_audio_name(""));
        assert!(!is_cloud_audio_name("clip.webm")); // 与 AUDIO_EXTENSIONS_UNION 的差异点
        assert!(is_cloud_audio_name("华语歌曲.flac")); // 中文文件名
    }

    #[test]
    fn filter_大小写不敏感且排除目录与非音频() {
        let files = vec![
            ScopedCloudFile::new("a", "Song One.mp3", false),
            ScopedCloudFile::new("b", "song two.FLAC", false),
            ScopedCloudFile::new("c", "song dir", true),
            ScopedCloudFile::new("d", "note.txt", false),
            ScopedCloudFile::new("e", "unrelated.mp3", false),
        ];
        let out = filter_cached_audio(&files, "SONG");
        let mut ids: Vec<&str> = out.iter().map(|f| f.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, vec!["a", "b"]);
    }

    #[test]
    fn filter_关键词为空返回空() {
        let files = vec![ScopedCloudFile::new("a", "song.mp3", false)];
        assert!(filter_cached_audio(&files, "").is_empty());
        assert!(filter_cached_audio(&files, "   ").is_empty());
    }

    #[test]
    fn filter_中文关键词() {
        let files = vec![
            ScopedCloudFile::new("h", "华语歌曲.flac", false),
            ScopedCloudFile::new("x", "歌声与微笑.mp3", false),
        ];
        let out = filter_cached_audio(&files, "华语");
        assert_eq!(out.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["h"]);
    }
}

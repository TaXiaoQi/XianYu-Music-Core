//! 插件宿主配套能力：文件读取、图片代理、视频缓存下载。
//!
//! 音源脚本的执行（QuickJS）与脚本 HTTP 桥在 [`crate::plugin_host`]；插件列表/索引由
//! Dart 侧 PluginStore（SharedPreferences，与桌面端同 key 同 schema）管理，
//! LX 直链解析由 Dart 编排层直接驱动插件引擎（对齐桌面端架构）。

use crate::error::CoreError;
pub mod error_patterns;
pub mod failure_ledger;
pub mod format_rules;
pub mod resolve_plan;
pub mod sync_fingerprint;
pub mod update_guard;

use crate::security::path_validator;
use image::{GenericImageView, ImageEncoder};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const MAX_BACKGROUND_VIDEO_BYTES: u64 = 512 * 1024 * 1024;

/// 等比缩小到指定最长边（不足或非图片尺寸则原样返回）。
fn shrink_to_fit(img: image::DynamicImage, max_edge: u32) -> image::DynamicImage {
    let (w, h) = img.dimensions();
    let largest = w.max(h);
    if largest <= max_edge || w == 0 || h == 0 {
        return img;
    }
    if w >= h {
        img.resize(
            max_edge,
            (h * max_edge) / w,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        img.resize(
            (w * max_edge) / h,
            max_edge,
            image::imageops::FilterType::Lanczos3,
        )
    }
}

/// 读取本地插件/备份文件内容（.js / .json / .txt / .m3u / .m3u8）。
pub fn read_plugin_file(path: String) -> Result<String, CoreError> {
    let validated = path_validator::validate_path(&path, None)
        .map_err(|e| format!("路径校验失败: {} (路径: {})", e, path))?;
    let path_obj = validated.as_path();
    if !path_obj.is_file() {
        return Err(CoreError::from(format!("插件文件不存在: {}", path)));
    }

    let ext = path_obj
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "js" | "json" | "txt" | "m3u" | "m3u8") {
        return Err(CoreError::from(format!(
            "不支持的文件类型: .{} (仅支持 .js/.json/.txt/.m3u/.m3u8)",
            ext
        )));
    }

    let metadata =
        fs::metadata(path_obj).map_err(|error| format!("读取文件元数据失败: {}", error))?;
    let max_size = if ext == "json" {
        50 * 1024 * 1024
    } else {
        5 * 1024 * 1024
    };
    if metadata.len() > max_size {
        return Err(CoreError::from(format!(
            "文件过大: {} MB (上限 {} MB)",
            metadata.len() / 1024 / 1024,
            max_size / 1024 / 1024
        )));
    }

    fs::read_to_string(path_obj)
        .map_err(|error| format!("读取文件内容失败: {}", error))
        .map_err(CoreError::from)
}

/// 代理图片请求 —— 自动添加 Referer 头，解决 CDN 403 问题，返回 data URL。
pub async fn proxy_image(url: String, referer: Option<String>) -> Result<String, CoreError> {
    // SSRF 防护：图片代理仅允许公网 http/https 目标（严格模式：额外拒私网/ULA/CGNAT）
    crate::security::ssrf::validate_outbound_url_strict(&url)
        .await
        .map_err(|e| format!("图片链接校验失败: {e}"))?;

    let request_host = reqwest::Url::parse(&url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .unwrap_or_default();
    // 仅对已知证书链常见的国内音乐 CDN 宽容证书（kwcdn.kuwo.cn 等 CN 不匹配）；
    // 其余目标保持正常 TLS 校验，避免任意站点被中间人注入图片。
    const CERT_RELAXED_HOST_SUFFIXES: &[&str] = &[
        "kuwo.cn",
        "kuwo.com",
        "kugou.com",
        "kgmusic.com",
        "qq.com",
        "gtimg.cn",
        "126.net",
        "163.com",
        "migu.cn",
        "bilibili.com",
        "bilivideo.com",
        "bilivideo.cn",
        "hdslb.com",
        "joox.com",
        "douyin.com",
        "pstatp.com",
        "bytecdn.cn",
        "bytescm.com",
        "toutiao.com",
        "haitangw.cc",
    ];
    let relax_cert = CERT_RELAXED_HOST_SUFFIXES
        .iter()
        .any(|suffix| request_host == *suffix || request_host.ends_with(&format!(".{suffix}")));

    let client = crate::security::ssrf::outbound_client_builder(true)
        .timeout(Duration::from_secs(15))
        .user_agent(USER_AGENT)
        // 封面非敏感内容：仅白名单 CDN 宽容证书（SSRF 防护保留）
        .danger_accept_invalid_certs(relax_cert)
        .build()
        .map_err(|e| e.to_string())?;

    let mut req = client.get(&url);
    let ref_url = referer.unwrap_or_else(|| {
        if url.contains("hdslb.com") || url.contains("bilivideo.com") {
            "https://www.bilibili.com".to_string()
        } else if url.contains("126.net") || url.contains("163.com") {
            "https://music.163.com/".to_string()
        } else if url.contains("kuwo.cn") || url.contains("kuwo.com") {
            "http://www.kuwo.cn/".to_string()
        } else if url.contains("kugou.com") || url.contains("kgmusic.com") {
            "http://www.kugou.com/".to_string()
        } else if url.contains("gtimg.cn") || url.contains("qq.com") {
            "https://y.qq.com/".to_string()
        } else if url.contains("migu.cn") {
            "https://m.music.migu.cn/".to_string()
        } else {
            String::new()
        }
    });
    if !ref_url.is_empty() {
        req = req.header("Referer", &ref_url);
    }

    let mut response = req.send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(CoreError::from(format!("HTTP {}", response.status())));
    }

    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/jpeg")
        .to_string();

    // 网络读取上限（远超封面预期，防止恶意超大响应拖垮内存）：边读边计数，
    // 超限立即中止，而不是先完整读入内存再判断。
    const MAX_NETWORK_BYTES: usize = 20 * 1024 * 1024;
    if let Some(len) = response.content_length() {
        if len > MAX_NETWORK_BYTES as u64 {
            return Err(CoreError::from("Image too large".to_string()));
        }
    }
    let mut bytes: Vec<u8> = Vec::new();
    loop {
        match response.chunk().await.map_err(|e| e.to_string())? {
            Some(chunk) => {
                if bytes.len().saturating_add(chunk.len()) > MAX_NETWORK_BYTES {
                    return Err(CoreError::from("Image too large".to_string()));
                }
                bytes.extend_from_slice(&chunk);
            }
            None => break,
        }
    }

    // 返回前保留上限：过大图片直接透传会生成数十 MB 的 data: URL，拖垮渲染。
    // 超过上限时用 image 解码缩小再编码成小体积 JPEG/PNG，保证内存与封容量可控。
    use base64::{engine::general_purpose, Engine as _};

    const MAX_DATA_BYTES: usize = 5 * 1024 * 1024;
    if bytes.len() > MAX_DATA_BYTES {
        // 解压前先只读图片头部拿尺寸，挡掉小体积大像素的压缩炸弹（PNG/WebP）
        const MAX_DECODE_PIXELS: u64 = 64_000_000;
        let dims = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(|e| e.to_string())?
            .into_dimensions()
            .map_err(|_| "Image too large".to_string())?;
        if u64::from(dims.0).saturating_mul(u64::from(dims.1)) > MAX_DECODE_PIXELS {
            return Err(CoreError::from("Image too large".to_string()));
        }
        let Ok(img) = image::load_from_memory(&bytes) else {
            return Err(CoreError::from("Image too large".to_string()));
        };
        // 限制最长边，保证封面缩略图体积足够小（原图过大时才缩放）
        const MAX_EDGE: u32 = 800;
        let img = shrink_to_fit(img, MAX_EDGE);
        let rgba = img.to_rgba8();
        // 尽量保留 alpha（透明 PNG 封面），否则回退 JPEG 保证稳定返回
        let mut png = Vec::new();
        if image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .is_ok()
        {
            return Ok(format!(
                "data:image/png;base64,{}",
                general_purpose::STANDARD.encode(&png)
            ));
        }
        let mut jpeg = Vec::new();
        if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 82)
            .write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .is_ok()
        {
            return Ok(format!(
                "data:image/jpeg;base64,{}",
                general_purpose::STANDARD.encode(&jpeg)
            ));
        }
        return Err(CoreError::from("Image too large".to_string()));
    }

    // 转为 data URL
    let b64 = general_purpose::STANDARD.encode(&bytes);
    Ok(format!("data:{};base64,{}", content_type, b64))
}

/// 读取本地图片文件为 base64（分享本地歌曲封面上传用）。
/// 返回 JSON `{"mime":..., "base64":...}`，mime 由图片字节内容判定，不依赖扩展名。
pub fn read_image_base64(path: String) -> Result<String, CoreError> {
    use base64::{engine::general_purpose, Engine as _};

    let validated = path_validator::validate_path(&path, None)
        .map_err(|e| format!("路径校验失败: {} (路径: {})", e, path))?;
    let path_obj = validated.as_path();
    if !path_obj.is_file() {
        return Err(CoreError::from(format!("文件不存在: {}", path)));
    }

    let metadata =
        fs::metadata(path_obj).map_err(|error| format!("读取文件元数据失败: {}", error))?;
    let max_size = 5 * 1024 * 1024;
    if metadata.len() > max_size {
        return Err(CoreError::from(format!(
            "文件过大: {} MB (上限 {} MB)",
            metadata.len() / 1024 / 1024,
            max_size / 1024 / 1024
        )));
    }

    let bytes = fs::read(path_obj).map_err(|error| format!("读取文件内容失败: {}", error))?;
    let mime = image::guess_format(&bytes)
        .map(|f| match f {
            image::ImageFormat::Jpeg => "image/jpeg",
            image::ImageFormat::Png => "image/png",
            image::ImageFormat::WebP => "image/webp",
            image::ImageFormat::Gif => "image/gif",
            _ => "image/jpeg",
        })
        .unwrap_or("image/jpeg");
    Ok(serde_json::json!({
        "mime": mime,
        "base64": general_purpose::STANDARD.encode(&bytes),
    })
    .to_string())
}

/// 将插件解析得到的视频流式写入应用缓存，供播放器读取。
/// `cache_dir` 为视频缓存根目录（内部自动建 `video-background` 子目录）。
/// 流式写入且带 512MB 上限，边下边落盘不占内存。返回缓存文件完整路径。
pub async fn download_video_to_cache(
    cache_dir: String,
    url: String,
    headers: Option<HashMap<String, String>>,
) -> Result<String, CoreError> {
    use tokio::io::AsyncWriteExt;

    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(CoreError::from("Unsupported video URL".to_string()));
    }

    // SSRF 防护：视频源仅允许公网 http/https 目标（严格模式）
    crate::security::ssrf::validate_outbound_url_strict(&url)
        .await
        .map_err(|error| error.to_string())?;

    let client = crate::security::ssrf::outbound_client_builder(true)
        .timeout(Duration::from_secs(180))
        .gzip(true)
        .brotli(true)
        .deflate(true)
        .user_agent(USER_AGENT)
        .build()
        .map_err(|error| error.to_string())?;

    let mut request = client.get(&url);
    if let Some(request_headers) = headers {
        for (key, value) in request_headers {
            if !key.trim().is_empty() && !value.trim().is_empty() {
                request = request.header(key, value);
            }
        }
    }

    let mut response = request.send().await.map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(CoreError::from(format!("HTTP {}", response.status())));
    }
    if response
        .content_length()
        .is_some_and(|size| size > MAX_BACKGROUND_VIDEO_BYTES)
    {
        return Err(CoreError::from(
            "Video is too large for background playback".to_string(),
        ));
    }

    let video_dir = Path::new(&cache_dir).join("video-background");
    fs::create_dir_all(&video_dir).map_err(|error| error.to_string())?;
    let file_name = format!("xy_music_video_{}.mp4", uuid::Uuid::new_v4());
    let cache_path = video_dir.join(file_name);

    let mut file = tokio::fs::File::create(&cache_path)
        .await
        .map_err(|error| error.to_string())?;

    let mut written = 0_u64;
    let download_result: Result<(), CoreError> = async {
        while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
            written = written.saturating_add(chunk.len() as u64);
            if written > MAX_BACKGROUND_VIDEO_BYTES {
                return Err("Video is too large for background playback".to_string());
            }
            file.write_all(&chunk)
                .await
                .map_err(|error| error.to_string())?;
        }
        file.flush().await.map_err(|error| error.to_string())?;
        Ok(())
    }
    .await
    .map_err(CoreError::from);

    if let Err(error) = download_result {
        drop(file);
        let _ = tokio::fs::remove_file(&cache_path).await;
        return Err(error);
    }
    if written == 0 {
        drop(file);
        let _ = tokio::fs::remove_file(&cache_path).await;
        return Err(CoreError::from("Empty video response".to_string()));
    }

    Ok(cache_path.to_string_lossy().to_string())
}

/// 仅允许清理本功能在应用缓存中创建的视频文件。
/// `cache_dir` 必须与本功能写入视频时传入的缓存根目录一致。
pub async fn remove_cached_background_video(
    cache_dir: String,
    path: String,
) -> Result<(), CoreError> {
    let video_dir = Path::new(&cache_dir).join("video-background");
    let candidate = std::path::PathBuf::from(path);
    let file_name = candidate
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if candidate.parent() != Some(video_dir.as_path()) || !file_name.starts_with("xy_music_video_")
    {
        return Err(CoreError::from(
            "Refusing to remove a non-background-video file".to_string(),
        ));
    }
    if !candidate.exists() {
        return Ok(());
    }
    tokio::fs::remove_file(candidate)
        .await
        .map_err(|error| error.to_string())
        .map_err(CoreError::from)
}

use crate::error::CoreError;
// music/auth.rs - 账号认证与签名请求
//
// 从桌面端（authService.ts + httpClient.ts 迁移）移植：
// HMAC-SHA256 签名算法、带签名头的 POST 请求、token 的安全存储。
// 移动端 token 经 Flutter 侧 AES 加密后以 `xy1:<iv>:<密文>` 形式存于
// auth 目录（密钥在系统安全存储），文件泄露不暴露明文。
//
// 签名密钥不暴露在前端中，全部在 Rust 侧完成且默认密钥不落盘。
// 官方构建的默认密钥由 CI 编译期注入 `XY_OFFICIAL_API_SECRET`；
// 社区自编译构建默认密钥为空，由用户在设置页填写自部署服务器的密钥。

use serde::Serialize;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// 默认 API 签名密钥。官方构建由 CI 编译期注入 `XY_OFFICIAL_API_SECRET`；
/// 源码/社区构建为空，需用户在设置页填写自部署服务器的密钥。
/// 注意：旧版内置密钥已随源码公开，必须视为已泄露并在服务端轮换。
pub const DEFAULT_API_SECRET: &str = match option_env!("XY_OFFICIAL_API_SECRET") {
    Some(secret) => secret,
    None => "",
};

/// 历史版本内置过的默认密钥的 SHA-256 摘要（不再在源码中保留明文）。
/// 旧版「保存/恢复默认后端连接」会把当时的默认值写入 api_secret.txt，
/// 读取时命中即视为过期残留：忽略并删除。每次轮换默认密钥时，把上一代
/// 默认值的 SHA-256 追加进来。
const LEGACY_DEFAULT_SECRET_HASHES: [&str; 3] = [
    // 2.0.1 及更早
    "2db12c24bec67671dc7db28762ffdb9aaf6a3b542076e70cd18482b28b082413",
    // 2026-10-28 轮换前
    "3f52c83786e41b49325eac365c00ea34251a1b7f7a6f797599c4c0d05aedb691",
    // 2026-10-28 轮换后（本次源码可见泄露后作废）
    "211f374bf09dc7e79efcbfa9f38fdc8e563ad8d144f2601017ae7ee9bc617a6c",
];

fn secret_sha256_hex(secret: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(secret.as_bytes()))
}

/// api_secret.txt 的残留值是否应被忽略（空白、当前默认或历史默认）。
pub fn is_stale_saved_secret(saved: &str) -> bool {
    let saved = saved.trim();
    if saved.is_empty() {
        return true;
    }
    if !DEFAULT_API_SECRET.is_empty() && saved == DEFAULT_API_SECRET {
        return true;
    }
    let hash = secret_sha256_hex(saved);
    LEGACY_DEFAULT_SECRET_HASHES.iter().any(|h| *h == hash)
}

/// 官方后端地址
const OFFICIAL_AUTH_BASE_URL: &str = "https://api.xianyumusic.cn/api";

/// 默认后端地址：仅官方构建默认指向官方服务器；社区构建默认留空，
/// 由用户填写自部署服务器地址，避免误连官方服务器。
/// 仅支持 HTTPS，避免 Nginx 重定向丢失 POST 请求体。
/// 官方构建可经编译期注入 `XY_OFFICIAL_BASE_URL`（Ops 库 .env.client）覆盖默认地址；
/// build.rs 仅在值非空时下发，未注入即用内置默认（const 内不能匹配 str 字面量）。
pub const DEFAULT_AUTH_BASE_URL: &str = if crate::build_info::IS_OFFICIAL_BUILD {
    match option_env!("XY_OFFICIAL_BASE_URL") {
        Some(url) => url,
        None => OFFICIAL_AUTH_BASE_URL,
    }
} else {
    ""
};

/// token 文件名
const TOKEN_FILE: &str = "auth-token.txt";

/// 默认 fetch 超时（跨境链路丢包重传较多，25s 偏紧）
const DEFAULT_FETCH_TIMEOUT_MS: u64 = 40_000;

/// 服务器时间偏移文件（秒，服务器时间 - 本地时间），用于校准签名 timestamp
const TIME_OFFSET_FILE: &str = "time_offset.txt";

/// 全局 HTTP 客户端单例：复用连接池 / TLS 会话，避免每次请求重建 Client。
/// 超时通过 per-request `timeout()` 覆盖，不放在全局默认上。
static HTTP_CLIENT: OnceLock<Result<reqwest::Client, CoreError>> = OnceLock::new();

fn http_client() -> &'static Result<reqwest::Client, CoreError> {
    HTTP_CLIENT.get_or_init(|| {
        // 统一出站基线（lenient：账号 API / 自建后端）：重定向逐跳校验 + DNS pinning
        crate::security::ssrf::outbound_client_builder(false)
            .build()
            .map_err(|e| CoreError::network(format!("创建 HTTP 客户端失败: {e}")))
    })
}

// ─── 辅助结构 ──────────────────────────────────────────

/// 带签名的请求头三元组（X-Timestamp / X-Nonce / X-Sign）。
/// 端侧 HTTP 栈各异（桌面走系统代理、移动/共享直连），签名头由共享层生成。
pub struct SignedHeaders {
    pub timestamp: String,
    pub nonce: String,
    pub sign: String,
}

/// 生成随机 nonce（32 位十六进制字符串）
fn generate_nonce() -> String {
    uuid::Uuid::new_v4().as_simple().to_string()
}

/// 计算签名并返回带签名的请求头信息（timestamp 由调用方传入，可含时间偏移校准）
pub fn build_signed_headers(body: &str, api_secret: &str, timestamp: i64) -> SignedHeaders {
    use hmac::Mac;
    let nonce = generate_nonce();
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(api_secret.as_bytes())
        .expect("HMAC-SHA256 accepts keys of any length");
    mac.update(format!("{}{}{}", timestamp, nonce, body).as_bytes());
    let sign = hex::encode(mac.finalize().into_bytes());
    SignedHeaders {
        timestamp: timestamp.to_string(),
        nonce,
        sign,
    }
}

/// 本地时钟（秒）
pub fn local_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// 解析 HTTP Date 头（RFC 7231 IMF-fixdate，如 `Wed, 10 Sep 2026 06:34:48 GMT`）为 epoch 秒
pub fn parse_http_date(s: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let b = s.as_bytes();
    if b.len() < 29 {
        return None;
    }
    let day: i64 = s.get(5..7)?.trim().parse().ok()?;
    let month_part = s.get(8..11)?;
    let mon = MONTHS
        .iter()
        .position(|m| month_part.eq_ignore_ascii_case(m))? as i64;
    let year: i64 = s.get(12..16)?.parse().ok()?;
    let mut t = s.get(17..25)?.split(':');
    let hour: i64 = t.next()?.parse().ok()?;
    let min: i64 = t.next()?.parse().ok()?;
    let sec: i64 = t.next()?.parse().ok()?;
    if !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&min)
        || !(0..=60).contains(&sec)
    {
        return None;
    }
    Some(days_from_civil(year, mon + 1, day) * 86400 + hour * 3600 + min * 60 + sec)
}

/// Howard Hinnant 民用日期算法：公历日期 → 自 1970-01-01 起的天数
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

// ─── 凭证存储（文件） ──────────────────────────────────

/// 获取 auth 数据目录（`<data_dir>/auth`）
fn auth_data_dir(data_dir: &Path) -> Result<PathBuf, CoreError> {
    let dir = data_dir.join("auth");
    fs::create_dir_all(&dir).map_err(|e| format!("创建 auth 目录失败: {e}"))?;
    Ok(dir)
}

/// user JSON 文件路径
fn user_file_path(data_dir: &Path) -> Result<PathBuf, CoreError> {
    Ok(auth_data_dir(data_dir)?.join("user.json"))
}

/// base_url 文件路径
fn base_url_file_path(data_dir: &Path) -> Result<PathBuf, CoreError> {
    Ok(auth_data_dir(data_dir)?.join("base_url.txt"))
}

/// api_secret 文件路径
fn api_secret_file_path(data_dir: &Path) -> Result<PathBuf, CoreError> {
    Ok(auth_data_dir(data_dir)?.join("api_secret.txt"))
}

/// token 文件路径
fn token_file_path(data_dir: &Path) -> Result<PathBuf, CoreError> {
    Ok(auth_data_dir(data_dir)?.join(TOKEN_FILE))
}

/// 从文件读取 base_url，不存在时返回默认值。
/// 自动将旧版 back.xymusic.cc 迁移到 api.xianyumusic.cn 并升级为 https。
fn read_base_url(data_dir: &Path) -> String {
    match base_url_file_path(data_dir) {
        Ok(path) => {
            if path.exists() {
                let saved = fs::read_to_string(&path)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if saved.is_empty() {
                    return DEFAULT_AUTH_BASE_URL.to_string();
                }
                let upgraded = saved
                    .replace("http://back.xymusic.cc", "https://api.xianyumusic.cn")
                    .replace("https://back.xymusic.cc", "https://api.xianyumusic.cn");
                if upgraded != saved {
                    let _ = fs::write(&path, &upgraded);
                }
                upgraded
            } else {
                DEFAULT_AUTH_BASE_URL.to_string()
            }
        }
        Err(_) => DEFAULT_AUTH_BASE_URL.to_string(),
    }
}

/// 从文件读取 API 签名密钥，不存在时返回默认值。
/// 历史版本会把内置默认密钥写入文件（明文落盘）；现检测到文件内容
/// 等于默认值时删除文件迁移为内置默认，密钥不再落盘。
fn read_api_secret(data_dir: &Path) -> String {
    match api_secret_file_path(data_dir) {
        Ok(path) => {
            if path.exists() {
                let saved = fs::read_to_string(&path)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if is_stale_saved_secret(&saved) {
                    // 过期残留（空/当前默认/历史默认）：删除文件，回落到内置默认。
                    // 删除失败不影响本次读取（下次启动会再试）。
                    let _ = fs::remove_file(&path);
                    DEFAULT_API_SECRET.to_string()
                } else {
                    saved
                }
            } else {
                DEFAULT_API_SECRET.to_string()
            }
        }
        Err(_) => DEFAULT_API_SECRET.to_string(),
    }
}

/// 从文件读取 token
fn read_token(data_dir: &Path) -> Option<String> {
    token_file_path(data_dir)
        .ok()
        .filter(|path| path.exists())
        .and_then(|path| fs::read_to_string(&path).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// 时间偏移文件路径
fn time_offset_file_path(data_dir: &Path) -> Result<PathBuf, CoreError> {
    Ok(auth_data_dir(data_dir)?.join(TIME_OFFSET_FILE))
}

/// 读取时间偏移（秒，服务器 - 本地）。文件缺失/损坏按 0（未校准）。
fn read_time_offset(data_dir: &Path) -> i64 {
    time_offset_file_path(data_dir)
        .ok()
        .filter(|path| path.exists())
        .and_then(|path| fs::read_to_string(&path).ok())
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0)
}

/// 保存时间偏移（秒）。写入失败静默（校准是尽力而为的优化）。
fn save_time_offset(data_dir: &Path, offset: i64) {
    if let Ok(path) = time_offset_file_path(data_dir) {
        let _ = fs::write(&path, offset.to_string());
    }
}

/// 将 token 写入文件
fn save_token(data_dir: &Path, token: &str) -> Result<(), CoreError> {
    let path = token_file_path(data_dir)?;
    fs::write(&path, token)
        .map_err(|e| format!("token 写入失败: {e}"))
        .map_err(CoreError::from)
}

/// 删除 token 文件
fn delete_token(data_dir: &Path) -> Result<(), CoreError> {
    let path = token_file_path(data_dir)?;
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("token 删除失败: {e}"))?;
    }
    Ok(())
}

// ─── 公开 API ──────────────────────────────────────────

#[derive(Serialize)]
pub struct AuthCredentials {
    pub token: String,
    pub user: Value,
}

/// 向账号 API 发起带签名的 POST 请求。
///
/// 自动构造 URL：`{base_url}/?action={action}`，
/// 生成 HMAC-SHA256 签名头（X-Timestamp / X-Nonce / X-Sign），
/// 并附带客户端渠道头（X-XY-Channel / X-XY-Build-Id），
/// 返回完整的响应 JSON（`{ code, msg, data }`）。
///
/// - `data_dir`：调用方传入的应用数据目录
/// - `fetch_timeout_ms`：单个 HTTP 请求超时（默认 25s）
pub async fn authed_request(
    data_dir: &Path,
    action: String,
    body: Value,
    fetch_timeout_ms: Option<u64>,
) -> Result<Value, CoreError> {
    let base_url = read_base_url(data_dir);
    let base_url = base_url.trim().trim_end_matches('/');
    if base_url.is_empty() {
        return Err(CoreError::invalid_argument(
            "未配置账号服务器地址，请在设置中填写自部署服务器地址",
        ));
    }
    let url = format!("{}/?action={}", base_url, action);
    let api_secret = read_api_secret(data_dir);

    do_signed_post(data_dir, &url, &action, body, fetch_timeout_ms, &api_secret).await
}

/// 向任意 URL 发起带签名的 POST 请求（壁纸等非账号 API 端点）。
///
/// 签名算法与 `authed_request` 完全一致：
/// `sign = hex(HMAC-SHA256(api_secret, timestamp + nonce + body))`
pub async fn signed_post_json(
    data_dir: &Path,
    url: String,
    body: Value,
    fetch_timeout_ms: Option<u64>,
) -> Result<Value, CoreError> {
    let api_secret = read_api_secret(data_dir);
    do_signed_post(
        data_dir,
        &url,
        "signedPostJson",
        body,
        fetch_timeout_ms,
        &api_secret,
    )
    .await
}

/// 需要 PoW 工作量证明的动作（V-05 加固）：
/// - email_*：服务端从未随客户端发布，强制校验无兼容影响
/// - username 流程：服务端 `pow_required` 开启后强制，旧版客户端需升级
const POW_ACTIONS: &[&str] = &[
    "user_login",
    "register",
    "send_verify_code",
    "reset_password",
    "email_send_code",
    "email_register",
    "email_login",
    "email_reset_password",
];

/// V-05 加固：取 PoW 挑战并求解。挑战获取/求解失败（旧服务端、网络抖动、
/// 频控）时静默跳过——是否强制由服务端 `pow_required` 配置决定。
async fn fetch_and_solve_pow(
    client: &reqwest::Client,
    request_url: &str,
    timeout_ms: u64,
) -> Option<serde_json::Value> {
    // request_url 形如 {base}/?action={action}，挑战接口与应用 API 同源
    let base_url = request_url.split("/?action=").next()?;
    let challenge_url = format!("{}/?action=get_pow_challenge", base_url);

    let resp = client
        .post(&challenge_url)
        .timeout(Duration::from_millis(timeout_ms.min(8000)))
        .header("Content-Type", "application/json")
        .header(
            crate::build_info::CHANNEL_HEADER,
            crate::build_info::BUILD_CHANNEL,
        )
        .header(
            crate::build_info::BUILD_ID_HEADER,
            crate::build_info::build_id(),
        )
        .body("{}")
        .send()
        .await
        .ok()?;
    let text = resp.text().await.ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    if value.get("code").and_then(|c| c.as_i64()) != Some(200) {
        return None;
    }
    let data = value.get("data")?;
    let challenge_id = data.get("challenge_id")?.as_str()?.to_string();
    let salt = data.get("salt")?.as_str()?.to_string();
    let difficulty = data.get("difficulty")?.as_u64()?;
    if challenge_id.is_empty() || salt.is_empty() || difficulty == 0 || difficulty > 32 {
        return None;
    }
    let nonce = solve_pow(&salt, difficulty as u32)?;
    Some(serde_json::json!({ "challenge_id": challenge_id, "nonce": nonce, "algorithm": "sha256" }))
}

/// 暴力求解：找 nonce 使 sha256(salt ++ nonce) 的前 difficulty 个二进制位为 0。
/// difficulty=20 时期望 2^20 次哈希：桌面端毫秒级、移动端约 0.1-0.5s，无感。
fn solve_pow(salt: &str, difficulty: u32) -> Option<String> {
    use sha2::{Digest, Sha256};
    let salt_bytes = salt.as_bytes();
    // 迭代上限：2^32 已远超 difficulty ≤ 28 的期望解（平均 2^28），防死循环
    for nonce in 0u64..(1u64 << 32) {
        let nonce_str = nonce.to_string();
        let mut hasher = Sha256::new();
        hasher.update(salt_bytes);
        hasher.update(nonce_str.as_bytes());
        let digest = hasher.finalize();
        if leading_zero_bits(&digest) >= difficulty {
            return Some(nonce_str);
        }
    }
    None
}

fn leading_zero_bits(digest: &[u8]) -> u32 {
    let mut bits = 0u32;
    for &b in digest {
        if b == 0 {
            bits += 8;
        } else {
            bits += b.leading_zeros();
            break;
        }
    }
    bits
}

/// 内部：执行带签名的 POST 请求。
///
/// - 签名 timestamp = 本地时钟 + 持久化的服务器时间偏移。部分网络（运营商热点/
///   企业网/校园网）拦 NTP 导致设备时钟漂移，漂移超过服务端 tolerance 即被拒签
///   ——这是「部分网络登录提示签名验证失败」的主因，偏移校准可根治。
/// - 每次收到响应都从 Date 头重校偏移（变化 ≥3s 才写盘，滤掉亚秒级噪声）。
/// - 网络错误/超时自动重试一次（换 nonce）；服务端 403「签名验证失败」时已用
///   本响应 Date 重校偏移，立即重试一次。
async fn do_signed_post(
    data_dir: &Path,
    url: &str,
    action: &str,
    body: Value,
    fetch_timeout_ms: Option<u64>,
    api_secret: &str,
) -> Result<Value, CoreError> {
    let client = http_client().as_ref().map_err(|e| e.clone())?;
    do_signed_post_with_client(
        data_dir,
        client,
        url,
        action,
        body,
        fetch_timeout_ms,
        api_secret,
    )
    .await
}

/// 使用调用方注入的 HTTP 客户端执行签名 POST（供桌面端系统代理等自定义传输层复用）。
///
/// 签名头、PoW、时间偏移校准与 403 重试语义与 [`authed_request`] 完全一致。
pub async fn signed_post_with_client(
    data_dir: &Path,
    client: &reqwest::Client,
    url: &str,
    action: &str,
    body: Value,
    fetch_timeout_ms: Option<u64>,
    api_secret: &str,
) -> Result<Value, CoreError> {
    do_signed_post_with_client(
        data_dir,
        client,
        url,
        action,
        body,
        fetch_timeout_ms,
        api_secret,
    )
    .await
}

async fn do_signed_post_with_client(
    data_dir: &Path,
    client: &reqwest::Client,
    url: &str,
    action: &str,
    body: Value,
    fetch_timeout_ms: Option<u64>,
    api_secret: &str,
) -> Result<Value, CoreError> {
    let timeout_ms = fetch_timeout_ms.unwrap_or(DEFAULT_FETCH_TIMEOUT_MS);
    if api_secret.trim().is_empty() {
        return Err(CoreError::invalid_argument(
            "未配置 API 签名密钥，请在设置中填写服务器 API 密钥",
        ));
    }

    // V-05 加固：敏感动作先取 PoW 挑战并求解，注入 body["pow"] 后再签名。
    // 挑战获取失败时静默跳过（旧服务端兼容），强制与否由服务端配置决定。
    let mut body = body;
    if POW_ACTIONS.contains(&action) {
        if let Some(pow) = fetch_and_solve_pow(client, url, timeout_ms).await {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("pow".into(), pow);
            }
        }
    }

    let body_str = serde_json::to_string(&body).unwrap_or_default();
    let mut offset = read_time_offset(data_dir);

    for attempt in 0..2 {
        let headers = build_signed_headers(&body_str, api_secret, local_now_secs() + offset);
        let start = std::time::Instant::now();

        let response = match client
            .post(url)
            .timeout(Duration::from_millis(timeout_ms))
            .header("Content-Type", "application/json")
            .header("X-Timestamp", &headers.timestamp)
            .header("X-Nonce", &headers.nonce)
            .header("X-Sign", &headers.sign)
            .header(
                crate::build_info::CHANNEL_HEADER,
                crate::build_info::BUILD_CHANNEL,
            )
            .header(
                crate::build_info::BUILD_ID_HEADER,
                crate::build_info::build_id(),
            )
            .body(body_str.clone())
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                if attempt == 0 {
                    continue; // 网络错误/超时：换 nonce 重试一次
                }
                let elapsed = start.elapsed().as_millis();
                // 拉全错误 source 链：reqwest 顶层「error sending request」会吞掉
                // hyper 内层的 DNS/连接错误（如 failed to lookup address / EHOSTUNREACH），
                // 只留顶层字符串无法区分解析失败与连接失败
                let mut msg = e.to_string();
                let mut src = std::error::Error::source(&e);
                while let Some(s) = src {
                    msg.push_str(&format!(" <= {s}"));
                    src = std::error::Error::source(s);
                }
                let is_timeout = msg.contains("timeout") || msg.contains("elapsed");
                return Err(if is_timeout {
                    CoreError::from(format!(
                        "请求超时（{}s），action={}",
                        timeout_ms / 1000,
                        action
                    ))
                } else {
                    CoreError::from(format!(
                        "网络请求失败（action={}, {}ms）: {}",
                        action, elapsed, msg
                    ))
                });
            }
        };

        let status = response.status();
        let date_header = response
            .headers()
            .get(reqwest::header::DATE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let text = response
            .text()
            .await
            .map_err(|e| format!("响应体读取失败（action={}）: {}", action, e))?;

        // 从 Date 头校准服务器时间偏移并持久化（±3s 内视为噪声不更新）
        if let Some(server_secs) = date_header.as_deref().and_then(parse_http_date) {
            let new_offset = server_secs - local_now_secs();
            if (new_offset - offset).abs() >= 3 {
                offset = new_offset;
                save_time_offset(data_dir, offset);
            }
        }

        // 403 签名验证失败：偏移已按本响应 Date 重校，立即重试一次
        if attempt == 0 && status.as_u16() == 403 && text.contains("签名验证失败") {
            continue;
        }

        // 检测宝塔 WAF / nginx 错误页面
        if text.contains("宝塔WAF") || text.contains("缓冲区溢出") {
            return Err(CoreError::from(format!(
                "服务器WAF拦截（action={}, HTTP {}）: 请求体过大，触发Nginx缓冲区溢出",
                action, status
            )));
        }

        // 解析 JSON
        let payload: Value = serde_json::from_str(&text).map_err(|e| {
            if !status.is_success() {
                format!(
                    "HTTP {}（action={}）: 服务器返回非 JSON 响应",
                    status, action
                )
            } else {
                format!("响应解析失败（action={}, HTTP {}）: {}", action, status, e)
            }
        })?;
        return Ok(payload);
    }
    Err(CoreError::from(format!(
        "请求失败（action={action}）：重试次数耗尽"
    )))
}

/// 保存认证凭证：token 与 user JSON 均写入 auth 目录文件。
pub fn save_auth_credentials(data_dir: &Path, token: String, user: Value) -> Result<(), CoreError> {
    save_token(data_dir, &token)?;

    let user_path = user_file_path(data_dir)?;
    let user_json =
        serde_json::to_string_pretty(&user).map_err(|e| format!("user 序列化失败: {e}"))?;
    fs::write(&user_path, user_json).map_err(|e| format!("user 文件写入失败: {e}"))?;

    Ok(())
}

/// 读取认证凭证：从文件读取 token 和 user。
/// 返回 None 表示未登录。
pub fn get_auth_credentials(data_dir: &Path) -> Result<Option<AuthCredentials>, CoreError> {
    let Some(token) = read_token(data_dir) else {
        return Ok(None);
    };

    let user_path = user_file_path(data_dir)?;
    let user: Value = if user_path.exists() {
        let content =
            fs::read_to_string(&user_path).map_err(|e| format!("user 文件读取失败: {e}"))?;
        serde_json::from_str(&content).map_err(|e| format!("user JSON 解析失败: {e}"))?
    } else {
        Value::Null
    };

    Ok(Some(AuthCredentials { token, user }))
}

/// 清除认证凭证：删除 token 和 user 文件。
pub fn clear_auth_credentials(data_dir: &Path) -> Result<(), CoreError> {
    delete_token(data_dir)?;

    let user_path = user_file_path(data_dir)?;
    if user_path.exists() {
        let _ = fs::remove_file(&user_path);
    }

    Ok(())
}

/// 设置 API 基地址（自定义服务器地址）。
pub fn set_auth_base_url(data_dir: &Path, base_url: String) -> Result<(), CoreError> {
    let trimmed = base_url.trim();
    let url = if trimmed.is_empty() {
        DEFAULT_AUTH_BASE_URL.to_string()
    } else {
        let parsed = reqwest::Url::parse(trimmed)
            .map_err(|e| CoreError::invalid_argument(format!("无效的后端地址: {e}")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(CoreError::invalid_argument("后端地址仅支持 http/https"));
        }
        if parsed.host_str().unwrap_or("").is_empty() {
            return Err(CoreError::invalid_argument("后端地址缺少主机名"));
        }
        trimmed.trim_end_matches('/').to_string()
    };

    let path = base_url_file_path(data_dir)?;
    fs::write(&path, &url).map_err(|e| format!("base_url 文件写入失败: {e}"))?;
    Ok(())
}

/// 获取当前 API 基地址。
pub fn get_auth_base_url(data_dir: &Path) -> Result<String, CoreError> {
    Ok(read_base_url(data_dir))
}

/// 设置 API 签名密钥（自建服务器使用）。空值 = 恢复内置默认密钥：
/// 删除文件而不是把默认密钥写盘。
pub fn set_auth_api_secret(data_dir: &Path, api_secret: String) -> Result<(), CoreError> {
    let trimmed = api_secret.trim();
    let path = api_secret_file_path(data_dir)?;
    if trimmed.is_empty() {
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("api_secret 删除失败: {e}"))?;
        }
        return Ok(());
    }
    fs::write(&path, trimmed)
        .map_err(|e| format!("api_secret 文件写入失败: {e}"))
        .map_err(CoreError::from)
}

/// 获取当前 API 签名密钥。
pub fn get_auth_api_secret(data_dir: &Path) -> Result<String, CoreError> {
    Ok(read_api_secret(data_dir))
}

#[cfg(test)]
mod api_secret_tests {
    use super::*;

    #[test]
    fn empty_saved_secret_is_stale() {
        assert!(is_stale_saved_secret(""));
        assert!(is_stale_saved_secret("   "));
    }

    #[test]
    fn legacy_default_hashes_are_sha256_hex() {
        for hash in LEGACY_DEFAULT_SECRET_HASHES {
            assert_eq!(hash.len(), 64);
            assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
        }
    }

    #[test]
    fn current_default_secret_is_stale() {
        assert!(is_stale_saved_secret(DEFAULT_API_SECRET));
    }

    #[test]
    fn custom_secret_is_kept() {
        // 自建服务器用户手填的密钥必须原样保留
        assert!(!is_stale_saved_secret("my-private-server-key"));
        assert!(!is_stale_saved_secret(
            "bf027fedb4d1b4f969c10495f12f17042bf0de02de1282x"
        ));
    }
}

#[cfg(test)]
mod time_calibrate_tests {
    use super::*;

    #[test]
    fn parse_http_date_standard() {
        // hyper 响应 Date 头标准格式
        let secs = parse_http_date("Thu, 10 Sep 2026 06:34:48 GMT").expect("应解析成功");
        // 精确值：2026-09-10 06:34:48 UTC = 1789022088
        // 固定日期→epoch 断言已验证解析正确性；不与本地时间比对（写死日期会随时间流逝失效）
        assert_eq!(secs, 1789022088);
    }

    #[test]
    fn parse_http_date_invalid() {
        assert!(parse_http_date("").is_none());
        assert!(parse_http_date("short").is_none());
        assert!(parse_http_date("Thu, Foo Sep 2026 06:34:48 GMT").is_none());
        assert!(parse_http_date("Thu, 10 Sep 2026 06:34:48").is_none());
        // 越界日期
        assert!(parse_http_date("Thu, 32 Sep 2026 06:34:48 GMT").is_none());
    }

    #[test]
    fn days_from_civil_epoch() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11017);
        assert_eq!(days_from_civil(2026, 9, 10), 20706);
    }

    #[test]
    fn offset_sign_semantics() {
        // 服务器快 10 分钟 → 偏移 +600，签名 timestamp = 本地 + 600
        let local = local_now_secs();
        let server = local + 600;
        let offset = server - local;
        assert_eq!(local + offset, server);
    }
}

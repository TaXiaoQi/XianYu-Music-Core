use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 本地官方构建注入（不入任何客户端仓库）：
/// 官方开发者把 `XY_BUILD_CHANNEL` / `XY_OFFICIAL_API_SECRET` / `XY_BUILD_COMMIT`
/// 写进 Ops 库的 `deploy/.env.client`（Ops 库 `.gitignore` 的 `.env.*` 规则已覆盖），
/// 所有引用本 Core 的端（Desktop/Mobile/Watch）在本地 `cargo build`、`tauri dev`、
/// `flutter build` 时都会自动读取；CI 正式构建仍走环境变量注入，优先级更高。
/// 没有 Ops 库的机器（社区开发者）三值皆空 → community 渠道 + 空密钥，行为不变。
///
/// 显式覆盖：环境变量 `XY_OFFICIAL_ENV_FILE` 指向任意 .env 文件。
/// 定位规则：从 Core crate 目录（CARGO_MANIFEST_DIR）逐级向上找
/// `XianYu-Music-Ops/deploy/.env.client`（三端子模块都落在 `XianYu-Music` 根目录下，
/// 与 Ops 库平级，向上两级内必然命中）。
fn locate_official_env_file() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("XY_OFFICIAL_ENV_FILE") {
        let path = PathBuf::from(explicit.trim());
        return path.is_file().then_some(path);
    }
    let mut dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").ok()?);
    loop {
        let candidate = dir
            .join("XianYu-Music-Ops")
            .join("deploy")
            .join(".env.client");
        if candidate.is_file() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// 解析 `.env` 风格文件：`KEY=VALUE`，忽略空行与 `#` 注释，值首尾去空白。
fn parse_env_file(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        map.insert(key.to_string(), value.trim().to_string());
    }
    map
}

/// 取变量：进程环境变量优先（CI 注入），否则回落 Ops 库注入文件。
fn pick(key: &str, file_vars: &HashMap<String, String>) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| file_vars.get(key).cloned())
}

fn main() {
    for var in [
        "XY_BUILD_CHANNEL",
        "XY_BUILD_COMMIT",
        "XY_OFFICIAL_API_SECRET",
        "XY_OFFICIAL_BASE_URL",
        "XY_OFFICIAL_ENV_FILE",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    // 注入文件变化时重编（改密钥/渠道后无需 clean）。
    let env_file = locate_official_env_file();
    if let Some(path) = &env_file {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let file_vars = env_file
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|content| parse_env_file(&content))
        .unwrap_or_default();

    let raw_channel = pick("XY_BUILD_CHANNEL", &file_vars).unwrap_or_default();
    let channel = if raw_channel.trim().eq_ignore_ascii_case("official") {
        "official"
    } else {
        "community"
    };
    println!("cargo:rustc-env=XY_EFFECTIVE_CHANNEL={channel}");

    let commit = pick("XY_BUILD_COMMIT", &file_vars)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=XY_EFFECTIVE_COMMIT={commit}");

    let secret = pick("XY_OFFICIAL_API_SECRET", &file_vars).unwrap_or_default();
    // 注入给 rustc：music/auth.rs 的 `option_env!("XY_OFFICIAL_API_SECRET")` 在
    // rustc 进程环境里读不到 Ops 文件值，必须经 rustc-env 显式下发。
    // （CI 场景密钥本来就在进程环境里，重复下发无害且保持行为一致。）
    if !secret.is_empty() {
        println!("cargo:rustc-env=XY_OFFICIAL_API_SECRET={secret}");
    }

    // 可选：覆盖官方账号服务器默认地址（官方构建下生效；留空用代码内置默认值）。
    let official_base_url = pick("XY_OFFICIAL_BASE_URL", &file_vars).unwrap_or_default();
    if !official_base_url.is_empty() {
        println!("cargo:rustc-env=XY_OFFICIAL_BASE_URL={official_base_url}");
    }

    // 只输出密钥指纹（非密钥本身），确保密钥变化时 cargo 会重新编译本 crate。
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in secret.trim().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    println!("cargo:rustc-env=XY_OFFICIAL_API_SECRET_FINGERPRINT={hash:016x}");
}

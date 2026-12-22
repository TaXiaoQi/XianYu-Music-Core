fn main() {
    for var in [
        "XY_BUILD_CHANNEL",
        "XY_BUILD_COMMIT",
        "XY_OFFICIAL_API_SECRET",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }

    let raw_channel = std::env::var("XY_BUILD_CHANNEL").unwrap_or_default();
    let channel = if raw_channel.trim().eq_ignore_ascii_case("official") {
        "official"
    } else {
        "community"
    };
    println!("cargo:rustc-env=XY_EFFECTIVE_CHANNEL={channel}");

    let commit = std::env::var("XY_BUILD_COMMIT")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=XY_EFFECTIVE_COMMIT={commit}");

    // 只输出密钥指纹（非密钥本身），确保密钥变化时 cargo 会重新编译本 crate。
    let secret = std::env::var("XY_OFFICIAL_API_SECRET").unwrap_or_default();
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in secret.trim().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    println!("cargo:rustc-env=XY_OFFICIAL_API_SECRET_FINGERPRINT={hash:016x}");
}

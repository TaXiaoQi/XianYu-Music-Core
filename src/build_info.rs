//! 构建渠道与构建标识（官方构建 / 社区自编译构建隔离）。
//!
//! - 官方构建：CI 注入 `XY_BUILD_CHANNEL=official` 与 `XY_OFFICIAL_API_SECRET`；
//! - 社区构建：源码默认 `community`，不内置官方密钥，默认账号服务器地址为空。
//!
//! 注意：渠道标识用于服务端策略隔离与防误连，**不是密码学认证**——
//! 客户端源码公开，任何内置值都可被提取或修改。

/// 官方渠道标识
pub const CHANNEL_OFFICIAL: &str = "official";
/// 社区自编译渠道标识
pub const CHANNEL_COMMUNITY: &str = "community";

/// 当前构建渠道（编译期确定）
pub const BUILD_CHANNEL: &str = env!("XY_EFFECTIVE_CHANNEL");
/// 当前构建版本号（Cargo 包版本）
pub const BUILD_VERSION: &str = env!("CARGO_PKG_VERSION");
/// 当前构建 commit（官方 CI 可注入 `XY_BUILD_COMMIT`，否则为 unknown）
pub const BUILD_COMMIT: &str = env!("XY_EFFECTIVE_COMMIT");

/// 渠道请求头名
pub const CHANNEL_HEADER: &str = "X-XY-Channel";
/// 构建标识请求头名
pub const BUILD_ID_HEADER: &str = "X-XY-Build-Id";

const fn bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// 是否为官方渠道构建
pub const IS_OFFICIAL_BUILD: bool = bytes_eq(BUILD_CHANNEL.as_bytes(), CHANNEL_OFFICIAL.as_bytes());

/// 构建标识：`<version>+<commit>`
pub fn build_id() -> String {
    format!("{BUILD_VERSION}+{BUILD_COMMIT}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_is_known() {
        assert!(BUILD_CHANNEL == CHANNEL_OFFICIAL || BUILD_CHANNEL == CHANNEL_COMMUNITY);
        assert_eq!(IS_OFFICIAL_BUILD, BUILD_CHANNEL == CHANNEL_OFFICIAL);
    }

    #[test]
    fn build_id_contains_version() {
        let id = build_id();
        assert!(id.starts_with(BUILD_VERSION));
        assert!(id.contains('+'));
    }
}

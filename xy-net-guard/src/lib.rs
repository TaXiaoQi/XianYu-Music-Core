//! 网络出站安全（SSRF 防护 + 统一错误类型）独立基础 crate。
//!
//! 从 `xy-plugin-host` 下沉：插件宿主、Core 云盘/HTTP、各服务端只依赖本 crate
//! 即可获得 `outbound_client_builder` / `validate_outbound_url*` 等能力，不再被迫
//! 拉入 QuickJS 插件运行时。

pub mod error;
pub mod ssrf;

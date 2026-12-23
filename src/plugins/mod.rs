//! 插件宿主配套能力：文件读取、图片代理、视频缓存下载。
//!
//! 音源脚本的执行（QuickJS）与脚本 HTTP 桥在 [`crate::plugin_host`]；插件列表/索引由
//! Dart 侧 PluginStore（SharedPreferences，与桌面端同 key 同 schema）管理，
//! LX 直链解析由 Dart 编排层直接驱动插件引擎（对齐桌面端架构）。

pub mod error_patterns;
#[cfg(feature = "full")]
pub mod failure_ledger;
pub mod format_rules;
#[cfg(feature = "full")]
mod full;
#[cfg(feature = "full")]
pub mod resolve_plan;
#[cfg(feature = "full")]
pub mod runtime_rules;
#[cfg(feature = "full")]
pub mod sync_fingerprint;
#[cfg(feature = "full")]
pub mod update_guard;
#[cfg(feature = "full")]
pub use full::*;

//! 插件宿主配套能力：文件读取、图片代理、视频缓存下载。
//!
//! 音源脚本的执行（QuickJS）与脚本 HTTP 桥在 [`crate::plugin_host`]；插件列表/索引由
//! Dart 侧 PluginStore（SharedPreferences，与桌面端同 key 同 schema）管理，
//! LX 直链解析由 Dart 编排层直接驱动插件引擎（对齐桌面端架构）。

pub mod error_patterns;
#[cfg(feature = "plugin_runtime")]
pub mod failure_ledger;
pub mod format_rules;
#[cfg(feature = "plugin_runtime")]
mod full;
#[cfg(feature = "plugin_runtime")]
pub mod resolve_plan;
#[cfg(feature = "plugin_runtime")]
pub mod runtime_rules;
#[cfg(feature = "plugin_runtime")]
pub mod sync_fingerprint;
#[cfg(feature = "plugin_runtime")]
pub mod update_guard;
#[cfg(feature = "plugin_runtime")]
pub use full::*;

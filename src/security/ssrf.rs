//! 出站 URL 防 SSRF 统一校验 re-export：实现已随插件宿主抽取到
//! 独立 crate `xy-plugin-host`（插件 HTTP 桥与音源直链共用本防线）。
//!
//! 保持 `xianyu_core::security::ssrf::*` 路径完全兼容，各端调用代码零改动。

pub use xy_plugin_host::ssrf::*;

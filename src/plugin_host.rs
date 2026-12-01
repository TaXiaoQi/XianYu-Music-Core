//! 插件宿主 re-export：实现已抽取到独立 crate `xy-plugin-host`，
//! 供服务端（XianYu-Music-Source-Server）与客户端共用同一份 QuickJS 引擎代码。
//!
//! 保持 `xianyu_core::plugin_host::*` 路径完全兼容，各端调用代码零改动。

pub use xy_plugin_host::plugin_host::*;

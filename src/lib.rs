//! 弦予音乐共享核心（xianyu_core）。
//!
//! 独立仓库：从移动端 `XianYu-Music-Mobile/rust` 抽取的纯逻辑模块，
//! 不依赖 Tauri / flutter_rust_bridge / 桌面窗口，可被 Desktop（Tauri）、
//! Mobile / Watch（flutter_rust_bridge）等宿主跨平台复用。
//!
//! 各客户端仓库以 git submodule 引用本仓库（如 `rust/core`），
//! FFI 桥接层（api/ + frb_generated.rs）留在各端薄壳 crate 中。

// 约定：中文测试函数名作为可读性约定保留（仅在单元测试编译时豁免命名检查）
#![cfg_attr(test, allow(non_snake_case))]

pub mod audio_convert;
pub mod cloud;
pub mod custom_fonts;
pub mod database;
pub mod dlna;
pub mod error;
pub mod fallback_verify;
pub mod filename_meta;
pub mod host_crypto;
pub mod leaderboard;
pub mod link_protocol; // XYW1 蓝牙帧协议（v2）编解码单点实现
pub mod mf_script;
pub mod music;
pub mod player;
pub mod plugin_host;
pub mod plugins;
pub mod rebind_match;
pub mod recognize;
pub mod remote;
pub mod s2t; // 简体→繁体转换算法（字表作参数）单点实现
pub mod security;
pub mod settings_store;
pub mod settings_sync;
pub mod statistics;
pub mod sync; // 自动同步触发面：DirtySection 枚举/防抖常量/变更→同步域映射单点
pub mod toolbox;
pub mod validation; // 账号字段校验单点实现
pub mod version;

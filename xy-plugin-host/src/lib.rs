//! 弦予音乐 QuickJS 音源插件宿主（xy-plugin-host）。
//!
//! 从 `xianyu_core::plugin_host` 抽取的独立 crate，供两端共用：
//!   - 客户端：Desktop（Tauri）/ Mobile / Watch（flutter_rust_bridge）经
//!     `xianyu_core`（re-export 本 crate）加载执行 LX / MusicFree 音源插件；
//!   - 服务端：XianYu-Music-Source-Server 直接依赖本 crate，在服务端
//!     QuickJS 执行同样的音源脚本插件。
//!
//! 模块划分：
//!   - [`plugin_host`]：插件引擎（每插件独立 AsyncRuntime + AsyncContext 完全
//!     隔离），host_shim.js 复刻浏览器环境，原生桥提供 HTTP / Cookie / Storage /
//!     zlib / TextDecoder / 随机字节 / 日志 / 延时；
//!   - [`ssrf`]：出站 URL 防 SSRF 统一校验（IP 字面量黑名单 + 校验期 DNS 钉住
//!     根除 rebinding + DoH 兜底），插件 HTTP 桥与音源直链共用本防线。
//!
//! 各端宿主差异（app_data 路径、凭证存储等）由调用方注入，本 crate 保持
//! 与端框架无关。

pub mod error;
pub mod plugin_host;
pub mod ssrf;

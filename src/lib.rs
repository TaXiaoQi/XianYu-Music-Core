//! 弦予音乐共享核心（xianyu_core）。
//!
//! 独立仓库：从移动端 `XianYu-Music-Mobile/rust` 抽取的纯逻辑模块，
//! 不依赖 Tauri / flutter_rust_bridge / 桌面窗口，可被 Desktop（Tauri）、
//! Mobile / Watch（flutter_rust_bridge）等宿主跨平台复用。
//!
//! 各客户端仓库以 git submodule 引用本仓库（如 `rust/core`），
//! FFI 桥接层（api/ + frb_generated.rs）留在各端薄壳 crate 中。
//!
//! 模块按能力 feature 裁剪（见 `Cargo.toml` 的“能力轴 / 预设”）：
//! 不启用任何 feature 即服务端纯契约子集；客户端按预设
//! （`full` / `client` / `watch` / `store` / `source_server`）只编译所需能力。

// 约定：中文测试函数名作为可读性约定保留（仅在单元测试编译时豁免命名检查）
#![cfg_attr(test, allow(non_snake_case))]

#[cfg(feature = "audio_codec")]
pub mod audio_codec; // 音频底层编解码/容器探测（QMC2 解密、DSD 探测）
#[cfg(feature = "audio_convert")]
pub mod audio_convert; // 音频格式转换（WAV/FLAC/MP3 等纯 Rust 编解码）
pub mod build_info; // 构建渠道 / 构建标识（官方构建与社区自编译隔离）
pub mod cloud; // 云盘 provider（百度/阿里/夸克/123 等；增强能力由 cloud_drive 门控）
#[cfg(feature = "control_channel")]
pub mod control_channel; // 桌面远控通道协议/加密共享原语
#[cfg(feature = "client_extras")]
pub mod custom_fonts; // 自定义字体加载
#[cfg(feature = "database")]
pub mod database; // SQLite 迁移 / schema / 数据重置
#[cfg(feature = "dlna")]
pub mod dlna; // DLNA 双向投屏（SSDP / HTTP / DMR）
pub mod error; // CoreError / ErrorCode 统一错误模型
pub mod fallback_verify; // 兜底模块签名校验
#[cfg(feature = "filename_meta")]
pub mod filename_meta; // 文件名元数据解析
#[cfg(feature = "host_crypto")]
pub mod host_crypto; // 平台签名 / 加密算法
pub mod http; // 通用出站 HTTP 封装（SSRF 校验 / 手动重定向 / Cookie）
#[cfg(feature = "client_extras")]
pub mod leaderboard; // 排行榜 payload 归一化
#[cfg(feature = "client_extras")]
pub mod link_protocol; // XYW1 蓝牙帧协议（v2）编解码单点实现
pub mod mf_script; // 音乐源脚本解析
pub mod music; // 曲库 / 歌词 / 歌单 / 封面等音乐领域逻辑（子模块按能力裁剪）
#[cfg(feature = "player")]
pub mod player; // 播放管线（解码 / 输出 / 音效 / 缓存）
#[cfg(feature = "plugin_runtime")]
pub mod plugin_host; // 插件宿主兼容导出
pub mod plugins; // 插件规则 / 失败账本 / 更新守卫
#[cfg(feature = "client_extras")]
pub mod rebind_match; // 重新绑定匹配
#[cfg(feature = "recognize")]
pub mod recognize; // 听歌识曲相关
#[cfg(feature = "remote")]
pub mod remote; // WebDAV 远程曲库
#[cfg(feature = "s2t")]
pub mod s2t; // 简体→繁体转换算法（字表作参数）单点实现
pub mod security; // 路径校验 / SSRF 出站防护
#[cfg(feature = "settings_store")]
pub mod settings_store; // 设置键值存储
#[cfg(feature = "client_extras")]
pub mod settings_sync; // 设置同步
#[cfg(feature = "statistics")]
pub mod statistics; // 听歌统计
#[cfg(feature = "client_extras")]
pub mod sync; // 自动同步触发面：DirtySection 枚举/防抖常量/变更→同步域映射单点
#[cfg(feature = "text_encoding")]
pub mod text_encoding; // 通用文本编码修复（Latin-1/GBK 乱码自愈）
#[cfg(feature = "toolbox")]
pub mod toolbox; // 下载 / 重命名 / QMC 解密等工具
pub mod trial; // 30 天全功能试用状态计算（本地 + 服务端时间合并）
#[cfg(feature = "client_extras")]
pub mod validation; // 账号字段校验单点实现
pub mod version; // 版本号比较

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

pub mod audio_convert; // 音频格式转换（WAV/FLAC/MP3 等纯 Rust 编解码）
pub mod build_info; // 构建渠道 / 构建标识（官方构建与社区自编译隔离）
pub mod cloud; // 云盘 provider（百度/阿里/夸克/123 等）
pub mod custom_fonts; // 自定义字体加载
pub mod database; // SQLite 迁移 / schema / 数据重置
pub mod dlna; // DLNA 双向投屏（SSDP / HTTP / DMR）
pub mod error; // CoreError / ErrorCode 统一错误模型
pub mod fallback_verify; // 兜底模块签名校验
pub mod filename_meta; // 文件名元数据解析
pub mod host_crypto; // 平台签名 / 加密算法
pub mod leaderboard; // 排行榜 payload 归一化
pub mod link_protocol; // XYW1 蓝牙帧协议（v2）编解码单点实现
pub mod mf_script; // 音乐源脚本解析
pub mod music; // 曲库 / 歌词 / 歌单 / 封面等音乐领域逻辑
pub mod player; // 播放管线（解码 / 输出 / 音效 / 缓存）
pub mod plugin_host; // 插件宿主兼容导出
pub mod plugins; // 插件规则 / 失败账本 / 更新守卫
pub mod rebind_match; // 重新绑定匹配
pub mod recognize; // 听歌识曲相关
pub mod remote; // WebDAV 远程曲库
pub mod s2t; // 简体→繁体转换算法（字表作参数）单点实现
pub mod security; // 路径校验 / SSRF 出站防护
pub mod settings_store; // 设置键值存储
pub mod settings_sync; // 设置同步
pub mod statistics; // 听歌统计
pub mod sync; // 自动同步触发面：DirtySection 枚举/防抖常量/变更→同步域映射单点
pub mod toolbox; // 下载 / 重命名 / QMC 解密等工具
pub mod trial; // 30 天全功能试用状态计算（本地 + 服务端时间合并）
pub mod validation; // 账号字段校验单点实现
pub mod version; // 版本号比较

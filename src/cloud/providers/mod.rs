//! 各网盘业务实现子模块（每盘一个文件）。
//!
//! 子模块同时承载该盘的业务 op 与分享辅助；登录状态机统一位于
//! `cloud::login` 下按盘同名的子模块。

#[cfg(feature = "cloud_drive")]
pub mod aliyun;
#[cfg(feature = "cloud_drive")]
pub mod baidu;
#[cfg(feature = "cloud_drive")]
pub mod ecloud189;
pub mod lanzou;
#[cfg(feature = "cloud_drive")]
pub mod mobile139;
#[cfg(feature = "cloud_drive")]
pub mod pan123;
#[cfg(feature = "cloud_drive")]
pub mod pikpak;
#[cfg(feature = "cloud_drive")]
pub mod quark_uc;
#[cfg(feature = "cloud_drive")]
pub mod thunder;
#[cfg(feature = "cloud_drive")]
pub mod weiyun;

//! 插件宿主统一错误类型（独立 crate 与核心 `xianyu_core::error::CommandError` 对齐的
//! 轻量错误结构：Display/Deref/Serialize + 常用 `From` 转换）。
//!
//! 与核心 error 的差别：宿主不依赖核心 crate（依赖方向 core → xy-plugin-host），
//! 因此保留本独立类型；核心在边界处通过 `From<HostError> for CommandError` 接入。

use std::fmt;
use std::ops::Deref;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HostError {
    pub message: String,
}

impl HostError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HostError {}

impl Deref for HostError {
    type Target = str;
    fn deref(&self) -> &str {
        &self.message
    }
}

impl AsRef<str> for HostError {
    fn as_ref(&self) -> &str {
        &self.message
    }
}

impl PartialEq<str> for HostError {
    fn eq(&self, other: &str) -> bool {
        self.message == other
    }
}

impl PartialEq<&str> for HostError {
    fn eq(&self, other: &&str) -> bool {
        self.message == *other
    }
}

impl PartialEq<String> for HostError {
    fn eq(&self, other: &String) -> bool {
        self.message == *other
    }
}

impl From<HostError> for String {
    fn from(err: HostError) -> Self {
        err.message
    }
}

impl From<String> for HostError {
    fn from(err: String) -> Self {
        Self::new(err)
    }
}

impl From<&str> for HostError {
    fn from(err: &str) -> Self {
        Self::new(err)
    }
}

impl From<std::io::Error> for HostError {
    fn from(err: std::io::Error) -> Self {
        Self::new(err.to_string())
    }
}

impl From<serde_json::Error> for HostError {
    fn from(err: serde_json::Error) -> Self {
        Self::new(err.to_string())
    }
}

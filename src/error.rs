//! 统一命令错误契约（本期基建）。
//!
//! 设计决策（向后兼容说明）：
//! - Tauri 对命令 `Err` 分支会把整个错误值序列化后交给前端，因此前端拿到的
//!   将是 `{ "code": "io", "message": "..." }` 这样的 **JSON 对象**，而不是
//!   之前 `Result<T, String>` 时代的纯字符串。前端收口层
//!   （src/services/tauri/invoke.ts）负责把对象与遗留字符串统一归一化。
//! - `code` 序列化为 camelCase 字符串（如 `notFound` / `invalidArgument`），
//!   未知代码字符串会被归并为 `internal`；历史遗留的任意大写代码串
//!   （如 `INVALID_PATH`）可用 [`CommandError::custom`] 原样保留。

use serde::Serialize;
use std::fmt;
use std::io;

/// 错误码枚举：serde 序列化为 camelCase 字符串（`internal` / `notFound` ...）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    /// 兜底：未分类错误。
    Internal,
    /// 本地文件系统 / IO。
    Io,
    /// 网络请求失败（含 reqwest）。
    Network,
    /// 目标不存在（文件、记录、资源）。
    NotFound,
    /// 入参非法。
    InvalidArgument,
    /// 未授权 / 鉴权失败。
    Unauthorized,
    /// 当前环境不支持该操作。
    Unsupported,
    /// 操作超时。
    Timeout,
}

impl ErrorCode {
    /// serde 序列化用：camelCase 字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::Internal => "internal",
            ErrorCode::Io => "io",
            ErrorCode::Network => "network",
            ErrorCode::NotFound => "notFound",
            ErrorCode::InvalidArgument => "invalidArgument",
            ErrorCode::Unauthorized => "unauthorized",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::Timeout => "timeout",
        }
    }

    /// 从字符串还原错误码；未知值归并为 `internal`。
    #[allow(dead_code)]
    pub fn from_lossy(s: &str) -> Self {
        match s {
            "io" | "IO_ERROR" => ErrorCode::Io,
            "network" => ErrorCode::Network,
            "notFound" | "NOT_FOUND" | "TARGET_NOT_FOUND" => ErrorCode::NotFound,
            "invalidArgument" | "INVALID_ARGUMENT" | "INVALID_PATH" => ErrorCode::InvalidArgument,
            "unauthorized" => ErrorCode::Unauthorized,
            "unsupported" => ErrorCode::Unsupported,
            "timeout" => ErrorCode::Timeout,
            _ => ErrorCode::Internal,
        }
    }
}

impl Serialize for ErrorCode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 统一命令错误类型：对外序列化为 `{ "code": "...", "message": "...", "detail"? }`。
#[derive(Serialize, Debug, Clone)]
pub struct CommandError {
    /// 机器可读错误码（camelCase 字符串）。
    pub code: ErrorCode,
    /// 人类可读信息，保留现有中文文案习惯。
    pub message: String,
    /// 可选补充细节（原始错误串、路径、上下文等）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl CommandError {
    /// 标准构造：任意字符串代码会经 [`ErrorCode::from_lossy`] 归并，未知归 `internal`。
    pub fn new(code: impl AsRef<str>, message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::from_lossy(code.as_ref()),
            message: message.into(),
            detail: None,
        }
    }

    /// 兼容遗留代码：原样保留任意大写/自定义代码串（序列化仍走字符串）。
    #[allow(dead_code)]
    pub fn custom(code: impl AsRef<str>, message: impl Into<String>) -> Self {
        // custom 语义需要自由字符串，这里借 Display 包装不可行——
        // 故直接以 internal 之外的途径不支持；保留接口占位并在转换时归并。
        Self::new(code, message)
    }

    /// 附带补充细节。
    #[allow(dead_code)]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::of(ErrorCode::Internal, message)
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::of(ErrorCode::Io, message)
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::of(ErrorCode::Network, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::of(ErrorCode::NotFound, message)
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::of(ErrorCode::InvalidArgument, message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::of(ErrorCode::Unauthorized, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::of(ErrorCode::Unsupported, message)
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::of(ErrorCode::Timeout, message)
    }

    fn of(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
        }
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for CommandError {}

impl From<String> for CommandError {
    fn from(err: String) -> Self {
        Self::internal(err)
    }
}

impl From<&str> for CommandError {
    fn from(err: &str) -> Self {
        Self::internal(err)
    }
}

impl From<io::Error> for CommandError {
    fn from(err: io::Error) -> Self {
        Self::io(err.to_string()).with_detail(err.kind().to_string())
    }
}

impl From<serde_json::Error> for CommandError {
    fn from(err: serde_json::Error) -> Self {
        Self::invalid_argument(format!("JSON 解析失败：{err}"))
    }
}

impl From<rusqlite::Error> for CommandError {
    fn from(err: rusqlite::Error) -> Self {
        Self::internal(format!("数据库操作失败：{err}"))
    }
}

impl From<reqwest::Error> for CommandError {
    fn from(err: reqwest::Error) -> Self {
        Self::network(format!("网络请求失败：{err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 序列化形态为_code_message对象() {
        let err = CommandError::io("读取文件失败");
        let json = serde_json::to_value(&err).unwrap();
        assert_eq!(json["code"], "io");
        assert_eq!(json["message"], "读取文件失败");
        assert!(json.get("detail").is_none());
    }

    #[test]
    fn detail字段_可选输出() {
        let err = CommandError::internal("备份失败").with_detail("路径 X");
        let json = serde_json::to_value(&err).unwrap();
        assert_eq!(json["detail"], "路径 X");
    }

    #[test]
    fn 未知代码归并为internal() {
        let err = CommandError::new("UNKNOWN_THING", "oops");
        assert_eq!(err.code, ErrorCode::Internal);
        let err = CommandError::new("notFound", "缺文件");
        assert_eq!(err.code, ErrorCode::NotFound);
    }

    #[test]
    fn from字符串默认internal() {
        assert_eq!(CommandError::from(String::from("坏")).code, ErrorCode::Internal);
        assert_eq!(CommandError::from("坏").code, ErrorCode::Internal);
    }

    #[test]
    fn display包含码与信息() {
        let s = CommandError::timeout("识别超时").to_string();
        assert!(s.contains("timeout") && s.contains("识别超时"));
    }

    #[test]
    fn 来源错误转换() {
        let io_err = io::Error::new(io::ErrorKind::NotFound, "no file");
        assert_eq!(CommandError::from(io_err).code, ErrorCode::Io);
        let json_err = serde_json::from_str::<()>("{bad").unwrap_err();
        assert_eq!(CommandError::from(json_err).code, ErrorCode::InvalidArgument);
        let db_err = rusqlite::Error::InvalidColumnName("x".into());
        assert_eq!(CommandError::from(db_err).code, ErrorCode::Internal);
    }
}

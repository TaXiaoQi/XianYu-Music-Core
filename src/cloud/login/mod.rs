//! 网盘登录状态机（Core 单点）：从桌面 TS providers 下沉的登录/凭据组装逻辑。
//!
//! 所有登录类 op 仍经 `cloud_proxy` 分发，请求/响应契约不变：
//! `{ provider, op, cred: {}, params }` → `{ result: {...} }`。
//!
//! 登录结果载荷（`result`）：
//! - `{ "status": "account", "account": CloudAccount }`：登录完成；
//! - `{ "status": "smsRequired", "username": "...", "hint": "..."? }`：需要短信二次校验；
//! - `{ "status": "ok" }`：无需返回账号的登录子步骤（如重发验证码）。
//!
//! 语义对齐 Mobile 全量版 `packages/xianyu_client_shared/lib/cloud_providers/*.dart`；
//! 日志脱敏沿用 cloud 模块约定：不输出 cred / cookie / token。
//!
//! 模块按网盘拆分：`ecloud189` / `mobile139` / `pikpak` / `pan123` / `lanzou` /
//! `thunder` / `aliyun` / `weiyun` / `quark_uc` / `baidu`；公共工具与限频/HTTP
//! 辅助分别在 `common` / `gate` / `request`。

use crate::cloud::types::{CloudOut, CloudReq};

use common::{fields_from_req, lerr, login_reply_json, LResult};

mod aliyun;
mod baidu;
mod common;
mod ecloud189;
mod gate;
mod lanzou;
mod mobile139;
mod pan123;
mod pikpak;
mod quark_uc;
mod request;
mod thunder;
mod weiyun;

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

pub use common::LoginReply;

/// 登录类 op（与业务 op 共用 cloud_proxy 入口，CloudReq::parse 白名单）。
pub const LOGIN_OPS: &[&str] = &[
    "login_with_fields",
    "complete_login",
    "submit_sms_code",
    "resend_device_sms",
    "send_login_sms",
];

pub fn is_login_op(op: &str) -> bool {
    LOGIN_OPS.contains(&op)
}

fn unsupported_webview() -> (i32, String) {
    lerr("该盘不支持 WebView 登录")
}

fn unsupported_password() -> (i32, String) {
    lerr("该盘不支持账密登录")
}

fn unsupported_sms() -> (i32, String) {
    lerr("该盘不支持短信验证码")
}

fn unknown_op() -> (i32, String) {
    (400, "未知操作".to_string())
}

async fn dispatch_reply(req: &CloudReq) -> LResult<LoginReply> {
    match req.provider.as_str() {
        "ecloud189" => match req.op.as_str() {
            "login_with_fields" => {
                let fields = fields_from_req(req);
                ecloud189::ecloud_login_with_fields(&fields).await
            }
            "submit_sms_code" => ecloud189::ecloud_submit_sms_code(req).await,
            "resend_device_sms" => ecloud189::ecloud_resend_device_sms(req).await,
            "complete_login" => Err(unsupported_webview()),
            "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "mobile139" => match req.op.as_str() {
            "login_with_fields" => {
                let fields = fields_from_req(req);
                mobile139::mobile139_login_with_fields(&fields).await
            }
            "submit_sms_code" => mobile139::mobile139_submit_sms_code(req).await,
            "resend_device_sms" => mobile139::mobile139_resend_device_sms(req).await,
            "complete_login" => mobile139::mobile139_complete_login(req),
            "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "pikpak" | "pan123" | "lanzou" => match req.op.as_str() {
            "login_with_fields" => {
                let fields = fields_from_req(req);
                match req.provider.as_str() {
                    "pikpak" => pikpak::pikpak_login_with_fields(&fields).await,
                    "pan123" => pan123::pan123_login_with_fields(&fields).await,
                    _ => lanzou::lanzou_login_with_fields(&fields).await,
                }
            }
            "complete_login" => Err(unsupported_webview()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "thunder" => match req.op.as_str() {
            "complete_login" => thunder::thunder_complete_login(req),
            "login_with_fields" => Err(unsupported_password()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "aliyun" => match req.op.as_str() {
            "complete_login" => aliyun::aliyun_complete_login(req),
            "login_with_fields" => Err(unsupported_password()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "quark" | "uc" => match req.op.as_str() {
            "complete_login" => quark_uc::quark_complete_login(req).await,
            "login_with_fields" => Err(unsupported_password()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "weiyun" => match req.op.as_str() {
            "complete_login" => weiyun::weiyun_complete_login(req),
            "login_with_fields" => Err(unsupported_password()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        "baidu" => match req.op.as_str() {
            "complete_login" => baidu::baidu_complete_login(req).await,
            "login_with_fields" => Err(unsupported_password()),
            "submit_sms_code" | "resend_device_sms" | "send_login_sms" => Err(unsupported_sms()),
            _ => Err(unknown_op()),
        },
        other => Err((404, format!("未知网盘: {other}"))),
    }
}

/// 登录类 op 统一入口：成功时 `CloudOut.result` 为 `LoginReply` 载荷。
pub async fn dispatch(req: &CloudReq) -> LResult<CloudOut> {
    let reply = dispatch_reply(req).await?;
    Ok(CloudOut::plain(login_reply_json(reply)))
}

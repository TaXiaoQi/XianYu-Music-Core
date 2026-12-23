//! 登录单测公共辅助（各盘测试文件共用）。

use serde_json::Value;

use crate::cloud::login::dispatch;
use crate::cloud::types::CloudReq;

use super::common::utf8_b64;

pub(super) fn req(provider: &str, op: &str, params: Value) -> CloudReq {
    CloudReq {
        provider: provider.to_string(),
        op: op.to_string(),
        cred: serde_json::json!({}),
        params,
    }
}

pub(super) async fn reply(provider: &str, op: &str, params: Value) -> Result<Value, (i32, String)> {
    let out = dispatch(&req(provider, op, params)).await?;
    Ok(out.result)
}

pub(super) fn basic_auth(phone: &str, token: &str) -> String {
    format!("Basic {}", utf8_b64(&format!("pc:{phone}:{token}")))
}

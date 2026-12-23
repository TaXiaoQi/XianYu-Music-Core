//! 登录 HTTP 请求辅助（手动跟随重定向，对齐 Dart cloud_http / app_http）。

use serde_json::{Map, Value};
use url::Url;

use crate::cloud::http::{self, Body, Outbound};

use super::common::{lerr, net_err, LResult};

pub(super) fn same_origin(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (Url::parse(a), Url::parse(b)) else {
        return false;
    };
    ua.scheme().eq_ignore_ascii_case(ub.scheme())
        && ua
            .host_str()
            .map(str::to_ascii_lowercase)
            .eq(&ub.host_str().map(str::to_ascii_lowercase))
        && ua.port_or_known_default() == ub.port_or_known_default()
}

pub(super) fn safe_redirect_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(k, _)| {
            matches!(
                k.to_ascii_lowercase().as_str(),
                "user-agent" | "accept" | "accept-language"
            )
        })
        .cloned()
        .collect()
}

pub(super) async fn request_follow(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<Body>,
) -> LResult<Outbound> {
    const MAX_REDIRECTS: usize = 5;
    let mut current = url.to_string();
    let mut method = method.to_ascii_uppercase();
    let mut body = body;
    let mut hop_headers = headers.to_vec();
    let mut redirect_cookies: Vec<String> = Vec::new();

    for hop in 0..=MAX_REDIRECTS {
        let resp = http::request(&method, &current, &hop_headers, body.as_ref())
            .await
            .map_err(net_err)?;
        if !(300..400).contains(&resp.status) {
            let mut out = resp;
            let mut all = redirect_cookies;
            all.append(&mut out.set_cookies);
            out.set_cookies = all;
            return Ok(out);
        }
        redirect_cookies.extend(resp.set_cookies.iter().cloned());
        let Some(loc) = resp.location().filter(|l| !l.is_empty()) else {
            return Err(lerr(format!(
                "网络请求失败: 重定向缺少 Location: {current}"
            )));
        };
        if hop == MAX_REDIRECTS {
            return Err(lerr(format!("网络请求失败: 重定向次数超限: {current}")));
        }
        if resp.status == 303 || (resp.status == 302 && method.as_str() != "GET") {
            method = "GET".to_string();
            body = None;
        }
        let next = Url::parse(&current)
            .and_then(|base| base.join(&loc))
            .map(|u| u.to_string())
            .map_err(|_| lerr(format!("网络请求失败: 重定向地址无效: {loc}")))?;
        let changed = !same_origin(&current, &next);
        let downgrade = Url::parse(&current)
            .map(|u| u.scheme().eq_ignore_ascii_case("https"))
            .unwrap_or(false)
            && Url::parse(&next)
                .map(|u| !u.scheme().eq_ignore_ascii_case("https"))
                .unwrap_or(true);
        if changed && body.is_some() && method.as_str() != "GET" && method.as_str() != "HEAD" {
            return Err(lerr(format!(
                "网络请求失败: 拒绝跨源重定向携带请求体: {next}"
            )));
        }
        if changed || downgrade {
            hop_headers = safe_redirect_headers(&hop_headers);
        }
        current = next;
    }
    Err(lerr(format!("网络请求失败: 请求未完成: {url}")))
}

pub(super) async fn get_follow(url: &str, headers: &[(String, String)]) -> LResult<Outbound> {
    request_follow("GET", url, headers, None).await
}

pub(super) async fn post_form(
    url: &str,
    headers: &[(String, String)],
    form: Vec<(String, String)>,
) -> LResult<Outbound> {
    request_follow("POST", url, headers, Some(Body::Form(form))).await
}

pub(super) async fn post_json(
    url: &str,
    headers: &[(String, String)],
    body: Value,
) -> LResult<Outbound> {
    request_follow("POST", url, headers, Some(Body::Json(body))).await
}

pub(super) async fn post_raw(
    url: &str,
    headers: &[(String, String)],
    body: String,
) -> LResult<Outbound> {
    request_follow("POST", url, headers, Some(Body::Raw(body))).await
}

pub(super) fn resp_json_map(resp: &Outbound) -> LResult<Map<String, Value>> {
    let v: Value = serde_json::from_str(&resp.body).map_err(|_| lerr("接口返回格式异常"))?;
    match v {
        Value::Object(m) => Ok(m),
        _ => Err(lerr("接口返回格式异常")),
    }
}

pub(super) fn resolve_url(base: &str, location: &str) -> LResult<String> {
    Url::parse(base)
        .and_then(|u| u.join(location))
        .map(|u| u.to_string())
        .map_err(|_| lerr(format!("网络请求失败: 重定向地址无效: {location}")))
}

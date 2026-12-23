// 百度网盘 provider（双轨凭据）。
//
// - OAuth 轨（cred 含 accessToken/refreshToken）：开放平台 xpan API，
//   access_token 鉴权——登录凭据不受网页风控降权影响（WebView 会话
//   签发的 BDUSS 被百度服务端系统性拒绝，任何 API 通道 errno=-6）。
//   access_token 30 天有效，过期用 refresh_token 续（百度刷新会轮换
//   refresh_token，新凭据经 rotated_cred 带回落盘）。
//   注意：xpan 无搜索/分享 API，且 filemetas 有应用沙箱（默认仅
//   /apps/<应用名> 目录）——OAuth 轨 search/parse_share/transfer_share
//   明确报错，direct_link 依赖全盘权限申请结果。
// - Cookie 轨（cred 含 BDUSS）：网页 API（手填 Cookie 的账号），
//   分享列表/转存/搜索全功能保留。
//
// 移植自移动端 providers/baidu_provider.dart。关键行为对齐点：
// - parse_share 先 share/verify 换 randsk（BDCLND），再以
//   `Cookie: <登录态>; BDCLND=<urlencoded>` 拉 share/list；
// - 分享文件 token 存 `<shareid>:<from>`，转存时拆出 from（split(':').last）；
// - 转存前 ensureDir 建 /apps/弦予音乐（errno 12/-8 = 目录已存在可继续），
//   转存 sekey 是 verify 换来的 randsk，不是提取码本身；
// - 直链走 /api/download（gettemplatevariable 下发 sign1/sign3 →
//   RC4+base64 铸 sign），host 命中 d2-ant/speed-limited 判限速；播放
//   下载 UA 用 netdisk;P2SP;2.2.91.136;android-android；
// - 日志不打 cred/cookie 内容。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::{json, Value};

use super::super::http;
use super::super::types::{
    direct_link_json, file_json, list_result_json, share_parse_json, CloudOut, CloudReq,
};
use super::super::{biz_err, pre_parse_share, require_cred};

const APP_ID: &str = "250528";
const SAVE_DIR: &str = "/apps/弦予音乐";
// 客户端不内置 OAuth 密钥：client_id / client_secret 绝不编译期嵌入二进制
// （option_env! / 源码常量 / --dart-define 都会被提取）。code→token 与
// refresh_token 续期应由服务端完成；仅当调用方在运行时通过环境变量提供
// XIANYU_BAIDU_APPKEY / XIANYU_BAIDU_APPSECRET 时才允许刷新（移动端不提供，
// 直接返回明确的重新绑定提示）。
// 统一移动 UA：百度网页会话与创建环境 UA 绑定——移动端 WebView（安卓
// UA）种的 Cookie 用桌面 UA 请求会判定会话无效（/disk/main 302 循环、
// api/list errno=-6）；实测移动 UA 对 WebView 与电脑浏览器种的 Cookie
// 均兼容，网页通道统一走移动 UA。
const UA: &str =
    "Mozilla/5.0 (Linux; Android 13; M2102K1C) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36";
// xpan dlink 下载校验 UA 前缀（开放平台规则：下载请求 UA 须为 netdisk 系）。
const NETDISK_UA: &str = "netdisk;P2SP;2.2.91.136;android-android;";

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// OAuth 轨判定：cred 带 refreshToken / accessToken 即为 OAuth 凭据。
fn is_oauth(cred: &Value) -> bool {
    cred.get("refreshToken")
        .and_then(Value::as_str)
        .map(|s| !s.is_empty())
        .unwrap_or(false)
        || cred
            .get("accessToken")
            .and_then(Value::as_str)
            .map(|s| !s.is_empty())
            .unwrap_or(false)
}

/// xpan 业务请求头（access_token 走 query，无需 Cookie）。UA/Referer
/// 对齐声影音乐实测组合（pan.baidu.com 系）——无 Cookie 会话绑定问题。
fn oauth_headers() -> Vec<(String, String)> {
    vec![
        ("User-Agent".into(), "pan.baidu.com".into()),
        ("Referer".into(), "https://pan.baidu.com/".into()),
    ]
}

/// 换 access_token：缓存有效直接用；否则用 refresh_token 续新，
/// 新凭据集交由调用方放进 rotated_cred（百度刷新轮换 refresh_token）。
async fn access_token(cred: &Value) -> Result<(String, Option<Value>), (i32, String)> {
    let cached = cred
        .get("accessToken")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let expire_ms: i64 = cred
        .get("accessExpireMs")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if !cached.is_empty() && now_ms() < expire_ms {
        return Ok((cached, None));
    }
    let refresh_token = cred
        .get("refreshToken")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if refresh_token.is_empty() {
        return Err(biz_err("登录凭据缺失，请重新绑定"));
    }
    // 运行时环境变量（不编译期嵌入二进制）；移动端不设置 → 明确提示重新绑定。
    let client_id = std::env::var("XIANYU_BAIDU_APPKEY").unwrap_or_default();
    let client_secret = std::env::var("XIANYU_BAIDU_APPSECRET").unwrap_or_default();
    if client_id.is_empty() || client_secret.is_empty() {
        return Err(biz_err(
            "百度授权已过期，请重新绑定（客户端不内置 OAuth 续期密钥）",
        ));
    }
    // 百度 OAuth token 接口只从 URL query 取参：POST form body 里的
    // grant_type 会被无视，报 unsupported_grant_type（与 Dart 侧登录
    // 交换同款问题，2026-10-29 实测）。参数全部拼 query 走 GET。
    let q = format!(
        "grant_type=refresh_token&refresh_token={}&client_id={}&client_secret={}",
        http::url_encode(&refresh_token),
        http::url_encode(&client_id),
        http::url_encode(&client_secret),
    );
    let resp = http::get(
        &format!("https://openapi.baidu.com/oauth/2.0/token?{q}"),
        &[("User-Agent".into(), UA.into())],
    )
    .await
    .map_err(biz_err)?;
    if !resp.is_ok() {
        return Err(biz_err(format!("凭据续期失败(http={})", resp.status)));
    }
    let j = resp.json().map_err(biz_err)?;
    let access = j
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if access.is_empty() {
        // 百度错误响应：{"error":"expired_token","error_description":"..."}
        let desc = j
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or("");
        return Err(biz_err(format!(
            "登录已过期，请重新绑定{}",
            if desc.is_empty() {
                String::new()
            } else {
                format!("（{desc}）")
            }
        )));
    }
    let new_refresh = j
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or(&refresh_token)
        .to_string();
    let expires_in = j
        .get("expires_in")
        .and_then(Value::as_i64)
        .unwrap_or(2_592_000);
    let s = |k: &str| {
        cred.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let new_cred = json!({
        "refreshToken": new_refresh,
        "accountId": s("accountId"),
        "nickname": s("nickname"),
        "accessToken": access,
        "accessExpireMs": (now_ms() + expires_in * 1000).to_string(),
    });
    Ok((access, Some(new_cred)))
}

/// xpan 请求 URL 拼接（纯函数，单测断言）：access_token + 业务参数
/// （method 也走 query，如 xpan_url("file", at, &[("method","list"), ...])）。
fn xpan_url(path: &str, access: &str, extra: &[(&str, &str)]) -> String {
    let mut url = format!("https://pan.baidu.com/rest/2.0/xpan/{path}?access_token={access}");
    for (k, v) in extra {
        url.push_str(&format!("&{k}={}", http::url_encode(v)));
    }
    url
}

/// `(x ?? '').toString()`：字符串原样、数值/布尔取字面量、其余为空串。
fn jstr(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// Dart `as num?` 转 i64（兼容小数形态）。
fn num_i64(v: Option<&Value>) -> Option<i64> {
    let v = v?;
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))
}

/// 凭据失效 errno：-6 身份验证失败（BDUSS 被拒/缺失，bdstoken 拿不到也
/// 落在这里），111 登录态过期。统一映射为简短重绑提示。
fn cred_expired(errno: i64) -> bool {
    errno == -6 || errno == 111
}

/// `a ?? b ?? ''` 的字符串版（仅跳过 null，空串不跳）。
fn coalesce_jstr(a: Option<&Value>, b: Option<&Value>) -> String {
    match a.filter(|v| !v.is_null()) {
        Some(v) => jstr(Some(v)),
        None => jstr(b),
    }
}

fn cred_pairs(cred: &Value) -> Vec<(String, String)> {
    cred.as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// 通用请求头（UA / Referer disk/main / Cookie）。
fn auth_headers(cred: &Value) -> Vec<(String, String)> {
    vec![
        ("User-Agent".into(), UA.into()),
        ("Referer".into(), "https://pan.baidu.com/disk/main".into()),
        ("Cookie".into(), http::cookie_header(&cred_pairs(cred))),
    ]
}

/// 分享接口请求头（Referer 为 pan.baidu.com 根路径）。
fn share_headers(cookie: &str) -> Vec<(String, String)> {
    vec![
        ("User-Agent".into(), UA.into()),
        ("Referer".into(), "https://pan.baidu.com/".into()),
        ("Cookie".into(), cookie.to_string()),
    ]
}

/// 登录态 Cookie 拼 BDCLND（verify 换来的 randsk，URL 编码后追加）。
fn cookie_with_randsk(base: &str, randsk: &str) -> String {
    if randsk.is_empty() {
        base.to_string()
    } else {
        format!("{base}; BDCLND={}", http::url_encode(randsk))
    }
}

async fn validate(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    require_cred(req)?;
    // OAuth 轨：uinfo 探活。
    if is_oauth(&req.cred) {
        let (at, rotated) = access_token(&req.cred).await?;
        let url = xpan_url("nas", &at, &[("method", "uinfo")]);
        let ok = match http::get(&url, &oauth_headers()).await {
            Ok(resp) => resp.is_ok(),
            Err(_) => false,
        };
        return Ok(CloudOut {
            result: json!({ "valid": ok }),
            rotated_cred: rotated,
        });
    }
    // Cookie 轨：quota 探活。Dart 侧 try/catch 全吞：网络失败/JSON
    // 异常一律 valid=false。
    let url = "https://pan.baidu.com/api/quota?checkfree=1&checkexpire=1&clienttype=0&app_id=250528&web=1";
    let ok = match http::get(url, &auth_headers(&req.cred)).await {
        Ok(resp) => {
            resp.is_ok()
                && resp
                    .json()
                    .map(|j| num_i64(j.get("errno")) == Some(0))
                    .unwrap_or(false)
        }
        Err(_) => false,
    };
    Ok(CloudOut::plain(json!({ "valid": ok })))
}

/// xpan file list 条目 → CloudFile（映射纯函数，单测断言）。响应字段
/// path 即文件全路径（无独立 parent 字段），parentId 一并带 path。
fn file_from_xpan_item(e: &Value) -> Value {
    let path = jstr(e.get("path"));
    file_json(
        &jstr(e.get("fs_id")),
        &jstr(e.get("server_filename")),
        num_i64(e.get("isdir")) == Some(1),
        num_i64(e.get("size")).unwrap_or(0),
        Some(&path),
        Some(&path),
        None,
    )
}

async fn list_dir(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    require_cred(req)?;
    let dir = {
        let p = req.param_str("path");
        if p.is_empty() {
            "/".to_string()
        } else {
            p
        }
    };
    // OAuth 轨：xpan file list，游标为 start 偏移。
    if is_oauth(&req.cred) {
        let (at, rotated) = access_token(&req.cred).await?;
        let start: i64 = req.param_str("cursor").parse().unwrap_or(0);
        let url = xpan_url(
            "file",
            &at,
            &[
                ("method", "list"),
                ("dir", &dir),
                ("order", "name"),
                ("desc", "0"),
                ("limit", "100"),
                ("start", &start.to_string()),
                ("web", "1"),
            ],
        );
        let resp = http::get(&url, &oauth_headers()).await.map_err(biz_err)?;
        if !resp.is_ok() {
            return Err(biz_err(format!("目录列表请求失败(http={})", resp.status)));
        }
        let j = resp.json().map_err(biz_err)?;
        let errno = num_i64(j.get("errno")).unwrap_or(-1);
        if errno != 0 {
            if cred_expired(errno) {
                return Err(biz_err("登录已过期，请重新绑定"));
            }
            let msg = if errno == -7 {
                "目录不存在"
            } else if errno == 2 {
                "参数错误（应用可能无全盘权限，文件需在应用沙箱目录内）"
            } else {
                "目录列表请求失败"
            };
            return Err(biz_err(format!("{msg}(errno={errno})")));
        }
        let list = j
            .get("list")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let files: Vec<Value> = list.iter().map(file_from_xpan_item).collect();
        let next_cursor = if files.len() >= 100 {
            Some((start + 100).to_string())
        } else {
            None
        };
        return Ok(CloudOut {
            result: list_result_json(files, next_cursor),
            rotated_cred: rotated,
        });
    }
    // Cookie 轨：网页 /api/list，游标为页码。
    let page: i64 = req.param_str("cursor").parse().unwrap_or(1);
    let url = format!(
        "https://pan.baidu.com/api/list?clienttype=0&app_id={APP_ID}&web=1&order=name&desc=0&dir={}&limit=100&page={page}",
        http::url_encode(&dir)
    );
    let resp = http::get(&url, &auth_headers(&req.cred))
        .await
        .map_err(biz_err)?;
    if !resp.is_ok() {
        return Err(biz_err(format!("目录列表请求失败(http={})", resp.status)));
    }
    let j = resp.json().map_err(biz_err)?;
    let errno = num_i64(j.get("errno")).unwrap_or(-1);
    if errno != 0 {
        if cred_expired(errno) {
            return Err(biz_err("登录已过期，请重新绑定"));
        }
        return Err(biz_err(format!("目录列表请求失败(errno={errno})")));
    }
    let list = j
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut files = Vec::new();
    for e in &list {
        files.push(file_json(
            &jstr(e.get("fs_id")),
            &jstr(e.get("server_filename")),
            num_i64(e.get("isdir")) == Some(1),
            num_i64(e.get("size")).unwrap_or(0),
            Some(&jstr(e.get("parent_path"))),
            Some(&jstr(e.get("path"))),
            None,
        ));
    }
    let next_cursor = if files.len() >= 100 {
        Some((page + 1).to_string())
    } else {
        None
    };
    Ok(CloudOut::plain(list_result_json(files, next_cursor)))
}

/// 文件搜索 URL（纯函数，单测断言）。端点为 web 端搜索实测形态：
/// 设计稿的 /api/filesearch 已不存在（2026-10 实测恒 404），真实端点
/// /api/search 响应含 list/has_more/display_count，条目与 /api/list 同构。
fn search_url(keyword: &str) -> String {
    format!(
        "https://pan.baidu.com/api/search?dir=/&key={}&web=1&clienttype=0&app_id={APP_ID}",
        http::url_encode(keyword)
    )
}

/// 搜索条目 → CloudFile（映射纯函数，单测断言）。
/// 播放（filemetas dlink）只需 fs_id；path 一并带回，响应无 parent_path
/// （parentId 留空）。
fn file_from_search_item(e: &Value) -> Value {
    // 名称 server_filename 为主、name 兜底（搜索条目键名存在两形态摇摆）。
    let name = {
        let n = jstr(e.get("server_filename"));
        if n.is_empty() {
            jstr(e.get("name"))
        } else {
            n
        }
    };
    file_json(
        &jstr(e.get("fs_id")),
        &name,
        num_i64(e.get("isdir")) == Some(1),
        num_i64(e.get("size")).unwrap_or(0),
        None,
        Some(&jstr(e.get("path"))),
        None,
    )
}

/// 文件搜索：keyword 必填；响应含 has_more 但网页端按单页展示，TS 契约
/// 为一次性拉全（nextCursor 恒空），返回结构与 list_dir 同构（list_result_json）。
async fn search_files(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    require_cred(req)?;
    // xpan 无全盘搜索 API，OAuth 轨明确降级提示。
    if is_oauth(&req.cred) {
        return Err(biz_err(
            "OAuth 账号暂不支持全盘搜索（百度开放平台未提供接口）",
        ));
    }
    let keyword = req.param_str("keyword");
    if keyword.is_empty() {
        return Err(biz_err("缺少搜索关键词"));
    }
    let resp = http::get(&search_url(&keyword), &auth_headers(&req.cred))
        .await
        .map_err(biz_err)?;
    if !resp.is_ok() {
        // 带上状态码：403/503 等形态是百度频控/风控判别的关键证据
        return Err(biz_err(format!("搜索请求失败 (HTTP {})", resp.status)));
    }
    let j = resp.json().map_err(biz_err)?;
    let errno = num_i64(j.get("errno")).unwrap_or(-1);
    if errno != 0 {
        return Err(biz_err(format!("搜索请求失败 (errno={errno})")));
    }
    let list = j
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let files: Vec<Value> = list.iter().map(file_from_search_item).collect();
    Ok(CloudOut::plain(list_result_json(files, None)))
}

async fn parse_share(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    // 分享接口仅网页 API（Cookie 登录态），OAuth 轨明确提示。
    if is_oauth(&req.cred) {
        return Err(biz_err(
            "分享解析需 Cookie 登录态：请用「填 Cookie」绑定的账号，或转存到网盘后播放",
        ));
    }
    let info = pre_parse_share(req, "baidu")?;
    // Dart：info?.shareId ?? url。
    let surl = if info.share_id.is_empty() {
        info.url.clone()
    } else {
        info.share_id.clone()
    };
    let pwd_param = req.param_str("pwd");
    let pwd = if pwd_param.is_empty() {
        info.passcode.clone().unwrap_or_default()
    } else {
        pwd_param
    };
    // verify 换 randsk（BDCLND）；无提取码的分享 verify 也走一遍拿空 sekey。
    let verify_url = format!(
        "https://pan.baidu.com/share/verify?surl={surl}&t={}&channel=chunlei&clienttype=0&web=1&app_id={APP_ID}",
        now_ms()
    );
    let vresp = http::post_form(
        &verify_url,
        &auth_headers(&req.cred),
        vec![("pwd".into(), pwd.clone())],
    )
    .await
    .map_err(biz_err)?;
    let mut randsk = String::new();
    if vresp.is_ok() {
        let vj = vresp.json().map_err(biz_err)?;
        if num_i64(vj.get("errno")) == Some(0) {
            randsk = jstr(vj.pointer("/data/randsk"));
        }
        for (k, v) in vresp.set_cookie_pairs() {
            if k == "BDCLND" && randsk.is_empty() && !v.is_empty() {
                randsk = http::url_decode(&v);
            }
        }
    }
    let cookie = cookie_with_randsk(&http::cookie_header(&cred_pairs(&req.cred)), &randsk);
    let list_url = format!(
        "https://pan.baidu.com/share/list?clienttype=0&app_id={APP_ID}&web=1&shorturl={}&root=1",
        http::url_encode(&surl)
    );
    let lresp = http::get(&list_url, &share_headers(&cookie))
        .await
        .map_err(biz_err)?;
    if !lresp.is_ok() {
        return Err(biz_err("分享文件列表获取失败"));
    }
    let lj = lresp.json().map_err(biz_err)?;
    let errno = num_i64(lj.get("errno"));
    if errno == Some(-9) || errno == Some(-105) {
        return Err(biz_err("需要提取码"));
    }
    if errno != Some(0) {
        return Err(biz_err("分享已失效"));
    }
    let list = lj
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut files = Vec::new();
    for e in &list {
        // token 存 `<shareid>:<from>`，转存时用。
        let token = format!("{}:{}", jstr(e.get("share_id")), jstr(e.get("from")));
        files.push(file_json(
            &jstr(e.get("fs_id")),
            &coalesce_jstr(e.get("server_filename"), e.get("filename")),
            num_i64(e.get("isdir")) == Some(1),
            num_i64(e.get("size")).unwrap_or(0),
            None,
            Some(&jstr(e.get("path"))),
            Some(&token),
        ));
    }
    Ok(CloudOut::plain(share_parse_json(
        "baidu",
        files,
        Some(&surl),
        Some(&randsk),
        if pwd.is_empty() { None } else { Some(&pwd) },
        false,
    )))
}

/// 拉取 bdstoken（CSRF token，网页 /api/download、转存等写接口必带，
/// 缺失时返回 errno=-6）。
async fn bdstoken(cred: &Value) -> String {
    let tpl_url = format!(
        "https://pan.baidu.com/api/gettemplatevariable?clienttype=0&app_id={APP_ID}&web=1&fields=[\"bdstoken\"]"
    );
    match http::get(&tpl_url, &auth_headers(cred)).await {
        Ok(resp) if resp.is_ok() => match resp.json() {
            Ok(j) => jstr(j.pointer("/result/bdstoken")),
            Err(_) => String::new(),
        },
        _ => String::new(),
    }
}

/// 确保转存目标目录存在并返回 bdstoken（errno 12/-8 = 目录已存在可继续）。
async fn ensure_dir(cred: &Value) -> Result<String, (i32, String)> {
    let bdstoken = bdstoken(cred).await;
    let create_url =
        format!("https://pan.baidu.com/api/create?a=commit&channel=chunlei&web=1&app_id={APP_ID}&clienttype=0");
    let create_resp = http::post_form(
        &create_url,
        &auth_headers(cred),
        vec![
            ("path".into(), SAVE_DIR.into()),
            ("isdir".into(), "1".into()),
            ("block_list".into(), "[]".into()),
            ("bdstoken".into(), bdstoken.clone()),
        ],
    )
    .await
    .map_err(biz_err)?;
    let errno = if create_resp.is_ok() {
        let j = create_resp.json().map_err(biz_err)?;
        num_i64(j.get("errno"))
    } else {
        Some(-1)
    };
    if errno != Some(0) && errno != Some(12) && errno != Some(-8) {
        return Err(biz_err("创建转存目录失败"));
    }
    Ok(bdstoken)
}

async fn transfer_share(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    require_cred(req)?;
    // 分享接口仅网页 API（Cookie 登录态），OAuth 轨明确提示。
    if is_oauth(&req.cred) {
        return Err(biz_err(
            "分享转存需 Cookie 登录态：请用「填 Cookie」绑定的账号",
        ));
    }
    let share = req.param_obj("share");
    let files_in = share
        .get("files")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // 先确保转存目录存在（目录已存在不报错）。
    ensure_dir(&req.cred).await?;
    // sekey 是 verify 换来的 randsk（BDCLND），不是提取码本身。
    let sekey = share
        .get("shareToken")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if sekey.is_empty() {
        return Err(biz_err("请先填写提取码"));
    }
    // from 取自首个分享文件的 token（`<shareid>:<from>` 拆尾段）。
    let from = files_in
        .first()
        .and_then(|f| f.get("token"))
        .and_then(Value::as_str)
        .unwrap_or(":")
        .rsplit(':')
        .next()
        .unwrap_or("")
        .to_string();
    let ids: Vec<String> = files_in.iter().map(|f| jstr(f.get("id"))).collect();
    let url = format!(
        "https://pan.baidu.com/share/transfer?shareid=&from={}&sekey={}&ondup=new&async=1&channel=chunlei&clienttype=0&web=1&app_id={APP_ID}",
        http::url_encode(&from),
        http::url_encode(&sekey)
    );
    let transfer_resp = http::post_form(
        &url,
        &share_headers(&http::cookie_header(&cred_pairs(&req.cred))),
        vec![
            ("path".into(), SAVE_DIR.into()),
            ("filelist".into(), json!(ids).to_string()),
        ],
    )
    .await
    .map_err(biz_err)?;
    if !transfer_resp.is_ok() {
        return Err(biz_err("转存失败"));
    }
    let tj = transfer_resp.json().map_err(biz_err)?;
    if num_i64(tj.get("errno")) != Some(0) {
        return Err(biz_err("转存失败：文件可能已存在或超限"));
    }
    let infos = tj
        .get("info")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut by_fs_id: HashMap<String, Value> = HashMap::new();
    for f in &files_in {
        by_fs_id.insert(jstr(f.get("id")), f.clone());
    }
    let mut out = Vec::new();
    for e in &infos {
        let new_id = jstr(e.get("to_fs_id"));
        if new_id.is_empty() {
            continue;
        }
        let old_id = jstr(e.get("from_fs_id"));
        let src = by_fs_id.get(&old_id);
        let name = src.map(|s| jstr(s.get("name"))).unwrap_or_default();
        let is_dir = src
            .map(|s| s.get("isDir").and_then(Value::as_bool).unwrap_or(false))
            .unwrap_or(false);
        let size = src
            .map(|s| num_i64(s.get("size")).unwrap_or(0))
            .unwrap_or(0);
        out.push(file_json(
            &new_id,
            &name,
            is_dir,
            size,
            None,
            Some(&format!("{SAVE_DIR}/{name}")),
            None,
        ));
    }
    if out.is_empty() {
        return Err(biz_err("转存失败：文件可能已存在或超限"));
    }
    Ok(CloudOut::plain(json!({ "files": out })))
}

#[path = "baidu_direct.rs"]
mod direct;
use direct::*;
pub use direct::*;

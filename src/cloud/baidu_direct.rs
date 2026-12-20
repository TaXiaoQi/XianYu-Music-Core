use super::*;

pub(super) fn host_of(url: &str) -> String {
    let after_scheme = match url.find("://") {
        Some(i) => &url[i + 3..],
        None => url,
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host = match authority.rfind('@') {
        Some(i) => &authority[i + 1..],
        None => authority,
    };
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(host).to_string();
    }
    host.split(':').next().unwrap_or(host).to_string()
}

pub(super) fn is_rate_limited(host: &str) -> bool {
    host.contains("d2-ant") || host.contains("speed-limited")
}

/// Cookie 轨签名三元组缓存：sign1/sign3/timestamp 由 gettemplatevariable
/// 下发（账号 session 派生、长期稳定），按账号缓存后每首歌省 1 个 API
/// 往返。errno=113（签名过期）时调用方清除，重试链路自动重拉。
pub(super) static SIGN_CACHE: OnceLock<Mutex<HashMap<String, (String, String, i64, i64)>>> =
    OnceLock::new();
pub(super) const SIGN_CACHE_TTL_MS: i64 = 30 * 60 * 1000;

pub(super) fn sign_cache() -> &'static Mutex<HashMap<String, (String, String, i64, i64)>> {
    SIGN_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 缓存键：登录态 Cookie 串摘要（账号维度）。
pub(super) fn sign_cache_key(cred: &Value) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    http::cookie_header(&cred_pairs(cred)).hash(&mut h);
    format!("{:016x}", h.finish())
}

pub(super) fn cached_sign(key: &str) -> Option<(String, String, i64)> {
    let now = now_ms();
    let mut map = sign_cache().lock().ok()?;
    let fresh = map
        .get(key)
        .filter(|(_, _, _, at)| now - *at < SIGN_CACHE_TTL_MS)
        .map(|(s1, s3, ts, _)| (s1.clone(), s3.clone(), *ts));
    if fresh.is_none() {
        map.retain(|_, (_, _, _, at)| now - *at < SIGN_CACHE_TTL_MS);
    }
    fresh
}

pub(super) fn store_sign(key: &str, sign1: &str, sign3: &str, timestamp: i64) {
    if let Ok(mut map) = sign_cache().lock() {
        map.insert(
            key.to_string(),
            (sign1.to_string(), sign3.to_string(), timestamp, now_ms()),
        );
    }
}

pub(super) fn drop_sign(key: &str) {
    if let Ok(mut map) = sign_cache().lock() {
        map.remove(key);
    }
}

/// RC4（百度 /api/download 签名：网页 sign2 下发的即固定 RC4 JS 实现，
/// key=sign3、data=sign1，输出 base64 即 sign，2026-10 逆向实测）。
pub(super) fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut s: [u8; 256] = core::array::from_fn(|i| i as u8);
    let mut j: usize = 0;
    for i in 0..256 {
        j = (j + s[i] as usize + key[i % key.len()] as usize) & 0xff;
        s.swap(i, j);
    }
    let mut out = Vec::with_capacity(data.len());
    let (mut i, mut j) = (0usize, 0usize);
    for &byte in data {
        i = (i + 1) & 0xff;
        j = (j + s[i] as usize) & 0xff;
        s.swap(i, j);
        out.push(byte ^ s[(s[i] as usize + s[j] as usize) & 0xff]);
    }
    out
}

/// 相对 Location → 绝对 URL（仅覆盖绝对/协议相对/根相对三种，足够直链跳转）。
pub(super) fn absolute_url(base: &str, loc: &str) -> Option<String> {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return Some(loc.to_string());
    }
    if let Some(rest) = loc.strip_prefix("//") {
        let scheme = base.split("://").next()?;
        return Some(format!("{scheme}://{rest}"));
    }
    if loc.starts_with('/') {
        let idx = base.find("://")? + 3;
        let host_end = base[idx..].find('/').map(|i| idx + i).unwrap_or(base.len());
        return Some(format!("{}{loc}", &base[..host_end]));
    }
    None
}

/// dlink 重定向归一：手动跟随 3xx（最多 5 跳），失败原样返回（对齐
/// ecloud189/Watch 同名实现）。播放器/代理直连终态 baidupcs 边缘可省一跳
/// d.pcs 下载网关连接（网关不可达时直连边缘仍有机会通），且 d2-ant 限速
/// 判定只有在终态 host 上才准。请求腿带 Range: bytes=0-1——http::request
/// 会整读 body，万一网关不 302 而直接回 200 文件体，把读取压到 2 字节。
pub(super) async fn resolve_final_url(url: &str, headers: &[(String, String)]) -> String {
    let mut headers = headers.to_vec();
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("range")) {
        headers.push(("Range".into(), "bytes=0-1".into()));
    }
    let mut current = url.to_string();
    let mut current_headers = headers.to_vec();
    for _ in 0..=5 {
        let resp = match http::get(&current, &current_headers).await {
            Ok(r) => r,
            Err(_) => return url.to_string(),
        };
        if !(300..400).contains(&resp.status) {
            return current;
        }
        let loc = match resp.location() {
            Some(l) if !l.is_empty() => l,
            _ => return url.to_string(),
        };
        match absolute_url(&current, &loc) {
            Some(next) => {
                current_headers = http::redirect_headers(&current, &next, &current_headers);
                current = next;
            }
            None => return url.to_string(),
        }
    }
    url.to_string()
}

pub(super) async fn direct_link(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    require_cred(req)?;
    let file = req.param_obj("file");
    let id = jstr(file.get("id"));
    let name = jstr(file.get("name"));
    let size = num_i64(file.get("size")).unwrap_or(0);

    // OAuth 轨：xpan filemetas dlink（应用沙箱——文件不在应用可访问
    // 目录时接口报错，文案提示全盘权限）。
    if is_oauth(&req.cred) {
        let (at, rotated) = access_token(&req.cred).await?;
        let url = xpan_url(
            "file",
            &at,
            &[
                ("method", "filemetas"),
                ("dlink", "1"),
                ("fsids", &format!("[{id}]")),
            ],
        );
        let resp = http::get(&url, &oauth_headers()).await.map_err(biz_err)?;
        if !resp.is_ok() {
            return Err(biz_err(format!("直链获取失败(http={})", resp.status)));
        }
        let j = resp.json().map_err(biz_err)?;
        let errno = num_i64(j.get("errno")).unwrap_or(-1);
        if errno != 0 {
            if cred_expired(errno) {
                return Err(biz_err("登录已过期，请重新绑定"));
            }
            let msg = if errno == 12 || errno == 2 {
                "文件不在应用可访问范围内（开放平台沙箱限制，需申请全盘权限；可先转存到 /apps 目录）"
            } else {
                "直链获取失败"
            };
            return Err(biz_err(format!("{msg}(errno={errno})")));
        }
        let dlink = j
            .get("list")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|d| d.get("dlink"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if dlink.is_empty() {
            // 沙箱外文件/应用缺下载权限时 filemetas 常以 errno=0 + 空 list
            // 或无 dlink 字段返回（2026-10-31 用户日志实测），与 errno 12/2
            // 同因，统一给可行动提示而非裸“直链获取失败”。
            return Err(biz_err(
                "文件不在应用可访问范围内或应用无下载权限（开放平台沙箱/权限限制，需申请全盘权限；可先转存到 /apps 目录）",
            ));
        }
        // dlink 下载校验 UA 为 netdisk 系；跟随 302 归一到下载边缘终态。
        let dlink = resolve_final_url(&dlink, &[("User-Agent".into(), NETDISK_UA.into())]).await;
        if is_rate_limited(&host_of(&dlink)) {
            return Err(biz_err("该文件被限速，暂无法播放"));
        }
        return Ok(CloudOut {
            result: direct_link_json(
                &dlink,
                json!({ "User-Agent": NETDISK_UA }),
                Some(&name),
                Some(size),
                Some(now_ms() + 8 * 3600 * 1000),
            ),
            rotated_cred: rotated,
        });
    }

    // Cookie 轨：/api/download 直链（网页版现行通道，2026-10 逆向实测）。
    // filemetas 铸出的 dlink 已被 PCS 下载风控弃用（任何 UA/头/TLS 栈均
    // 403 31362 sign error）。签名：gettemplatevariable 下发
    // sign1/sign2/sign3/timestamp，sign2 为服务端下发的固定 RC4 JS——
    // sign = base64(rc4(key=sign3, data=sign1))。dlink 302 放行条件：
    // netdisk 系 UA + 全量 cookie（缺 cookie 报 31045 user not exists）；
    // 终态 baidupcs URL 自带签名授权，播放头透传即可。
    // 1) 签名三元组（timestamp 也用下发值，避免本地时钟偏差）。
    //    三元组按账号缓存 30 分钟：命中则免掉 gettemplatevariable 往返。
    let sign_key = sign_cache_key(&req.cred);
    let (sign1, sign3, timestamp) = match cached_sign(&sign_key) {
        Some(v) => v,
        None => {
            let resp = http::get(
                "https://pan.baidu.com/api/gettemplatevariable?clienttype=0&app_id=250528&web=1&fields=%5B%22sign1%22%2C%22sign2%22%2C%22sign3%22%2C%22timestamp%22%5D",
                &auth_headers(&req.cred),
            )
            .await
            .map_err(biz_err)?;
            if !resp.is_ok() {
                return Err(biz_err(format!("直链获取失败(http={})", resp.status)));
            }
            let j = resp.json().map_err(biz_err)?;
            let errno = num_i64(j.get("errno")).unwrap_or(-1);
            if errno != 0 {
                if cred_expired(errno) {
                    return Err(biz_err("登录已过期，请重新绑定"));
                }
                return Err(biz_err(format!("直链获取失败(errno={errno})")));
            }
            let r = j.get("result").cloned().unwrap_or(Value::Null);
            let sign1 = jstr(r.get("sign1"));
            let sign3 = jstr(r.get("sign3"));
            let timestamp = num_i64(r.get("timestamp")).unwrap_or_else(|| now_ms() / 1000);
            if sign1.is_empty() || sign3.is_empty() {
                return Err(biz_err("直链获取失败"));
            }
            store_sign(&sign_key, &sign1, &sign3, timestamp);
            (sign1, sign3, timestamp)
        }
    };
    // 2) RC4 + base64 铸 sign，请求直链。
    let sign = B64.encode(rc4(sign3.as_bytes(), sign1.as_bytes()));
    let resp = http::get(
        &format!(
            "https://pan.baidu.com/api/download?channel=chunlei&clienttype=0&web=1&app_id=250528&fidlist={}&type=dlink&vip=0&sign={}&timestamp={timestamp}",
            http::url_encode(&format!("[{id}]")),
            http::url_encode(&sign),
        ),
        &auth_headers(&req.cred),
    )
    .await
    .map_err(biz_err)?;
    if !resp.is_ok() {
        return Err(biz_err(format!("直链获取失败(http={})", resp.status)));
    }
    let j = resp.json().map_err(biz_err)?;
    let errno = num_i64(j.get("errno")).unwrap_or(-1);
    if errno != 0 {
        if cred_expired(errno) {
            return Err(biz_err("登录已过期，请重新绑定"));
        }
        let msg = if errno == 113 {
            "签名已过期，请重试"
        } else {
            "直链获取失败"
        };
        // 签名相关失败清缓存，Dart 侧重取链路将拉到新三元组
        drop_sign(&sign_key);
        return Err(biz_err(format!("{msg}(errno={errno})")));
    }
    // 响应形态（2026-10 实测三种）：顶层 dlink 字符串；顶层 dlink 数组
    // （元素 {dlink: "..."}，fidlist 单文件也返回数组）；或 list[0].dlink。
    let dlink = j
        .get("dlink")
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) => a
                .first()
                .and_then(|d| d.get("dlink"))
                .and_then(Value::as_str)
                .map(str::to_string),
            _ => None,
        })
        .or_else(|| {
            j.get("list")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|d| d.get("dlink"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    if dlink.is_empty() {
        return Err(biz_err("直链获取失败"));
    }
    // 跟随 302 归一到下载边缘终态；跳转腿须带 netdisk 系 UA + 全量
    // cookie（缺 cookie 报 31045 user not exists）。归一失败原样返回
    // dlink，行为退化为归一前（302 由播放器/探针自动跟随）。
    let dlink = resolve_final_url(
        &dlink,
        &[
            ("User-Agent".into(), NETDISK_UA.into()),
            ("Cookie".into(), http::cookie_header(&cred_pairs(&req.cred))),
        ],
    )
    .await;
    if is_rate_limited(&host_of(&dlink)) {
        return Err(biz_err("该文件被限速，暂无法播放"));
    }
    Ok(CloudOut::plain(direct_link_json(
        &dlink,
        // 播放头继续透传 netdisk UA + 全量 cookie：归一失败退化为 dlink
        // 时 302 腿仍需会话校验；终态边缘对多余 cookie 不敏感。
        json!({
            "User-Agent": NETDISK_UA,
            "Cookie": http::cookie_header(&cred_pairs(&req.cred)),
        }),
        Some(&name),
        Some(size),
        Some(now_ms() + 8 * 3600 * 1000),
    )))
}

pub async fn dispatch(req: &CloudReq) -> Result<CloudOut, (i32, String)> {
    match req.op.as_str() {
        "validate" => validate(req).await,
        "list_dir" => list_dir(req).await,
        "search_files" => search_files(req).await,
        "parse_share" => parse_share(req).await,
        "transfer_share" => transfer_share(req).await,
        "direct_link" => direct_link(req).await,
        "share_direct_link" => Err(biz_err("该盘分享不支持免转存直链")),
        _ => Err((400, "未知操作".to_string())),
    }
}

#[cfg(test)]
#[path = "baidu_tests.rs"]
pub(super) mod tests;

// 分享链接归属识别：输入任意分享 URL，识别属于哪张盘并提取分享码/提取码。
// 移植自移动端 share_link_parser.dart（正则逐条对齐，行为以 Dart 版为准）。
//
// 已与桌面端 shareLinkParser.ts:27-156 逐盘核对（11 盘）：
// baidu / aliyun / quark / uc / ecloud189 / mobile139 / thunder / pan123 /
// pikpak / lanzou / weiyun——两端正则与提取码形态完全一致（蓝奏分支
// Dart `lanz(?:n|vf|pv|ou?i|ou?u|ou?x|ou?e)` 与 TS 逐字符相同，覆盖
// lanzn/lanvf/lanpv/lani/lanu/lanx/lane 及 lanou* 变体；两端均无 lanosu）。
// Core 即两端并集，无缺口。蓝奏域名族：lanzou[a-z]?.com 与
// lanz(?:n|vf|pv|ou?i|ou?u|ou?x|ou?e).(com|net|org)，短形为
// lanzoi/lanzou/lanzox/lanzoe。

use serde_json::json;
use std::sync::LazyLock;

// ── 分享域名正则（提为静态，免去每次调用重复编译） ──────────
// 全部模式已人工核对语法合法（与移动端 Dart 版逐条对齐），首次使用即编译一次。

static RE_BAIDU: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"pan\.baidu\.com/(?:s/1|#/s/1|\?surl=|share/init\?surl=)([A-Za-z0-9_-]+)")
        .expect("百度分享正则")
});
static RE_ALIYUN: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?:alipan|aliyundrive)\.com/(?:s|#/s)/([A-Za-z0-9]+)")
        .expect("阿里分享正则")
});
static RE_QUARK: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"pan\.quark\.cn/s/([A-Za-z0-9]+)").expect("夸克分享正则"));
static RE_UC: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"drive\.uc\.cn/s/([A-Za-z0-9]+)").expect("UC 分享正则"));
static RE_ECLOUD189: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"cloud\.189\.cn/(?:t|web/share)/([A-Za-z0-9]+)|cloud\.189\.cn/web/share\?code=([A-Za-z0-9]+)",
    )
    .expect("天翼分享正则")
});
static RE_MOBILE139: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"yun\.139\.com/shareweb/#/w/i/([A-Za-z0-9]+)").expect("139 分享正则")
});
static RE_THUNDER: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"pan\.xunlei\.com/s/([A-Za-z0-9]+)").expect("迅雷分享正则")
});
static RE_PAN123: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"[A-Za-z0-9]+\.share\.123pan\.cn/123pan/([A-Za-z0-9]+(?:-[A-Za-z0-9]+)*)|(?:123pan|123684|123865|123912|123685)\.(?:com|cn)/s/([A-Za-z0-9]+(?:-[A-Za-z0-9]+)*)",
    )
    .expect("123 盘分享正则")
});
static RE_PIKPAK: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"mypikpak\.com/s/([A-Za-z0-9]+)").expect("PikPak 分享正则")
});
static RE_LANZOU: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"lanzou[a-z]?\.com/(?:s/|#(?:/s/))([A-Za-z0-9]+)|lanz(?:n|vf|pv|ou?i|ou?u|ou?x|ou?e)\.(?:com|net|org)/(?:s/|#(?:/s/))([A-Za-z0-9]+)",
    )
    .expect("蓝奏分享正则")
});
static RE_WEIYUN: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"share\.weiyun\.com/([A-Za-z0-9]+)").expect("微云分享正则")
});

pub struct ShareLinkInfo {
    pub provider_id: &'static str,
    pub share_id: String,
    pub passcode: Option<String>,
    pub url: String,
}

/// 按域名/路径正则逐盘匹配；未识别返回 None。
pub fn parse_url_to_provider(raw: &str) -> Option<ShareLinkInfo> {
    let url = raw.trim();
    if url.is_empty() {
        return None;
    }

    // 百度：pan.baidu.com/s/1xxxx（surl= 与短链 #/s/1xxx）
    if let Some(m) = RE_BAIDU.captures(url) {
        return Some(ShareLinkInfo {
            provider_id: "baidu",
            share_id: m[1].to_string(),
            passcode: query_param(url, "pwd"),
            url: url.to_string(),
        });
    }

    // 阿里：www.alipan.com/s/xxx / www.aliyundrive.com/s/xxx
    if let Some(m) = RE_ALIYUN.captures(url) {
        return Some(ShareLinkInfo {
            provider_id: "aliyun",
            share_id: m[1].to_string(),
            passcode: query_param(url, "pwd"),
            url: url.to_string(),
        });
    }

    // 夸克：pan.quark.cn/s/xxx（#提取码）
    if let Some(m) = RE_QUARK.captures(url) {
        return Some(ShareLinkInfo {
            provider_id: "quark",
            share_id: m[1].to_string(),
            passcode: trailing_pwd(url).or_else(|| query_param(url, "pwd")),
            url: url.to_string(),
        });
    }

    // UC：drive.uc.cn/s/xxx
    if let Some(m) = RE_UC.captures(url) {
        return Some(ShareLinkInfo {
            provider_id: "uc",
            share_id: m[1].to_string(),
            passcode: trailing_pwd(url).or_else(|| query_param(url, "pwd")),
            url: url.to_string(),
        });
    }

    // 天翼：cloud.189.cn/t/xxx（web 分享）；web/share?code=xxx（web 分享页变体）
    if let Some(m) = RE_ECLOUD189.captures(url) {
        return Some(ShareLinkInfo {
            provider_id: "ecloud189",
            // 两个分支各占一个捕获组，取先命中者。
            share_id: m
                .get(1)
                .or_else(|| m.get(2))
                .map(|c| c.as_str().to_string())
                .unwrap_or_default(),
            passcode: query_param(url, "accessCode"),
            url: url.to_string(),
        });
    }

    // 139：yun.139.com/shareweb/#/w/i/xxx
    if let Some(m) = RE_MOBILE139.captures(url) {
        return Some(ShareLinkInfo {
            provider_id: "mobile139",
            share_id: m[1].to_string(),
            passcode: query_param(url, "pwd"),
            url: url.to_string(),
        });
    }

    // 迅雷：pan.xunlei.com/s/xxx#提取码
    if let Some(m) = RE_THUNDER.captures(url) {
        return Some(ShareLinkInfo {
            provider_id: "thunder",
            share_id: m[1].to_string(),
            passcode: trailing_pwd(url),
            url: url.to_string(),
        });
    }

    // 123 盘：新域名 {uid}.share.123pan.cn/123pan/{key}，经典域名
    // 123pan.com / 123684 / 123865 / 123912 等 /s/{key}；key 现为 a-b
    // 连字符形态，整段即 ShareKey（实测拆开报 ShareKey格式异常）；提取码取 ?pwd=
    if let Some(m) = RE_PAN123.captures(url) {
        let id = m
            .get(1)
            .map(|c| c.as_str().to_string())
            .unwrap_or_else(|| m[2].to_string());
        return Some(ShareLinkInfo {
            provider_id: "pan123",
            share_id: id,
            passcode: query_param(url, "pwd"),
            url: url.to_string(),
        });
    }

    // PikPak：mypikpak.com/s/xxx
    if let Some(m) = RE_PIKPAK.captures(url) {
        return Some(ShareLinkInfo {
            provider_id: "pikpak",
            share_id: m[1].to_string(),
            passcode: trailing_pwd(url),
            url: url.to_string(),
        });
    }

    // 蓝奏：lanzou[xiouu]/lanzn/lanvf/lanpv 等域名 /s/ 或 /#/s/
    if let Some(m) = RE_LANZOU.captures(url) {
        let id = m
            .get(1)
            .map(|c| c.as_str().to_string())
            .unwrap_or_else(|| m[2].to_string());
        return Some(ShareLinkInfo {
            provider_id: "lanzou",
            share_id: id,
            passcode: query_param(url, "pwd"),
            url: url.to_string(),
        });
    }

    // 微云：share.weiyun.com/xxx
    if let Some(m) = RE_WEIYUN.captures(url) {
        return Some(ShareLinkInfo {
            provider_id: "weiyun",
            share_id: m[1].to_string(),
            passcode: query_param(url, "pwd"),
            url: url.to_string(),
        });
    }

    None
}

/// 统一入口别名（契约名）：`parse_share_url(url) -> Option<ShareLink>`。
/// 结构沿用现有 [`ShareLinkInfo`]（provider_id + share_id + passcode + url）。
pub fn parse_share_url(raw: &str) -> Option<ShareLinkInfo> {
    parse_url_to_provider(raw)
}

/// 识别结果的 JSON 形态（cloud_proxy parse_share op 前置使用）。
pub fn parse_to_json(raw: &str) -> Option<serde_json::Value> {
    parse_url_to_provider(raw).map(|i| {
        json!({
            "providerId": i.provider_id,
            "shareId": i.share_id,
            "passcode": i.passcode,
            "url": i.url,
        })
    })
}

/// URL query 取参（对齐 Dart _queryParam：值含 '=' 的段跳过）。
pub fn query_param(url: &str, key: &str) -> Option<String> {
    let idx = url.find('?')?;
    let q = &url[idx + 1..];
    for seg in q.split(['#', '&']) {
        let parts: Vec<&str> = seg.split('=').collect();
        if parts.len() == 2 && parts[0] == key && !parts[1].is_empty() {
            return Some(super::http::url_decode(parts[1]));
        }
    }
    None
}

/// `.../s/xxx#提取码` 形式的尾缀提取码（对齐 Dart _trailingPwd）。
pub fn trailing_pwd(url: &str) -> Option<String> {
    let hash_idx = url.find('#')?;
    let tail = url[hash_idx + 1..].trim();
    if tail.is_empty() || tail.contains('/') {
        return None;
    }
    if tail.starts_with("访问码:") || tail.starts_with("pwd=") {
        return Some(
            tail.rsplit(':')
                .next()
                .unwrap_or(tail)
                .rsplit('=')
                .next()
                .unwrap_or(tail)
                .to_string(),
        );
    }
    Some(tail.to_string())
}

// ── 直链代理域名族判定（自 XianYu-Music-Server server/src/handlers/netdisk.rs
//    下沉，行为逐行保持：Core 11 盘域名族单点 + 官方换域漂移兜底） ──

fn host_of(url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or("");
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_lowercase()
}

/// 蓝奏云系域名族判定：11 盘单点（provider_id == "lanzou"），再兜底官方换域
/// 漂移域（lanosu 系）——Core 域名族尚未覆盖的漂移保留。
pub fn is_lanzou_url(url: &str) -> bool {
    if parse_share_url(url)
        .map(|i| i.provider_id == "lanzou")
        .unwrap_or(false)
    {
        return true;
    }
    let host = host_of(url);
    !host.is_empty() && host.split('.').any(|p| p.contains("lanosu"))
}

/// 中国移动云盘分享链接（yun.139.com/shareweb/#/w/i/{id} 或 /share/{id}）：
/// shareweb 形态走 provider_id == "mobile139" 判定；`/share/{id}` 形态
/// 域名族未覆盖（139 解析仍在用），保留既有判定。
pub fn is_yun139_share_url(url: &str) -> bool {
    if parse_share_url(url)
        .map(|i| i.provider_id == "mobile139")
        .unwrap_or(false)
    {
        return true;
    }
    let host = host_of(url);
    host.ends_with("139.com") && (url.contains("/shareweb/") || url.contains("/share/"))
}

#[cfg(test)]
#[path = "parser_tests.rs"]
mod tests;

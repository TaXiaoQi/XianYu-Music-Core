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
    rest.split(['/', '?', '#']).next().unwrap_or("").to_lowercase()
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
mod tests {
    use super::*;

    fn parse(url: &str) -> ShareLinkInfo {
        parse_url_to_provider(url).expect("should parse")
    }

    #[test]
    fn baidu() {
        let i = parse("https://pan.baidu.com/s/1AbC_d-9?pwd=xy12");
        assert_eq!(i.provider_id, "baidu");
        assert_eq!(i.share_id, "AbC_d-9");
        assert_eq!(i.passcode.as_deref(), Some("xy12"));
    }

    #[test]
    fn baidu_short_link() {
        let i = parse("https://pan.baidu.com/share/init?surl=AbC123");
        assert_eq!(i.provider_id, "baidu");
        assert_eq!(i.share_id, "AbC123");
    }

    #[test]
    fn aliyun() {
        let i = parse("https://www.alipan.com/s/abcXYZ123");
        assert_eq!(i.provider_id, "aliyun");
        assert_eq!(i.share_id, "abcXYZ123");
    }

    #[test]
    fn quark_trailing_pwd() {
        let i = parse("https://pan.quark.cn/s/abc123#访问码:xy99");
        assert_eq!(i.provider_id, "quark");
        assert_eq!(i.share_id, "abc123");
        assert_eq!(i.passcode.as_deref(), Some("xy99"));
    }

    #[test]
    fn quark_plain_hash_pwd() {
        let i = parse("https://pan.quark.cn/s/abc123#9zzz");
        assert_eq!(i.passcode.as_deref(), Some("9zzz"));
    }

    #[test]
    fn uc() {
        let i = parse("https://drive.uc.cn/s/ucshare1");
        assert_eq!(i.provider_id, "uc");
        assert_eq!(i.share_id, "ucshare1");
    }

    #[test]
    fn ecloud189() {
        let i = parse("https://cloud.189.cn/t/AbCdEf?accessCode=8899");
        assert_eq!(i.provider_id, "ecloud189");
        assert_eq!(i.share_id, "AbCdEf");
        assert_eq!(i.passcode.as_deref(), Some("8899"));
    }

    #[test]
    fn ecloud189_web_share_code() {
        // web 分享页变体；中文访问码尾巴不参与提取（用户单独填）。
        let i = parse("https://cloud.189.cn/web/share?code=NJRbUfrQfIZb（访问码：cm8n）");
        assert_eq!(i.provider_id, "ecloud189");
        assert_eq!(i.share_id, "NJRbUfrQfIZb");
        assert_eq!(i.passcode, None);
        let i2 = parse("https://cloud.189.cn/web/share?code=NJRbUfrQfIZb&accessCode=cm8n");
        assert_eq!(i2.share_id, "NJRbUfrQfIZb");
        assert_eq!(i2.passcode.as_deref(), Some("cm8n"));
    }

    #[test]
    fn mobile139() {
        let i = parse("https://yun.139.com/shareweb/#/w/i/abcDEF123");
        assert_eq!(i.provider_id, "mobile139");
        assert_eq!(i.share_id, "abcDEF123");
    }

    #[test]
    fn thunder() {
        let i = parse("https://pan.xunlei.com/s/XYabc123#pwd12");
        assert_eq!(i.provider_id, "thunder");
        assert_eq!(i.share_id, "XYabc123");
        assert_eq!(i.passcode.as_deref(), Some("pwd12"));
    }

    #[test]
    fn pan123_new_share_domain() {
        let i = parse("https://1823556104.share.123pan.cn/123pan/4xPFjv-68d5A?pwd=vRuu");
        assert_eq!(i.provider_id, "pan123");
        assert_eq!(i.share_id, "4xPFjv-68d5A");
        assert_eq!(i.passcode.as_deref(), Some("vRuu"));
    }

    #[test]
    fn pan123_classic_domain_hyphen_key() {
        let i = parse("https://www.123684.com/s/4xPFjv-68d5A?pwd=vRuu");
        assert_eq!(i.provider_id, "pan123");
        assert_eq!(i.share_id, "4xPFjv-68d5A");
        assert_eq!(i.passcode.as_deref(), Some("vRuu"));
    }

    #[test]
    fn pan123_classic_domain_plain_key() {
        let i = parse("https://www.123pan.com/s/abc123");
        assert_eq!(i.provider_id, "pan123");
        assert_eq!(i.share_id, "abc123");
        assert_eq!(i.passcode.as_deref(), None);
    }

    #[test]
    fn lanzou_com() {
        let i = parse("https://lanzoui.com/s/abc123");
        assert_eq!(i.provider_id, "lanzou");
        assert_eq!(i.share_id, "abc123");
    }

    #[test]
    fn lanzou_hash_route() {
        let i = parse("https://lanzn.com/#/s/xyz789");
        assert_eq!(i.provider_id, "lanzou");
        assert_eq!(i.share_id, "xyz789");
    }

    #[test]
    fn lanzou_alt_domain() {
        let i = parse("https://lanzouv.com/s/ab12cd");
        assert_eq!(i.provider_id, "lanzou");
        assert_eq!(i.share_id, "ab12cd");
    }

    #[test]
    fn weiyun() {
        let i = parse("https://share.weiyun.com/abc123XYZ");
        assert_eq!(i.provider_id, "weiyun");
        assert_eq!(i.share_id, "abc123XYZ");
    }

    #[test]
    fn unknown_returns_none() {
        assert!(parse_url_to_provider("https://example.com/s/xxx").is_none());
        assert!(parse_url_to_provider("").is_none());
    }

    #[test]
    fn query_param_skips_value_with_equals() {
        // Dart 版 kv.length==2 才命中：值里含 '=' 视为不匹配
        assert_eq!(query_param("https://x.com/s/1?pwd=a=b", "pwd"), None);
        assert_eq!(
            query_param("https://x.com/s/1?pwd=ab%20cd", "pwd"),
            Some("ab cd".to_string())
        );
    }

    // ── 逐盘第二形态 + 提取码各形态覆盖（对照 Dart/TS 两端） ──

    #[test]
    fn parse_share_url_alias() {
        let i = parse_share_url("https://share.weiyun.com/kQwErb123").unwrap();
        assert_eq!(i.provider_id, "weiyun");
    }

    #[test]
    fn baidu_hash_short_link_and_no_pwd() {
        let i = parse("https://pan.baidu.com/#/s/1xyz_9Ab?pwd=");
        assert_eq!(i.provider_id, "baidu");
        assert_eq!(i.share_id, "xyz_9Ab");
        // pwd= 空值不作为提取码。
        assert_eq!(i.passcode, None);
    }

    #[test]
    fn aliyun_legacy_domain() {
        let i = parse("https://www.aliyundrive.com/s/pwdId123");
        assert_eq!(i.provider_id, "aliyun");
        assert_eq!(i.share_id, "pwdId123");
        assert_eq!(i.passcode, None);
        let i2 = parse("https://www.alipan.com/s/abc/#/list?pwd=abcd");
        assert_eq!(i2.share_id, "abc");
        assert_eq!(i2.passcode.as_deref(), Some("abcd"));
    }

    #[test]
    fn quark_query_pwd_fallback() {
        // 尾缀提取码优先；无 # 尾缀时回退 ?pwd=。
        let i = parse("https://pan.quark.cn/s/abc123?pwd=qk88");
        assert_eq!(i.passcode.as_deref(), Some("qk88"));
    }

    #[test]
    fn uc_trailing_pwd() {
        let i = parse("https://drive.uc.cn/s/ucXyz#访问码:uc66");
        assert_eq!(i.provider_id, "uc");
        assert_eq!(i.share_id, "ucXyz");
        assert_eq!(i.passcode.as_deref(), Some("uc66"));
    }

    #[test]
    fn ecloud189_plain_t_path() {
        let i = parse("https://cloud.189.cn/t/NJRbUfrQfIZb");
        assert_eq!(i.provider_id, "ecloud189");
        assert_eq!(i.share_id, "NJRbUfrQfIZb");
        assert_eq!(i.passcode, None);
    }

    #[test]
    fn mobile139_with_pwd_param() {
        let i = parse("https://yun.139.com/shareweb/#/w/i/ShArE99?pwd=1390");
        assert_eq!(i.provider_id, "mobile139");
        assert_eq!(i.share_id, "ShArE99");
        assert_eq!(i.passcode.as_deref(), Some("1390"));
    }

    #[test]
    fn thunder_query_and_trailing() {
        let i = parse("https://pan.xunlei.com/s/XYabc123?pwd=xl11");
        // 尾缀缺失 → thunder 无 ?pwd 回退（对齐 Dart/TS：仅 trailingPwd）。
        assert_eq!(i.passcode, None);
        let i2 = parse("https://pan.xunlei.com/s/XYabc123#pwd12");
        assert_eq!(i2.passcode.as_deref(), Some("pwd12"));
    }

    #[test]
    fn pan123_share_domain_without_pwd() {
        let i = parse("https://1823556104.share.123pan.cn/123pan/4xPFjv");
        assert_eq!(i.provider_id, "pan123");
        assert_eq!(i.share_id, "4xPFjv");
    }

    #[test]
    fn pikpak_trailing_pwd_forms() {
        let i = parse("https://mypikpak.com/s/abcXYZ#pwd=pp22");
        assert_eq!(i.provider_id, "pikpak");
        assert_eq!(i.passcode.as_deref(), Some("pp22"));
        let i2 = parse("https://mypikpak.com/s/abcXYZ#pp22");
        assert_eq!(i2.passcode.as_deref(), Some("pp22"));
    }

    #[test]
    fn lanzou_domain_family() {
        // Dart/TS 蓝奏域名族完全一致：lanzou[a-z]?.com +
        // lanz(?:n|vf|pv|ou?i|ou?u|ou?x|ou?e).(com|net|org)。
        // 短形为 lanzoi/lanzou/lanzox/lanzoe（前缀 lanz + oi/ou/ox/oe；
        // 任务描述的 "lani/lanu/lanx/lane" 缺 z，两端均不识别）。
        for host in [
            "lanzn",
            "lanzvf",
            "lanzpv",
            "lanzoui",
            "lanzoi",
            "lanzouu",
            "lanzou",
            "lanzoux",
            "lanzox",
            "lanzoue",
            "lanzoe",
        ] {
            let i = parse(&format!("https://{host}.com/s/abc123"));
            assert_eq!(i.provider_id, "lanzou", "host={host}");
            assert_eq!(i.share_id, "abc123");
        }
        let i = parse("https://lanzpv.net/#/s/xyz789");
        assert_eq!(i.share_id, "xyz789");
        let i = parse("https://lanzn.org/#/s/xyz789");
        assert_eq!(i.provider_id, "lanzou");
        // lanosu 不在两端域名族内（任务所述"桌面认 lanosu"漂移在当前
        // 仓库代码中不存在：TS 与 Dart 逐字符相同）。
        assert!(parse_url_to_provider("https://lanosu.com/s/abc123").is_none());
    }

    #[test]
    fn lanzou_pwd_param() {
        let i = parse("https://lanzoui.com/s/abc123?pwd=lz99");
        assert_eq!(i.passcode.as_deref(), Some("lz99"));
    }

    #[test]
    fn weiyun_second_shape() {
        let i = parse("https://share.weiyun.com/Ab12Cd34?pwd=wv00");
        assert_eq!(i.provider_id, "weiyun");
        assert_eq!(i.share_id, "Ab12Cd34");
        assert_eq!(i.passcode.as_deref(), Some("wv00"));
    }

    #[test]
    fn lanzou_url_family_with_lanosu_fallback() {
        // Core 11 盘域名族命中
        for host in ["lanzoui", "lanzn", "lanzpv"] {
            assert!(is_lanzou_url(&format!("https://{host}.com/s/abc123")), "host={host}");
        }
        assert!(is_lanzou_url("https://lanzn.org/#/s/xyz789"));
        // 无 /s/ 路径不判为分享
        assert!(!is_lanzou_url("https://lanzoui.com/other"));
        // lanosu 漂移域兜底
        assert!(is_lanzou_url("https://lanosu.com/s/abc123"));
        // 其他盘与空串
        assert!(!is_lanzou_url("https://pan.baidu.com/s/1abc"));
        assert!(!is_lanzou_url(""));
    }

    #[test]
    fn yun139_share_url_family() {
        assert!(is_yun139_share_url("https://yun.139.com/shareweb/#/w/i/abcDEF123"));
        assert!(is_yun139_share_url("https://yun.139.com/shareweb/#/w/i/ShArE99?pwd=1"));
        // /share/{id} 形态（Core 域名族未覆盖，兜底命中）
        assert!(is_yun139_share_url("https://yun.139.com/share/abc123"));
        assert!(!is_yun139_share_url("https://yun.139.com/other"));
        assert!(!is_yun139_share_url("https://pan.baidu.com/share/abc"));
    }
}

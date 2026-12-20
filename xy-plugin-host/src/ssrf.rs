//! 出站 URL 防 SSRF 统一校验。
//!
//! 音乐/封面直链、插件 HTTP、账号 API 等出站目标均需经过本模块：
//! - 仅允许 http/https
//! - 拒绝带用户凭据的 URL
//! - 端口收敛到常见 Web 端口
//! - 拒绝 IP 字面量指向回环 / 私有 / link-local / 云元数据(169.254.169.254) / CGNAT /
//!   多播 / 保留 IP 等不可信目标，防止借插件探测内网与云元数据。
//!
//! > 说明：插件音源、在线搜索等业务本就要求「任意公网域名」，因此用 IP 字面量黑名单
//! > 而非域名白名单；域名解析结果不做禁区拒绝（兼容 VPN/TUN fake-ip 与企业内网 DNS），
//! > rebinding 由校验期钉住防御。

use crate::error::HostError;
use reqwest::dns::{Name, Resolve, Resolving};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 严格模式开关（内容类出站：封面/歌词/直链下载/壁纸/视频缓存等只应访问公网
/// CDN，额外拒绝 RFC1918/ULA/CGNAT 域名解析结果）。默认开启；
/// `XY_SSRF_ALLOW_PRIVATE_DNS=1` 可作为逃逸口（内网自建音源 CDN 等场景）。
fn strict_dns_enabled() -> bool {
    static V: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| {
        !matches!(
            std::env::var("XY_SSRF_ALLOW_PRIVATE_DNS").ok().as_deref(),
            Some("1") | Some("true") | Some("yes")
        )
    })
}

/// 运行时整体开关（默认启用 SSRF 防线；仅供极端排障场景关闭，正常不使用）。
static SSRF_DISABLED: AtomicBool = AtomicBool::new(false);

/// 关闭/恢复全部出站 SSRF 校验（排障逃生口；默认不需要调用）。
pub fn set_ssrf_disabled(disabled: bool) {
    SSRF_DISABLED.store(disabled, Ordering::Relaxed);
}

fn ssrf_disabled() -> bool {
    SSRF_DISABLED.load(Ordering::Relaxed)
}

/// 钉住解析结果的有效期：CDN IP 轮换后需重新解析/校验，不能永久钉住旧地址。
const PINNED_TTL: Duration = Duration::from_secs(300);
/// 钉住表条目上限，防止任意域名无限增长占用内存。
const PINNED_MAX_ENTRIES: usize = 512;
/// 自定义重定向策略需要自行限制跳转次数（reqwest 不会对 `Policy::custom` 套用默认上限）。
pub const MAX_REDIRECTS: usize = 10;

/// 已通过出站校验的 host → 钉住的公网解析结果（校验时刻解析 + 过期时间）。
///
/// 用途：reqwest 连接时直接用「校验时刻」解析出的 IP，配合 `OutboundDnsResolver`，
/// 根除「校验解析」与「连接解析」两次独立解析被 DNS rebinding 拉开造成的 TOCTOU 间隙。
fn pinned_ips() -> &'static Mutex<HashMap<String, (Instant, Vec<IpAddr>)>> {
    static M: OnceLock<Mutex<HashMap<String, (Instant, Vec<IpAddr>)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn record_pinned_ips(host: &str, ips: Vec<IpAddr>) {
    let key = host.to_ascii_lowercase();
    let mut m = pinned_ips().lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    m.retain(|_, (exp, _)| *exp > now);
    if !m.contains_key(&key) && m.len() >= PINNED_MAX_ENTRIES {
        if let Some(oldest) = m
            .iter()
            .min_by_key(|(_, (exp, _))| *exp)
            .map(|(k, _)| k.clone())
        {
            m.remove(&oldest);
        }
    }
    m.insert(key, (now + PINNED_TTL, ips));
}

fn pinned_anchor(host: &str) -> Option<Vec<IpAddr>> {
    let key = host.to_ascii_lowercase();
    let mut m = pinned_ips().lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    match m.get(&key) {
        Some((exp, ips)) if *exp > now => Some(ips.clone()),
        Some(_) => {
            m.remove(&key);
            None
        }
        None => None,
    }
}

/// 判定 IP 是否为代理 fake-ip 保留段（198.18.0.0/15）。
fn is_fake_ipv4(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 198 && (o[1] == 18 || o[1] == 19)
        }
        IpAddr::V6(_) => false,
    }
}

/// 判定 host 的钉住解析结果是否全部落在 fake-ip 保留段（198.18.0.0/15）。
///
/// 该段常见于代理软件 fake-ip 模式：本应用流量若被代理分应用排除（不走 TUN），
/// 直连这些地址必然黑洞直至超时。用于在 HTTP 层快速失败并给出针对性提示，
/// 正常走 TUN 的场景（fake-ip 连接被代理接管）不受影响，仍照常请求。
pub fn host_is_fake_ip_target(host: &str) -> bool {
    match pinned_anchor(host) {
        Some(ips) if !ips.is_empty() => ips.iter().all(is_fake_ipv4),
        _ => false,
    }
}

#[derive(serde::Deserialize)]
struct DohAnswerRecord {
    #[serde(rename = "type")]
    _type: i64,
    data: String,
}

#[derive(serde::Deserialize)]
struct DohResponse {
    #[serde(default, rename = "Answer")]
    answer: Vec<DohAnswerRecord>,
}

/// 用公共 DNS 的 DoH JSON API（IP 直连，不依赖系统 DNS）解析域名真实 A 记录。
///
/// 用于 fake-ip 环境：系统 DNS 被代理接管返回 198.18.0.0/15 假地址，而本应用
/// 又被代理分应用排除（直连假地址黑洞）时，绕过系统 DNS 拿到真实 IP 直连。
/// 结果已过滤内网/保留段（SSRF 防线不放松）。
pub async fn resolve_real_ips_via_doh(host: &str) -> Result<Vec<IpAddr>, HostError> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(4))
                .no_proxy()
                .build()
                .ok()
        })
        .clone()
        .ok_or_else(|| "DoH 客户端初始化失败".to_string())?;

    let endpoints = [
        format!("https://223.5.5.5/resolve?name={host}&type=A"),
        format!("https://120.53.53.53/dns-query?name={host}&type=A"),
    ];
    for ep in endpoints {
        let ok = async {
            let resp = client
                .get(&ep)
                .header("accept", "application/dns-json")
                .send()
                .await
                .ok()?;
            let text = resp.text().await.ok()?;
            let parsed: DohResponse = serde_json::from_str(&text).ok()?;
            let ips: Vec<IpAddr> = parsed
                .answer
                .iter()
                .filter(|a| a._type == 1)
                .filter_map(|a| a.data.parse::<IpAddr>().ok())
                .filter(|ip| !forbidden_ip(*ip) && !is_fake_ipv4(ip))
                .collect();
            if ips.is_empty() {
                None
            } else {
                Some(ips)
            }
        };
        if let Some(ips) = ok.await {
            return Ok(ips);
        }
    }
    Err(HostError::from(format!("DoH 解析失败: {host}")))
}

/// 解析域名并返回全部解析结果（供校验期钉住与 resolver 兜底复用）。
///
/// 系统 DNS 结果经 [`dns_answer_forbidden`] 硬拒 loopback/link-local/云元数据/
/// CGNAT/保留段（保留 RFC1918 与 fake-ip 以兼容 VPN/TUN，fake-ip 由 DoH 替换）；
/// 系统 DNS（getaddrinfo）失败时走 DoH 兜底。
pub async fn resolve_allowed_ips(host: &str, port: u16) -> Result<Vec<IpAddr>, HostError> {
    let resolved = system_resolve_allowed_ips(host, port, false).await;
    let mut ips = match resolved {
        Ok(ips) => ips,
        Err(sys_err) => {
            return resolve_real_ips_via_doh(host)
                .await
                .map_err(|doh_err| format!("{sys_err}; DoH 兜底也失败: {doh_err}"))
                .map_err(HostError::from);
        }
    };
    // fake-ip 结果（代理接管系统 DNS）→ 尝试 DoH 拿真实公网 IP；失败则保留
    // fake-ip 以兼容走 TUN 隧道的场景（见 resolver 注释）。
    if !ips.is_empty() && ips.iter().all(is_fake_ipv4) {
        if let Ok(real) = resolve_real_ips_via_doh(host).await {
            ips = real;
        }
    }
    Ok(ips)
}

/// 严格模式解析：内容类出站（封面/歌词/直链下载等）使用，额外拒绝
/// RFC1918/ULA/CGNAT 解析结果（受 `XY_SSRF_ALLOW_PRIVATE_DNS` 逃逸口控制）。
pub async fn resolve_allowed_ips_strict(host: &str, port: u16) -> Result<Vec<IpAddr>, HostError> {
    let resolved = system_resolve_allowed_ips(host, port, true).await;
    let mut ips = match resolved {
        Ok(ips) => ips,
        Err(sys_err) => {
            return resolve_real_ips_via_doh(host)
                .await
                .map_err(|doh_err| format!("{sys_err}; DoH 兜底也失败: {doh_err}"))
                .map_err(HostError::from);
        }
    };
    if !ips.is_empty() && ips.iter().all(is_fake_ipv4) {
        if let Ok(real) = resolve_real_ips_via_doh(host).await {
            ips = real;
        }
    }
    Ok(ips)
}

/// 系统 DNS 解析（getaddrinfo），并硬拒 loopback / link-local / 云元数据 /
/// 未指定 / 多播 / 保留段结果；严格模式（`strict=true` 且未设
/// `XY_SSRF_ALLOW_PRIVATE_DNS` 逃逸口）额外拒绝 RFC1918/ULA/CGNAT。
/// fake-ip(198.18/15) 保留由上层 DoH 替换。
async fn system_resolve_allowed_ips(
    host: &str,
    port: u16,
    strict: bool,
) -> Result<Vec<IpAddr>, HostError> {
    let addrs = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| format!("域名解析失败: {host} ({e})"))?;
    let forbidden = match strict && strict_dns_enabled() {
        true => strict_dns_forbidden as fn(IpAddr) -> bool,
        false => dns_answer_forbidden as fn(IpAddr) -> bool,
    };
    let mut out: Vec<IpAddr> = Vec::new();
    let mut rejected: Vec<IpAddr> = Vec::new();
    for sa in addrs {
        let ip = sa.ip();
        if is_fake_ipv4(&ip) || !forbidden(ip) {
            if !out.contains(&ip) {
                out.push(ip);
            }
        } else if !rejected.contains(&ip) {
            rejected.push(ip);
        }
    }
    if out.is_empty() {
        if !rejected.is_empty() {
            return Err(HostError::from(format!(
                "域名解析结果命中禁区（内网/保留地址）: {host} -> {:?}",
                rejected
            )));
        }
        return Err(HostError::from(format!("域名未解析到任何地址: {host}")));
    }
    Ok(out)
}

/// 域名解析结果禁入判定（lenient 基线）：硬拒 loopback / link-local(云元数据) /
/// 未指定 / 多播 / 保留段；RFC1918、ULA、CGNAT 保留以兼容 VPN/TUN（内容类出站
/// 由 [`strict_dns_forbidden`] 额外拒绝），fake-ip(198.18/15) 交上层 DoH 替换。
fn dns_answer_forbidden(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            let a = o[0];
            let b = o[1];
            if a == 198 && (b == 18 || b == 19) {
                return false; // fake-ip / 基准测试段由代理接管，交给上层 DoH 替换
            }
            v4.is_unspecified()
                || a == 0 // 0.0.0.0/8
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || (a == 192 && b == 0 && (o[2] == 0 || o[2] == 2))
                || (a == 198 && b == 51 && o[2] == 100)
                || (a == 203 && b == 0 && o[2] == 113)
                || a >= 240
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            let ipv4_mapped = seg[0..6] == [0, 0, 0, 0, 0, 0xffff];
            if ipv4_mapped {
                if let Some(v4) = v6.to_ipv4_mapped() {
                    return dns_answer_forbidden(IpAddr::V4(v4));
                }
            }
            // NAT64 64:ff9b::/96 内嵌 IPv4
            if seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2..6] == [0, 0, 0, 0] {
                let v4 = Ipv4Addr::new(
                    (seg[6] >> 8) as u8,
                    seg[6] as u8,
                    (seg[7] >> 8) as u8,
                    seg[7] as u8,
                );
                return dns_answer_forbidden(IpAddr::V4(v4));
            }
            // 6to4 2002::/16 内嵌 IPv4（seg[1], seg[2]）
            if seg[0] == 0x2002 {
                let v4 = Ipv4Addr::new(
                    (seg[1] >> 8) as u8,
                    seg[1] as u8,
                    (seg[2] >> 8) as u8,
                    seg[2] as u8,
                );
                return dns_answer_forbidden(IpAddr::V4(v4));
            }
            v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || (seg[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
                || (seg[0] == 0x0100 && seg[1] == 0) // discard 100::/64
                || (seg[0] == 0x2001 && seg[1] == 0x0db8) // 文档 2001:db8::/32
                || seg[0] == 0
        }
    }
}

/// 严格模式（内容类出站）额外拒绝：RFC1918 私网、ULA fc00::/7、CGNAT 100.64/10。
/// 封面/歌词/直链下载等目标应是公网 CDN，命中这些段即视为 SSRF 探测。
fn strict_dns_forbidden(ip: IpAddr) -> bool {
    if dns_answer_forbidden(ip) {
        return true;
    }
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || (o[0] == 100 && (64..=127).contains(&o[1]))
        }
        IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00,
    }
}

/// reqwest 自定义 DNS resolver：连接时将域名解析为「已校验的公网 IP」。
///
/// - 该 host 已通过出站校验（已钉住）→ 直接返回校验时刻的 IP，杜绝 rebinding
///   （严格模式会复核钉住结果是否命中严格禁区，防止 lenient 钉住污染）；
/// - 否则（如 reqwest 内部跟随的重定向目标）→ 即时解析兜底
///   （lenient / strict 分别见 resolve_allowed_ips[_strict]）。
#[derive(Clone, Debug, Default)]
pub struct OutboundDnsResolver {
    /// 严格模式：内容类出站客户端使用（额外拒 RFC1918/ULA/CGNAT）。
    pub strict: bool,
}

impl Resolve for OutboundDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let strict = self.strict;
        let host = name.as_str().to_ascii_lowercase();
        Box::pin(async move {
            let ips: Vec<IpAddr> = match pinned_anchor(&host) {
                Some(ips) if !ips.is_empty() => {
                    // 严格客户端复核 lenient 钉住结果，防止私网 IP 借钉住表穿透
                    if strict {
                        let clean: Vec<IpAddr> = ips
                            .iter()
                            .copied()
                            .filter(|ip| !strict_dns_forbidden(*ip))
                            .collect();
                        if clean.is_empty() {
                            resolve_allowed_ips_strict(&host, 443)
                                .await
                                .map_err(boxed_io_err)?
                        } else {
                            clean
                        }
                    } else {
                        ips
                    }
                }
                _ if strict => resolve_allowed_ips_strict(&host, 443)
                    .await
                    .map_err(boxed_io_err)?,
                _ => {
                    let mut raw = resolve_allowed_ips(&host, 443)
                        .await
                        .map_err(boxed_io_err)?;
                    // fake-ip 环境（系统 DNS 被代理接管返回 198.18.0.0/15 假地址，且本应用
                    // 被代理分应用排除、未走其隧道时，直连假地址必然黑洞直至超时）：
                    // 尝试 DoH 独立解析真实 IP 并替换——排除场景直连真实 IP 可达，TUN
                    // 场景连真实 IP 仍会被代理接管，两种链路形态都不劣于现状。DoH 失败
                    // 时保留 fake-ip 结果，维持 TUN 兼容行为不回退。
                    if !raw.is_empty() && raw.iter().all(is_fake_ipv4) {
                        if let Ok(real) = resolve_real_ips_via_doh(&host).await {
                            raw = real;
                        }
                    }
                    raw
                }
            };
            // reqwest 会用 URL 端口覆盖此处 SocketAddr 的端口，故端口先置 0
            let addrs: Box<dyn Iterator<Item = SocketAddr> + Send> =
                Box::new(ips.into_iter().map(|ip| SocketAddr::new(ip, 0)));
            Ok(addrs)
        })
    }
}

/// 供 reqwest `ClientBuilder::dns_resolver` 使用的 Arc 版（reqwest 该 API 接受 `Arc<dyn Resolve>`）。
pub fn pinned_dns_resolver() -> std::sync::Arc<OutboundDnsResolver> {
    std::sync::Arc::new(OutboundDnsResolver { strict: false })
}

/// 严格模式 resolver：内容类出站客户端使用（封面/歌词/直链下载等）。
pub fn pinned_dns_resolver_strict() -> std::sync::Arc<OutboundDnsResolver> {
    std::sync::Arc::new(OutboundDnsResolver { strict: true })
}

/// 出站 HTTP 客户端统一基线（单点）：SSRF 重定向策略 + 解析钉住。
/// `strict=true` 用于内容类出站（额外拒绝私网/ULA/CGNAT 解析结果）；
/// 调用方按需继续链式设置 timeout / user_agent / 解压等。
pub fn outbound_client_builder(strict: bool) -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder().redirect(ssrf_redirect_policy());
    if strict {
        builder.dns_resolver(pinned_dns_resolver_strict())
    } else {
        builder.dns_resolver(pinned_dns_resolver())
    }
}

/// 快速构建默认出站客户端（严格档），失败错误转为字符串。
pub fn build_outbound_client(strict: bool) -> Result<reqwest::Client, HostError> {
    outbound_client_builder(strict)
        .build()
        .map_err(|e| e.to_string())
        .map_err(HostError::from)
}

fn boxed_io_err(e: HostError) -> Box<dyn std::error::Error + Send + Sync> {
    std::io::Error::other(e.to_string()).into()
}

/// 允许显式使用的端口（缺省按 scheme 的 80/443 允许）。常见 Web/CDN 端口。
fn port_allowed(port: u16) -> bool {
    // 8082 被部分 bilibili 三方音源使用（m4s 直链）
    matches!(port, 80 | 443 | 3000 | 8000 | 8080 | 8082 | 8443 | 8888)
}

/// 判断 IP 是否为不可信目标（内网/回环/保留等）。
/// 不短路 IPv6 `to_ipv4()`（`::1` 会被错误映射为 0.0.0.1），
/// 仅对真正的 IPv4-mapped（::ffff:a.b.c.d，第 6 组为 0xffff）按 IPv4 判定。
pub fn forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => forbidden_ipv4(v4),
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            let ipv4_mapped = seg[0..5] == [0, 0, 0, 0, 0] && seg[5] == 0xffff;
            if ipv4_mapped {
                if let Some(v4) = v6.to_ipv4_mapped() {
                    return forbidden_ipv4(v4);
                }
            }
            // NAT64 64:ff9b::/96 内嵌 IPv4
            if seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2..6] == [0, 0, 0, 0] {
                let v4 = Ipv4Addr::new(
                    (seg[6] >> 8) as u8,
                    seg[6] as u8,
                    (seg[7] >> 8) as u8,
                    seg[7] as u8,
                );
                if forbidden_ipv4(v4) {
                    return true;
                }
            }
            // 6to4 2002::/16 内嵌 IPv4
            if seg[0] == 0x2002 {
                let v4 = Ipv4Addr::new(
                    (seg[1] >> 8) as u8,
                    seg[1] as u8,
                    (seg[2] >> 8) as u8,
                    seg[2] as u8,
                );
                if forbidden_ipv4(v4) {
                    return true;
                }
            }
            v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (seg[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
                || (seg[0] == 0x0100 && seg[1] == 0) // discard 100::/64
                || (seg[0] == 0x2001 && seg[1] == 0x0db8) // 文档 2001:db8::/32
                || seg[0] == 0 // ::/8（含未映射的兼容地址）
        }
    }
}

fn forbidden_ipv4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    let a = o[0];
    let b = o[1];
    v4.is_unspecified()
        || a == 0 // 0.0.0.0/8
        || v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_broadcast()
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 CGNAT 共享地址
        || (a == 192 && b == 0 && (o[2] == 2 || o[2] == 0)) // 192.0.0.0/24、192.0.2.0/24
        || (a == 198 && (b == 18 || b == 19)) // 198.18.0.0/15 基准测试/fake-ip
        || (a == 198 && b == 51 && o[2] == 100) // 198.51.100.0/24 文档
        || (a == 203 && b == 0 && o[2] == 113) // 203.0.113.0/24 文档
        || a >= 224 // 224.0.0.0/4 及以上（多播/保留）
}

/// 校验 host：仅 IP 字面量命中禁区时拒绝（SSRF 核心防线，保留）。
///
/// 域名不做 DNS 结果黑名单校验（原因见 resolve_allowed_ips），
/// 也不再同步阻塞 getaddrinfo —— rebinding 由校验期钉住机制防御。
fn check_host(host: &str) -> Result<(), HostError> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return if !ssrf_disabled() && forbidden_ip(ip) {
            Err(HostError::from(format!(
                "目标地址被禁止（内网/保留地址）: {ip}"
            )))
        } else {
            Ok(())
        };
    }
    Ok(())
}

/// 轻量出站校验：仅当 host 是 IP 字面量且命中禁区时拒绝。
///
/// 不做 DNS 解析、不做端口白名单，用于音源直链这类端口/IP 多样、不宜硬校验的播放目标，
/// 只挡"直写内网/回环/保留地址"这种明显恶意字面量。
pub fn validate_url_ip_literal(url: &str) -> Result<(), HostError> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("无效的 URL: {e}"))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(HostError::from(format!(
            "仅允许 http/https，收到: {scheme}"
        )));
    }
    // 域名不做 DNS 校验（避免误伤多 IP/CDN），仅拦截 IP 字面量命中禁区。
    // 注意 reqwest 的 host_str() 对 IPv6 会带方括号（如 [::1]），须先去掉再解析。
    let host = parsed.host_str().ok_or("URL 缺少主机名")?;
    let host_trim = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host_trim.parse::<IpAddr>() {
        if !ssrf_disabled() && forbidden_ip(ip) {
            return Err(HostError::from(format!(
                "目标地址被禁止（内网/保留地址）: {ip}"
            )));
        }
    }
    Ok(())
}

/// 轻量出站校验（DSP 播放入口专用）：在 validate_url_ip_literal 基础上放行
/// 本机回环地址。
///
/// 移动端在线播放的 DSP 管线输入是 Dart 本地回环代理 URL（127.0.0.1，
/// 负责插件请求头注入/缓存伺服/流量收口），属进程内合法链路，必须允许；
/// 与桌面端不同（桌面端喂给 DSP 的是真实 CDN 直链），此处一刀切会杀死全部
/// 在线音效。云元数据/私网/CGNAT/多播等禁区依旧拒绝。
pub fn validate_url_ip_literal_allow_loopback(url: &str) -> Result<(), HostError> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("无效的 URL: {e}"))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(HostError::from(format!(
            "仅允许 http/https，收到: {scheme}"
        )));
    }
    let host = parsed.host_str().ok_or("URL 缺少主机名")?;
    let host_trim = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host_trim.parse::<IpAddr>() {
        let is_loopback = match ip {
            IpAddr::V4(v4) => v4.is_loopback(),
            IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => v4.is_loopback(),
                None => v6.is_loopback(),
            },
        };
        if !is_loopback && forbidden_ip(ip) {
            return Err(HostError::from(format!(
                "目标地址被禁止（内网/保留地址）: {ip}"
            )));
        }
    }
    Ok(())
}

/// 轻量重定向策略：每个跳转目标只做 IP 字面量校验（域名不查 DNS、不做端口白名单）。
///
/// 用于播放流、用户配置的 WebDAV/账号 API 等端口/IP 多样、不宜硬校验的目标，
/// 只拦截跳转到"直写内网/保留地址"的重定向，对公网域名完全放行，误伤≈0。
pub fn ip_literal_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > MAX_REDIRECTS {
            return attempt.error(std::io::Error::other("重定向次数过多"));
        }
        if validate_url_ip_literal(attempt.url().as_str()).is_ok() {
            attempt.follow()
        } else {
            attempt.error(std::io::Error::other("重定向目标被安全策略禁止"))
        }
    })
}

/// 校验并解析出站 URL（同步版，供重定向策略等无法 await 的场景使用）。
///
/// 返回重组后的请求 URL 主体（scheme://host:port）供后续校验，并拒绝不可信目标。
pub fn validate_outbound_url_sync(url: &str) -> Result<reqwest::Url, HostError> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("无效的 URL: {e}"))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(HostError::from(format!(
            "仅允许 http/https，收到: {scheme}"
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(HostError::from("URL 不得包含用户凭据".to_string()));
    }
    let host = parsed
        .host_str()
        .ok_or("URL 缺少主机名".to_string())?
        // host_str 对 IPv6 会带方括号（如 [::1]），check_host 需识别为 IP 字面量
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    if let Some(p) = parsed.port() {
        if !port_allowed(p) {
            return Err(HostError::from(format!(
                "端口不在允许范围（80/443/3000/8000/8080/8082/8443/8888）: {p}"
            )));
        }
    }
    check_host(&host)?;
    Ok(parsed)
}

/// 校验出站 URL（异步版，命令入口使用）。
///
/// 在同步校验的基础上，用 tokio 的 DNS 解析再校验一遍实际解析地址，
/// 以防御部分解析时序差异。
pub async fn validate_outbound_url(url: &str) -> Result<reqwest::Url, HostError> {
    validate_outbound_url_inner(url, false).await
}

/// 严格模式校验：内容类出站（封面/歌词/直链下载/壁纸/视频缓存）使用，
/// 域名解析结果额外拒绝 RFC1918/ULA/CGNAT（`XY_SSRF_ALLOW_PRIVATE_DNS=1` 可逃逸）。
pub async fn validate_outbound_url_strict(url: &str) -> Result<reqwest::Url, HostError> {
    validate_outbound_url_inner(url, true).await
}

async fn validate_outbound_url_inner(url: &str, strict: bool) -> Result<reqwest::Url, HostError> {
    let parsed = validate_outbound_url_sync(url)?;
    let host = parsed
        .host_str()
        .ok_or("URL 缺少主机名".to_string())?
        // host_str 对 IPv6 会带方括号（如 [::1]），先去掉便于按 IP 字面量识别
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let default_port: u16 = if parsed.scheme() == "https" { 443 } else { 80 };
    let port = parsed.port().unwrap_or(default_port);

    // 若 host 是 IP 字面量，同步校验已覆盖；仅域名再经解析复核，并把合规 IP 钉住，
    // 供 OutboundDnsResolver 在连接时直接复用，杜绝 DNS rebinding 的校验/连接两次解析偏差。
    if host.parse::<IpAddr>().is_err() {
        let mut ips = if strict {
            resolve_allowed_ips_strict(&host, port).await?
        } else {
            resolve_allowed_ips(&host, port).await?
        };
        // fake-ip 环境（系统 DNS 被代理接管返回 198.18.0.0/15 且本应用未走其隧道时
        // 直连黑洞）：用 DoH 独立解析真实 IP 替换钉住值，TLS/SNI 仍按域名、SSRF 过滤保留
        if ips.iter().all(is_fake_ipv4) {
            if let Ok(real) = resolve_real_ips_via_doh(&host).await {
                ips = real;
            }
        }
        record_pinned_ips(&host, ips);
    }
    Ok(parsed)
}

/// 供重定向策略使用的目标校验：重定向跳转到不可信目标时返回错误。
///
/// reqwest 的 `Policy::custom` 是同步回调，这里用同步解析封堵内网跳转。
pub fn redirect_target_allowed(url: &str) -> bool {
    // 仅拦截明确不可信的目标；解析失败/异常一律视为拒绝（fail-closed）
    validate_outbound_url_sync(url).is_ok()
}

/// 构建内置 SSRF 防护的重定向策略：
/// 初始请求允许（跟随重定向），但每个跳转目标都需通过出站校验，否则视为致命错误。
/// 若客户端已禁用重定向则不启用策略（调用方负责）。
pub fn ssrf_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > MAX_REDIRECTS {
            return attempt.error(std::io::Error::other("重定向次数过多"));
        }
        if !redirect_target_allowed(attempt.url().as_str()) {
            attempt.error(std::io::Error::other("重定向目标被安全策略禁止"))
        } else {
            attempt.follow()
        }
    })
}

/// 自定义重定向策略（显式限制跳转次数，并按 `validator` 校验每个跳转目标）。
/// 供需要独立重定向上限的调用方（如插件 HTTP 桥 `follow` 参数）使用。
pub fn limited_redirect_policy(
    max_redirects: usize,
    validator: fn(&str) -> bool,
) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() > max_redirects {
            return attempt.error(std::io::Error::other("重定向次数过多"));
        }
        if validator(attempt.url().as_str()) {
            attempt.follow()
        } else {
            attempt.error(std::io::Error::other("重定向目标被安全策略禁止"))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forbidden_ipv4_covers_private_loopback_linklocal() {
        assert!(forbidden_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))));
        assert!(forbidden_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))));
        assert!(forbidden_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))));
        assert!(forbidden_ip(IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1))));
        assert!(forbidden_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))));
        assert!(forbidden_ip(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1))));
        assert!(forbidden_ip(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1))));
        assert!(forbidden_ip(IpAddr::V4(Ipv4Addr::UNSPECIFIED)));
    }

    #[test]
    fn forbidden_ranges_cover_198_19_and_nat64() {
        // 198.18.0.0/15 两段都拦
        assert!(forbidden_ip(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1))));
        assert!(forbidden_ip(IpAddr::V4(Ipv4Addr::new(198, 19, 0, 1))));
        // 0.0.0.0/8
        assert!(forbidden_ip(IpAddr::V4(Ipv4Addr::new(0, 1, 2, 3))));
        // NAT64 内嵌内网 IPv4
        assert!(forbidden_ip(IpAddr::V6("64:ff9b::a00:1".parse().unwrap())));
        assert!(!forbidden_ip(IpAddr::V6(
            "64:ff9b::808:808".parse().unwrap()
        )));
    }

    #[test]
    fn dns_answer_filters_hard_forbidden_but_keeps_vpn_ranges() {
        // 硬禁区：回环 / link-local(元数据) / 未指定 一律拒绝
        assert!(dns_answer_forbidden("127.0.0.1".parse().unwrap()));
        assert!(dns_answer_forbidden("169.254.169.254".parse().unwrap()));
        assert!(dns_answer_forbidden("0.0.0.0".parse().unwrap()));
        // RFC1918/ULA/CGNAT 在 lenient 下保留（VPN/TUN 兼容）
        assert!(!dns_answer_forbidden("10.0.0.5".parse().unwrap()));
        assert!(!dns_answer_forbidden("fd00::1".parse().unwrap()));
        assert!(!dns_answer_forbidden("100.64.0.1".parse().unwrap()));
        // 严格模式（内容类出站）额外拒绝私网/ULA/CGNAT
        assert!(strict_dns_forbidden("10.0.0.5".parse().unwrap()));
        assert!(strict_dns_forbidden("192.168.1.1".parse().unwrap()));
        assert!(strict_dns_forbidden("fd00::1".parse().unwrap()));
        assert!(strict_dns_forbidden("100.64.0.1".parse().unwrap()));
        // fake-ip 与公网在两种模式下都放行（严格模式由 DoH 替换/黑名单兜住）
        assert!(!dns_answer_forbidden("198.18.0.1".parse().unwrap()));
        assert!(!dns_answer_forbidden("198.19.0.1".parse().unwrap()));
        assert!(!strict_dns_forbidden("198.18.0.1".parse().unwrap()));
        assert!(!dns_answer_forbidden("1.1.1.1".parse().unwrap()));
        assert!(!strict_dns_forbidden("1.1.1.1".parse().unwrap()));
    }

    #[test]
    fn public_ipv4_allowed() {
        assert!(!forbidden_ip(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
        assert!(!forbidden_ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))));
    }

    #[test]
    fn ipv6_loopback_ula_and_mapped_v4() {
        assert!(forbidden_ip(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)));
        assert!(forbidden_ip(IpAddr::V6("fd00::1".parse().unwrap())));
        assert!(forbidden_ip(IpAddr::V6("fe80::1".parse().unwrap())));
        // ::ffff:127.0.0.1 → 127.0.0.1 被禁
        assert!(forbidden_ip(IpAddr::V6(
            "::ffff:127.0.0.1".parse().unwrap()
        )));
        assert!(!forbidden_ip(IpAddr::V6(
            "2606:4700:4700::1111".parse().unwrap()
        )));
    }

    #[test]
    fn rejects_bad_scheme_and_credentials() {
        assert!(validate_outbound_url_sync("file:///etc/passwd").is_err());
        assert!(validate_outbound_url_sync("ftp://example.com/x").is_err());
        assert!(validate_outbound_url_sync("https://user:pw@example.com/").is_err());
    }

    #[test]
    fn rejects_literal_private_ip_url() {
        assert!(validate_outbound_url_sync("http://127.0.0.1/admin").is_err());
        assert!(validate_outbound_url_sync("http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_outbound_url_sync("http://192.168.0.1/x").is_err());
    }

    #[test]
    fn accepts_public_http_url() {
        assert!(validate_outbound_url_sync("https://example.com/song.mp3").is_ok());
        assert!(validate_outbound_url_sync("http://1.1.1.1/file.flac").is_ok());
    }

    #[test]
    fn rejects_uncommon_port() {
        assert!(validate_outbound_url_sync("http://example.com:3128/").is_err());
    }

    #[test]
    fn rejects_internal_ip_literal() {
        assert!(
            validate_url_ip_literal("http://127.0.0.1/x").is_err(),
            "127.0.0.1"
        );
        assert!(
            validate_url_ip_literal("http://10.0.0.5/x").is_err(),
            "10.0.0.5"
        );
        assert!(
            validate_url_ip_literal("http://169.254.169.254/latest/meta-data").is_err(),
            "meta"
        );
        assert!(validate_url_ip_literal("http://[::1]/x").is_err(), "::1");
        assert!(
            validate_url_ip_literal("http://[::ffff:192.168.1.1]/x").is_err(),
            "v4mapped"
        );
    }

    #[test]
    fn dsp_entry_allows_loopback_only() {
        // DSP 播放入口：回环代理 URL 放行
        assert!(
            validate_url_ip_literal_allow_loopback("http://127.0.0.1:8765/token/audio?u=x").is_ok()
        );
        assert!(validate_url_ip_literal_allow_loopback("http://[::1]:8765/x").is_ok());
        assert!(validate_url_ip_literal_allow_loopback("http://[::ffff:127.0.0.1]/x").is_ok());
        // 其余禁区（云元数据/私网/CGNAT/多播）依旧拒绝
        assert!(
            validate_url_ip_literal_allow_loopback("http://169.254.169.254/latest/meta-data")
                .is_err()
        );
        assert!(validate_url_ip_literal_allow_loopback("http://10.0.0.5/x").is_err());
        assert!(validate_url_ip_literal_allow_loopback("http://192.168.1.1/x").is_err());
        assert!(validate_url_ip_literal_allow_loopback("http://100.64.0.1/x").is_err());
        // 非 http(s) scheme 拒绝
        assert!(validate_url_ip_literal_allow_loopback("file:///etc/passwd").is_err());
    }

    #[test]
    fn accepts_public_ip_literal_and_domain() {
        assert!(validate_url_ip_literal("http://1.1.1.1/file.flac").is_ok());
        assert!(validate_url_ip_literal("https://example.com/song.mp3").is_ok());
        // 域名不做 DNS/端口校验，仅非 http(s) scheme 才拒
        assert!(validate_url_ip_literal("ftp://example.com/x").is_err());
    }

    #[tokio::test]
    async fn outbound_dns_resolver_uses_pinned_ips_without_network() {
        // 钉住一个 host → resolver 直接返回该校验时刻的 IP，不触发真实 DNS
        let ip: IpAddr = "1.2.3.4".parse().unwrap();
        record_pinned_ips("pinned.example", vec![ip]);
        let resolver = pinned_dns_resolver();
        let name: reqwest::dns::Name = "pinned.example".parse().unwrap();
        let fut = resolver.resolve(name);
        let mut addr = tokio::time::timeout(std::time::Duration::from_secs(2), fut)
            .await
            .expect("resolver 不应超时")
            .expect("解析应成功");
        assert!(addr.any(|sa| sa.ip() == ip));
    }

    #[tokio::test]
    async fn outbound_dns_resolver_rejects_pinned_forbidden_redirect_rebinding() {
        // 即使攻击者让校验期解析到公网、连接期 rebinding 到内网，resolver 也只认钉住的 IP，
        // 且兜底路径（未钉住）会对任何内网 IP 拒绝 —— 本用例验证兜底拒绝。
        // 直接构造「域名未钉住时解析到内网」场景：用不可达 TLD，防意外命中真实 DNS 永远失败。
        let resolver = pinned_dns_resolver();
        let name: reqwest::dns::Name = "ssrf-rebinding-fail.invalid".parse().unwrap();
        let fut = resolver.resolve(name);
        // 未钉住 + 解析失败/命中禁区 → 都必须返回 Err（不返回内网 IP）
        let res = tokio::time::timeout(std::time::Duration::from_secs(15), fut)
            .await
            .expect("resolver 不应超时");
        // 注：系统解析失败后会走 DoH 兜底再试一轮（见 resolve_allowed_ips），
        // 不可达 TLD 的总耗时 ≈ 系统失败 + 两个 DoH 端点查询，超时上限需放宽。
        // .invalid 应解析失败，或即便解析也不应是内网 → 结果为 Err 或非内网
        match res {
            Err(_) => {}
            Ok(addr) => {
                for sa in addr {
                    assert!(!forbidden_ip(sa.ip()), "兜底不允许返回内网 IP");
                }
            }
        }
    }

    #[tokio::test]
    async fn resolve_allowed_ips_chains_system_and_doh_errors() {
        // 系统 DNS 失败 → DoH 兜底也失败时，错误链必须同时带上两级原因，
        // 便于现场日志区分「系统解析被管控」与「DoH 也不通」
        let err = resolve_allowed_ips("doh-fallback-error-chain-test.invalid", 443)
            .await
            .unwrap_err();
        assert!(
            err.contains("域名解析失败") && err.contains("DoH 兜底也失败"),
            "错误应包含系统与 DoH 两级原因: {err}"
        );
    }

    #[tokio::test]
    #[ignore = "需要外网访问 DoH 端点，手动 cargo test -- --ignored 验证"]
    async fn doh_rescues_domain_when_system_dns_fails() {
        // 修复验证：厂商 ROM 把特定 uid 的系统 DNS 路由到失效上下文（瞬时 EAI_NODATA）时，
        // DoH 兜底必须能独立解析出公网 IP（IP 直连端点，不经过系统 DNS）
        let ips = resolve_real_ips_via_doh("api.xianyumusic.cn")
            .await
            .expect("DoH 应解析出公网 IP");
        assert!(!ips.is_empty(), "应至少解析到一个 IP");
        for ip in &ips {
            assert!(!forbidden_ip(*ip), "DoH 结果不允许内网/保留段: {ip}");
            assert!(!is_fake_ipv4(ip), "DoH 结果不允许 fake-ip: {ip}");
        }
    }
}

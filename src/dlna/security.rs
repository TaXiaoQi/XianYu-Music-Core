//! DLNA 专用出站安全策略（双端同步一份代码，勿在本端私自改动）。
//!
//! 与全局 SSRF 基线不同，DLNA 设备位于用户局域网，且控制端点端口任意
//! （常见 49152+），因此不能套用全局公网/常见端口白名单：
//! - **DMC 设备控制客户端**（`lan_client`）：仅允许访问局域网地址
//!   （RFC1918 / IPv6 ULA / link-local AutoIP），拒绝公网、回环与云元数据地址；
//!   每次解析与重定向都会重新按该策略校验，防 SSRF/DNS rebinding。
//! - **媒体透传客户端**（`media_client`）：媒体直链可能来自公网 CDN、自建
//!   WebDAV 或本机回环代理，允许公网/私网/回环，但仍拒绝 link-local、
//!   云元数据、组播/广播/未指定/保留地址；域名解析复用全局 lenient 基线
//!   （含 fake-ip 处理）并叠加 DLNA 作用域过滤。
//! - 媒体代理 URL 与 DMC 控制 URL 在请求前都要再过一遍异步校验，
//!   避免调用方传入自定义 client 时绕过策略。

use crate::error::CoreError;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

const MAX_REDIRECTS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    LanOnly,
    Playback,
}

fn ipv4_is_metadata(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    // 常见云厂商元数据地址：AWS/GCP/Azure 169.254.169.254、ECS 169.254.170.2、
    // 阿里云 100.100.100.200（在 IPv4 中单独特殊处理）
    o == [169, 254, 169, 254] || o == [169, 254, 170, 2] || o == [100, 100, 100, 200]
}

fn ipv6_is_metadata(v6: Ipv6Addr) -> bool {
    // AWS IPv6 IMDS 与常见链路本地元数据地址；link-local 本身在 Playback 也拒绝
    v6 == Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x0254)
}

/// 提取 IPv6 中内嵌的 IPv4（IPv4-mapped / IPv4-compatible / NAT64 / 6to4），
/// 用于让作用域判定覆盖过渡地址，避免借 IPv6 形态绕过 IPv4 黑名单。
fn embedded_ipv4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    if let Some(v4) = v6.to_ipv4_mapped() {
        return Some(v4);
    }
    let seg = v6.segments();
    let v4_from_tail =
        |a: u16, b: u16| Ipv4Addr::new((a >> 8) as u8, a as u8, (b >> 8) as u8, b as u8);
    // IPv4-compatible ::a.b.c.d（排除 :: 与 ::1）
    if seg[0..6] == [0, 0, 0, 0, 0, 0] {
        if v6.is_loopback() || v6.is_unspecified() {
            return None;
        }
        return Some(v4_from_tail(seg[6], seg[7]));
    }
    // NAT64 64:ff9b::/96
    if seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2..6] == [0, 0, 0, 0] {
        return Some(v4_from_tail(seg[6], seg[7]));
    }
    // 6to4 2002::/16（内嵌于 seg[1], seg[2]）
    if seg[0] == 0x2002 {
        return Some(v4_from_tail(seg[1], seg[2]));
    }
    None
}

fn is_metadata(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_is_metadata(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = embedded_ipv4(v6) {
                ipv4_is_metadata(v4)
            } else {
                ipv6_is_metadata(v6)
            }
        }
    }
}

/// 局域网目标判定：仅 RFC1918 / IPv6 ULA / link-local(AutoIP)，显式排除回环、
/// 公网、CGNAT、元数据地址。用于 DMC 访问设备描述/控制端点。
fn is_lan_ip(ip: IpAddr) -> bool {
    if is_metadata(ip) {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_lan_ip(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            // ULA fc00::/7（含 fd00:ec2::254 已在元数据判定排除）或 link-local fe80::/10
            (seg[0] & 0xfe00) == 0xfc00 || (seg[0] & 0xffc0) == 0xfe80
        }
    }
}

///  IPv4 播放目标判定：允许公网/私网/回环/fake-ip，拒绝元数据、link-local、
/// 未指定/本网络(0/8)、组播、广播、保留(240/4) 及常见文档/基准测试段。
fn ipv4_is_playback(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    let a = o[0];
    let b = o[1];
    !(v4.is_unspecified()
        || a == 0
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_broadcast()
        || a >= 240
        || (a == 192 && b == 0 && (o[2] == 0 || o[2] == 2))
        || (a == 198 && b == 51 && o[2] == 100)
        || (a == 203 && b == 0 && o[2] == 113))
}

/// 播放媒体目标判定：允许公网/私网/回环，拒绝 link-local（含云元数据）、
/// 未指定、组播/广播、保留及元数据地址。
fn is_playback_ip(ip: IpAddr) -> bool {
    if is_metadata(ip) {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => ipv4_is_playback(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = embedded_ipv4(v6) {
                return is_playback_ip(IpAddr::V4(v4));
            }
            if v6.is_loopback() {
                return true;
            }
            let seg = v6.segments();
            !(v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xffc0) == 0xfe80
                || (seg[0] == 0x0100 && seg[1] == 0)
                || (seg[0] == 0x2001 && seg[1] == 0x0db8)
                || seg[0] == 0)
        }
    }
}

fn scope_allows(scope: Scope, ip: IpAddr) -> bool {
    match scope {
        Scope::LanOnly => is_lan_ip(ip),
        Scope::Playback => is_playback_ip(ip),
    }
}

fn scope_label(scope: Scope) -> &'static str {
    match scope {
        Scope::LanOnly => "局域网",
        Scope::Playback => "播放媒体",
    }
}

fn parse_url_for_scope(url: &str, scope: Scope) -> Result<reqwest::Url, CoreError> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|e| CoreError::invalid_argument(format!("DLNA URL 非法: {e}")))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(CoreError::unsupported(format!(
            "DLNA 仅允许 http/https，收到 {scheme}"
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(CoreError::invalid_argument("DLNA URL 不得包含用户凭据"));
    }
    if parsed.port() == Some(0) {
        return Err(CoreError::invalid_argument("DLNA URL 端口不得为 0"));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| CoreError::invalid_argument("DLNA URL 缺少有效主机"))?
        .trim_start_matches('[')
        .trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !scope_allows(scope, ip) {
            return Err(CoreError::invalid_argument(format!(
                "DLNA {} 目标地址被策略禁止: {ip}",
                scope_label(scope)
            )));
        }
    }
    Ok(parsed)
}

/// 同步校验 DMC 局域网 URL（IP 字面量立即判定；域名由专用 resolver 约束）。
#[cfg(test)]
fn validate_lan_url_sync(url: &str) -> Result<reqwest::Url, CoreError> {
    parse_url_for_scope(url, Scope::LanOnly)
}

/// 同步校验媒体透传 URL。
#[cfg(test)]
fn validate_media_url_sync(url: &str) -> Result<reqwest::Url, CoreError> {
    parse_url_for_scope(url, Scope::Playback)
}

/// 异步校验 URL：IP 字面量由同步校验覆盖；域名复用全局 lenient 解析基线，
/// 并要求全部解析结果都落在当前作用域允许范围内。
async fn validate_url_with_scope(url: &str, scope: Scope) -> Result<reqwest::Url, CoreError> {
    let parsed = parse_url_for_scope(url, scope)?;
    let host = parsed
        .host_str()
        .ok_or_else(|| CoreError::invalid_argument("DLNA URL 缺少有效主机"))?
        .trim_start_matches('[')
        .trim_end_matches(']');
    if host.parse::<IpAddr>().is_ok() {
        return Ok(parsed);
    }
    let port = parsed.port_or_known_default().unwrap_or(80);
    let ips = crate::security::ssrf::resolve_allowed_ips(host, port)
        .await
        .map_err(|e| {
            CoreError::network(format!(
                "DLNA {} 域名解析失败: {host} ({e})",
                scope_label(scope)
            ))
        })?;
    if ips.is_empty() {
        return Err(CoreError::network(format!(
            "DLNA {} 域名无解析结果: {host}",
            scope_label(scope)
        )));
    }
    if ips.iter().any(|ip| !scope_allows(scope, *ip)) {
        return Err(CoreError::invalid_argument(format!(
            "DLNA {} 目标解析到受限地址: {host}",
            scope_label(scope)
        )));
    }
    Ok(parsed)
}

/// 异步校验 DMC 局域网 URL：域名解析结果全部必须属于局域网地址。
pub(super) async fn validate_lan_url(url: &str) -> Result<reqwest::Url, CoreError> {
    validate_url_with_scope(url, Scope::LanOnly).await
}

/// 异步校验媒体透传 URL：域名解析结果全部必须是允许的播放目标。
pub(super) async fn validate_media_url(url: &str) -> Result<reqwest::Url, CoreError> {
    validate_url_with_scope(url, Scope::Playback).await
}

/// 专用 resolver：复用全局出站域名解析基线（含 fake-ip DoH 兜底），
/// 再按 DLNA 作用域过滤；若过滤后无可用地址则失败。
struct ScopedDnsResolver {
    scope: Scope,
}

impl Resolve for ScopedDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let scope = self.scope;
        let host = name
            .as_str()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        Box::pin(async move {
            if let Ok(ip) = host.parse::<IpAddr>() {
                if !scope_allows(scope, ip) {
                    return Err(Box::new(std::io::Error::other(format!(
                        "DLNA {} 目标地址被策略禁止: {ip}",
                        scope_label(scope)
                    )))
                        as Box<dyn std::error::Error + Send + Sync>);
                }
                let addrs: Addrs = Box::new(std::iter::once(SocketAddr::new(ip, 0)));
                return Ok(addrs);
            }
            let resolved = crate::security::ssrf::resolve_allowed_ips(&host, 0)
                .await
                .map_err(|e| {
                    Box::new(std::io::Error::other(format!(
                        "DLNA {} 域名解析失败: {host} ({e})",
                        scope_label(scope)
                    ))) as Box<dyn std::error::Error + Send + Sync>
                })?;
            let mut ips: Vec<SocketAddr> = Vec::new();
            for ip in resolved {
                if scope_allows(scope, ip) && !ips.iter().any(|s| s.ip() == ip) {
                    ips.push(SocketAddr::new(ip, 0));
                }
            }
            if ips.is_empty() {
                return Err(Box::new(std::io::Error::other(format!(
                    "DLNA {} 域名未解析到可用地址: {host}",
                    scope_label(scope)
                )))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(ips.into_iter()) as Addrs)
        })
    }
}

fn redirect_policy(scope: Scope) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error(std::io::Error::other("DLNA 重定向次数过多"));
        }
        if parse_url_for_scope(attempt.url().as_str(), scope).is_ok() {
            attempt.follow()
        } else {
            attempt.error(std::io::Error::other("DLNA 重定向目标被安全策略禁止"))
        }
    })
}

fn scoped_client_builder(scope: Scope) -> reqwest::ClientBuilder {
    crate::security::ssrf::outbound_client_builder_with_custom(
        redirect_policy(scope),
        Arc::new(ScopedDnsResolver { scope }),
    )
}

/// DMC 设备描述/SOAP 控制客户端（仅局域网）。
pub(super) fn lan_client() -> reqwest::Client {
    scoped_client_builder(Scope::LanOnly)
        .connect_timeout(Duration::from_secs(8))
        .build()
        .expect("DLNA 局域网 HTTP 客户端配置恒定有效")
}

/// 媒体直链/封面透传客户端（全局解析基线 + DLNA 播放作用域过滤）。
pub(super) fn media_client() -> reqwest::Client {
    scoped_client_builder(Scope::Playback)
        .connect_timeout(Duration::from_secs(10))
        .build()
        .expect("DLNA 媒体代理 HTTP 客户端配置恒定有效")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn lan_allows_private_and_autoip_only() {
        assert!(validate_lan_url_sync("http://192.168.1.5:49152/desc.xml").is_ok());
        assert!(validate_lan_url_sync("http://10.0.0.2/control").is_ok());
        assert!(validate_lan_url_sync("http://172.16.8.9:8080/x").is_ok());
        assert!(validate_lan_url_sync("http://169.254.10.20:9958/desc.xml").is_ok());
        assert!(validate_lan_url_sync("http://[fd00::1]:49152/desc.xml").is_ok());
        assert!(validate_lan_url_sync("http://[fe80::1]/desc.xml").is_ok());
    }

    #[test]
    fn lan_blocks_loopback_public_and_metadata() {
        for url in [
            "http://127.0.0.1:9958/desc.xml",
            "http://[::1]/desc.xml",
            "http://8.8.8.8/desc.xml",
            "http://169.254.169.254/latest/meta-data/",
            "http://169.254.170.2/v2/credentials",
            "http://100.100.100.200/latest/meta-data/",
            "http://[fd00:ec2::254]/latest/meta-data/",
            "http://[::ffff:169.254.169.254]/latest/meta-data/",
            "http://0.0.0.0/desc.xml",
            "http://224.0.0.1/desc.xml",
            "http://user:pass@192.168.1.5/desc.xml",
            "ftp://192.168.1.5/x",
            "http://192.168.1.5:0/x",
        ] {
            assert!(validate_lan_url_sync(url).is_err(), "应拒绝 {url}");
        }
    }

    #[test]
    fn media_allows_public_private_and_loopback_but_blocks_metadata() {
        for url in [
            "https://cdn.example.com/a.mp3",
            "http://192.168.1.20:5005/music/a.flac",
            "http://127.0.0.1:18080/proxy/a.mp3",
            "http://[::1]:18080/a.mp3",
        ] {
            assert!(validate_media_url_sync(url).is_ok(), "应允许 {url}");
        }
        for url in [
            "http://169.254.169.254/latest/meta-data/",
            "http://169.254.10.20/a.mp3",
            "http://100.100.100.200/a.mp3",
            "http://[fd00:ec2::254]/a.mp3",
            "http://[64:ff9b::169.254.169.254]/a.mp3",
            "http://0.0.0.0/a.mp3",
            "http://240.0.0.1/a.mp3",
            "http://255.255.255.255/a.mp3",
            "http://239.1.1.1/a.mp3",
            "http://user:pass@cdn.example.com/a.mp3",
            "ftp://cdn.example.com/a.mp3",
            "http://cdn.example.com:0/a.mp3",
        ] {
            assert!(validate_media_url_sync(url).is_err(), "应拒绝 {url}");
        }
    }

    #[tokio::test]
    async fn async_validation_applies_scope_to_literals_and_domains() {
        assert!(validate_lan_url("http://192.168.1.5:49152/desc.xml")
            .await
            .is_ok());
        assert!(validate_lan_url("http://127.0.0.1:9958/desc.xml")
            .await
            .is_err());
        assert!(validate_lan_url("http://localhost:9958/desc.xml")
            .await
            .is_err());
        assert!(validate_lan_url("https://example.com/desc.xml")
            .await
            .is_err());
        assert!(validate_media_url("http://192.168.1.20:5005/a.flac")
            .await
            .is_ok());
        assert!(validate_media_url("http://127.0.0.1:18080/a.mp3")
            .await
            .is_ok());
        assert!(
            validate_media_url("http://169.254.169.254/latest/meta-data/")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn media_client_blocks_redirect_to_metadata() {
        let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
            Ok(l) => l,
            Err(_) => return,
        };
        let addr = listener.local_addr().expect("local addr");
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(
                        b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            }
        });
        let resp = media_client()
            .get(format!("http://{addr}/redirect"))
            .send()
            .await;
        assert!(resp.is_err(), "重定向到云元数据必须被客户端策略拦截");
    }

    #[test]
    fn clients_build_with_hardened_policies() {
        let _ = lan_client();
        let _ = media_client();
    }
}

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
        validate_url_ip_literal_allow_loopback("http://169.254.169.254/latest/meta-data").is_err()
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

use super::*;

#[test]
fn header_lookup_is_case_insensitive() {
    let msg = "HTTP/1.1 200 OK\r\nLOCATION: http://1.2.3.4/desc.xml\r\nusn: uuid:x\r\n\r\n";
    assert_eq!(
        header_value(msg, "location").as_deref(),
        Some("http://1.2.3.4/desc.xml")
    );
    assert_eq!(header_value(msg, "USN").as_deref(), Some("uuid:x"));
    assert_eq!(header_value(msg, "NT"), None);
}

#[test]
fn alive_messages_cover_required_types() {
    let msgs = alive_messages("udn-1", "http://1.2.3.4:9958/dlna/desc.xml");
    assert_eq!(msgs.len(), 5);
    assert!(msgs[0].contains("NTS: ssdp:alive"));
    assert!(msgs.iter().all(|m| m.contains("udn-1")));
}

/// 回归：DMR 必须加入 SSDP 组播组，否则收不到控制点的 M-SEARCH，无法被主动发现。
/// 环境不支持（1900 被独占 / 无组播）时跳过，避免 CI 误报。
#[tokio::test]
async fn advertiser_answers_msearch_after_join() {
    // 环境探测：先用「发送 socket + 加入组播组的接收 socket」这一对验证
    // 本机组播回环可用（IP_MULTICAST_LOOP 默认开启，同机加入组播组的
    // socket 应收到对方发出的组播包）。Windows 防火墙/容器/无组播回环
    // 等环境下收不到，跳过测试避免误报；CI/Linux 正常时仍全量断言。
    let iface = lan_ipv4();
    // 接收 socket：先绑 127.0.0.1:0 拿一个空闲端口，再用 socket2 以
    // 0.0.0.0:port 重绑并加入 SSDP 组播组（bind_multicast_socket 固定
    // 绑 1900，会与被测 DMR 抢端口，故探测对独立建 socket）。
    let rx_port = match std::net::UdpSocket::bind("127.0.0.1:0") {
        Ok(s) => match s.local_addr() {
            Ok(a) => a.port(),
            Err(_) => return,
        },
        Err(_) => return,
    };
    let rx = (|| -> std::io::Result<std::net::UdpSocket> {
        let s = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        )?;
        s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, rx_port)).into())?;
        match iface {
            Some(ip) => {
                // 与 join 同一网卡发组播，避免默认路由指向虚拟网卡时
                // M-SEARCH 从别的接口出去、DMR 收不到
                let _ = s.set_multicast_if_v4(&ip);
                s.join_multicast_v4(&SSDP_MULTICAST_V4, &ip)?
            }
            None => s.join_multicast_v4(&SSDP_MULTICAST_V4, &Ipv4Addr::UNSPECIFIED)?,
        }
        s.set_read_timeout(Some(Duration::from_millis(500)))?;
        Ok(s.into())
    })();
    let rx = match rx {
        Ok(s) => s,
        Err(_) => return, // 组播 bind/join 失败：环境不支持，跳过
    };
    let tx = (|| -> std::io::Result<std::net::UdpSocket> {
        let s = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        )?;
        s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)).into())?;
        if let Some(ip) = iface {
            let _ = s.set_multicast_if_v4(&ip);
        }
        Ok(s.into())
    })();
    let tx = match tx {
        Ok(s) => s,
        Err(_) => return,
    };
    let group_rx: SocketAddr = SocketAddrV4::new(SSDP_MULTICAST_V4, rx_port).into();
    tx.send_to(b"SSDP-LOOPBACK-PROBE", group_rx).ok();
    let mut probe_buf = [0u8; 64];
    let mut loopback_ok = false;
    let probe_deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < probe_deadline {
        match rx.recv_from(&mut probe_buf) {
            Ok((n, _)) => {
                if &probe_buf[..n] == b"SSDP-LOOPBACK-PROBE" {
                    loopback_ok = true;
                    break;
                }
            }
            Err(_) => break, // 读超时：组播回环不可用
        }
    }
    if !loopback_ok {
        log::warn!(
            "skip advertiser_answers_msearch_after_join: 本机组播回环不可用（防火墙/无组播环境）"
        );
        return;
    }
    let group_rx: SocketAddr = SocketAddrV4::new(SSDP_MULTICAST_V4, rx_port).into();
    tx.send_to(b"SSDP-LOOPBACK-PROBE", group_rx).ok();
    let mut probe_buf = [0u8; 64];
    let mut loopback_ok = false;
    let probe_deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < probe_deadline {
        match rx.recv_from(&mut probe_buf) {
            Ok((n, _)) => {
                if &probe_buf[..n] == b"SSDP-LOOPBACK-PROBE" {
                    loopback_ok = true;
                    break;
                }
            }
            Err(_) => break, // 读超时：组播回环不可用
        }
    }
    if !loopback_ok {
        log::warn!(
            "skip advertiser_answers_msearch_after_join: 本机组播回环不可用（防火墙/无组播环境）"
        );
        return;
    }

    let adv = match SsdpAdvertiser::start(AdvertiseConfig {
        udn: "test-udn-1234".into(),
        location: "http://127.0.0.1:9958/dlna/desc.xml".into(),
    })
    .await
    {
        Ok(a) => a,
        Err(_) => return,
    };

    let target: SocketAddr = SocketAddrV4::new(SSDP_MULTICAST_V4, SSDP_PORT).into();
    let msg = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: ssdp:all\r\n\r\n";
    rx.send_to(msg.as_bytes(), target).unwrap();

    let mut buf = vec![0u8; 2048];
    let mut got = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        match rx.recv_from(&mut buf) {
            Ok((n, _)) => {
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                if text.starts_with("HTTP/1.1 200") && text.contains("test-udn-1234") {
                    got = true;
                    break;
                }
            }
            Err(_) => continue, // 超时继续等（应答带 0~500ms 抖动）
        }
    }
    adv.stop();
    assert!(got, "DMR 未应答 M-SEARCH（组播加入可能失败）");
}

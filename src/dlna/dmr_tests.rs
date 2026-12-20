use super::*;

fn shared() -> Arc<DmrShared> {
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    Arc::new(DmrShared::new(tx))
}

fn headers_with_action(action: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        "soapaction",
        format!("\"{AVT_SERVICE}#{action}\"").parse().unwrap(),
    );
    h
}

#[tokio::test]
async fn set_uri_emits_load_command() {
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let s = Arc::new(DmrShared::new(tx));
    s.enabled.store(1, Ordering::SeqCst);
    let body = r#"<u:SetAVTransportURI xmlns:u="x"><InstanceID>0</InstanceID><CurrentURI>http://1.2.3.4/a.mp3</CurrentURI><CurrentURIMetaData>&lt;DIDL-Lite&gt;&lt;dc:title&gt;歌&lt;/dc:title&gt;&lt;/DIDL-Lite&gt;</CurrentURIMetaData></u:SetAVTransportURI>"#;
    let resp = handle_control(&s, "avt", &headers_with_action("SetAVTransportURI"), body).await;
    assert_eq!(resp.status(), StatusCode::OK);
    match rx.recv().await.unwrap() {
        DmrCommand::LoadUri { uri, title, .. } => {
            assert_eq!(uri, "http://1.2.3.4/a.mp3");
            assert_eq!(title, "歌");
        }
        _ => panic!("expected LoadUri"),
    }
}

#[tokio::test]
async fn disabled_renderer_faults() {
    let s = shared();
    let resp = handle_control(
        &s,
        "avt",
        &headers_with_action("Play"),
        "<u:Play xmlns:u=\"x\"></u:Play>",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn unknown_action_faults() {
    let s = shared();
    s.enabled.store(1, Ordering::SeqCst);
    let resp = handle_control(
        &s,
        "avt",
        &headers_with_action("Next"),
        "<u:Next xmlns:u=\"x\"></u:Next>",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[test]
fn scpd_templates_exist() {
    assert!(scpd("avt").unwrap().contains("SetAVTransportURI"));
    assert!(scpd("rcs").unwrap().contains("SetVolume"));
    assert!(scpd("cm").unwrap().contains("GetProtocolInfo"));
    assert!(scpd("bad").is_none());
}

#[test]
fn device_desc_contains_services() {
    let d = device_description("udn-9", "测试设备", 9958);
    assert!(d.contains("uuid:udn-9"));
    assert!(d.contains("测试设备"));
    assert!(d.contains("/dlna/scpd/avt.xml"));
}

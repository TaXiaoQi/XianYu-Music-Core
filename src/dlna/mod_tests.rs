use super::*;

/// 回归：ensure_httpd 返回后监听必须仍存活。曾经 HttpServer（持有优雅停机
/// Sender）在 ensure_httpd 末尾被 drop，graceful shutdown 立即触发，监听
/// 秒死，渲染器与投放媒体伺服整体不可用（DOA bug）。
#[tokio::test]
async fn ensure_httpd_keeps_listener_alive() {
    let core = DlnaCore::shared();
    let port = core.ensure_httpd().await.expect("httpd should bind");
    // 给潜在的错误 shutdown 路径留出跑完的时间窗
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let resp = reqwest::get(format!("http://127.0.0.1:{port}/dlna/desc.xml"))
        .await
        .expect("listener must still be alive after ensure_httpd returns");
    assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND);
}

#[test]
fn didl_contains_metadata() {
    let d = build_didl(
        "http://1.2.3.4/media/t",
        Some("http://1.2.3.4/media/cover/t"),
        Some("http://1.2.3.4/media/lyric/t"),
        "歌名<A>",
        "歌手",
        "专辑",
        "0:03:21",
    );
    assert!(d.contains("object.item.audioItem.musicTrack"));
    assert!(d.contains("歌名&lt;A&gt;"));
    assert!(d.contains("duration=\"0:03:21\""));
    assert!(d.contains("albumArtURI"));
    assert!(d.contains("<xianyu:lyric>http://1.2.3.4/media/lyric/t</xianyu:lyric>"));
}

#[test]
fn didl_without_cover() {
    let d = build_didl("http://x", None, None, "t", "a", "b", "0:00:30");
    assert!(!d.contains("albumArtURI"));
    assert!(!d.contains("xianyu:lyric>http"));
}

#[test]
fn didl_lyric_escaped() {
    let d = build_didl(
        "http://x",
        None,
        Some("http://x/media/lyric/a<b>&c"),
        "t",
        "a",
        "b",
        "0:00:30",
    );
    assert!(d.contains("http://x/media/lyric/a&lt;b&gt;&amp;c"));
}

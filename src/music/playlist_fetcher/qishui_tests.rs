use super::*;

const API_FIXTURE: &str = include_str!("../fixtures/playlist/qishui_api.json");
const WEB_FIXTURE: &str = include_str!("../fixtures/playlist/qishui_web.html");

#[test]
fn test_extract_router_data() {
    let data = extract_router_data(WEB_FIXTURE).expect("应能提取 _ROUTER_DATA");
    let page = &data["loaderData"]["playlist_page"];
    assert_eq!(page["playlistInfo"]["title"], "网页歌单");
    assert_eq!(page["playlistInfo"]["id"], "1234567890");
    assert_eq!(page["playlistInfo"]["owner"]["nickname"], "网页作者");
    let medias = page["medias"].as_array().expect("medias 应为数组");
    assert_eq!(medias.len(), 1);
    assert_eq!(medias[0]["id"], 9001);
    assert_eq!(medias[0]["name"], "网页歌曲");
}

#[test]
fn test_extract_router_data_missing_marker() {
    assert!(extract_router_data("<html><body>没有标记</body></html>").is_none());
    assert!(extract_router_data("").is_none());
}

#[test]
fn test_format_track_music() {
    let page: Value = serde_json::from_str(API_FIXTURE).unwrap();
    let song = format_track(&page["media_resources"][0]).expect("音乐条目应可格式化");
    assert_eq!(song.id, "7001");
    assert_eq!(song.title, "晴天");
    assert_eq!(song.artist, "周杰伦");
    assert_eq!(song.album, "叶惠美");
    assert_eq!(song.platform, "汽水音乐");
    assert_eq!(song.platform_id, "7001");
    assert_eq!(song.plugin_id, "qishui");
    // 封面优先取 album.url_cover（uri + template_prefix）
    assert_eq!(
        song.cover_url,
        "https://p3-luna.douyinpic.com/img/album/yeuimei~tpl960-resize:960:960.png"
    );
    // 269000ms → 269s → 回填毫秒 269000
    assert_eq!(song.duration, 269000);

    let rd = &song.raw_data;
    assert_eq!(rd["songmid"], "7001");
    assert_eq!(rd["source"], "qishui");
    assert_eq!(rd["name"], "晴天");
    assert_eq!(rd["singer"], "周杰伦");
    assert_eq!(rd["albumId"], "alb_1");
    assert_eq!(rd["fee"], 0);
    assert_eq!(rd["is_video"], Value::Null);
    assert_eq!(rd["videoId"], Value::Null);
    assert_eq!(rd["vid"], "");
    assert_eq!(rd["duration"], 269);
    assert_eq!(rd["singerList"][0]["id"], "101");
    assert_eq!(rd["singerList"][0]["name"], "周杰伦");
    assert_eq!(rd["singerList"][0]["avatar"], "https://example.com/jay.png");
    // 第二位歌手：nickname 兜底 name，url_avatar 拼 100:100 尺寸
    assert_eq!(rd["singerList"][1]["name"], "合作歌手");
    assert_eq!(
        rd["singerList"][1]["avatar"],
        "https://p3-luna.douyinpic.com/img/feat/ava~tpl100-resize:100:100.png"
    );
    // 音质映射 + 同键首个保留 + 未知音质跳过 + spatial → atmos
    assert_eq!(rd["qualities"]["128k"]["bitrate"], 128000);
    assert_eq!(rd["qualities"]["128k"]["size"], 4300000);
    assert_eq!(rd["qualities"]["320k"]["bitrate"], 320000);
    assert_eq!(rd["qualities"]["atmos"]["bitrate"], 324000);
    assert_eq!(rd["qualities"]["atmos"]["qishuiQuality"], "spatial");
    assert!(rd["qualities"].get("hires").is_none());
}

#[test]
fn test_format_track_video() {
    let page: Value = serde_json::from_str(API_FIXTURE).unwrap();
    let song = format_track(&page["media_resources"][1]).expect("视频条目应可格式化");
    assert_eq!(song.id, "8002");
    assert_eq!(song.title, "某个视频");
    // artists 为空 → 回退 author_info
    assert_eq!(song.artist, "视频作者");
    assert_eq!(song.album, "");
    assert_eq!(song.cover_url, "https://example.com/frame.jpg");
    assert_eq!(song.duration, 45000);

    let rd = &song.raw_data;
    assert_eq!(rd["is_video"], true);
    assert_eq!(rd["videoId"], "v_999");
    assert_eq!(rd["vid"], "v_999");
    assert_eq!(rd["singerList"][0]["id"], "202");
    assert_eq!(rd["singerList"][0]["name"], "视频作者");
}

#[test]
fn test_format_track_empty_id() {
    let raw = json!({ "name": "无 ID 条目" });
    assert!(format_track(&raw).is_none());
}

#[test]
fn test_qualities_from_bit_rates() {
    let bit_rates = json!([
        { "quality": "lossless", "size": 30000000 },
        { "quality": "medium", "br": "128000" },
        { "quality": "spatial", "br": 500000, "size": 1 },
        { "quality": "spatial", "br": 600000, "size": 2 },
        { "quality": "hi_res", "br": 2304000 },
        { "quality": "mystery", "br": 123456 }
    ]);
    let q = qualities_from_bit_rates(Some(&bit_rates));
    // br 非数字 → 回退码率（键为 QUALITY_TO_BAKA 映射名）
    assert_eq!(q["flac"]["bitrate"], 1411000);
    assert_eq!(q["128k"]["bitrate"], 128000);
    assert_eq!(q["hires"]["bitrate"], 2304000);
    // spatial 取首个映射为 atmos
    assert_eq!(q["atmos"]["bitrate"], 500000);
    assert_eq!(q["atmos"]["qishuiQuality"], "spatial");
    // 未映射音质跳过
    assert!(q.get("mystery").is_none());
}

#[test]
fn test_build_image_url_from_cover() {
    // 字符串原样返回
    assert_eq!(
        build_image_url_from_cover(Some(&json!("https://a.com/x.png")), DEFAULT_COVER_SIZE),
        "https://a.com/x.png"
    );
    // null / 缺失 → ""
    assert_eq!(
        build_image_url_from_cover(Some(&Value::Null), DEFAULT_COVER_SIZE),
        ""
    );
    assert_eq!(build_image_url_from_cover(None, DEFAULT_COVER_SIZE), "");
    // 非字符串非对象（数字）→ ""
    assert_eq!(
        build_image_url_from_cover(Some(&json!(123)), DEFAULT_COVER_SIZE),
        ""
    );
    // uri + template_prefix
    assert_eq!(
        build_image_url_from_cover(
            Some(&json!({ "uri": "abc", "template_prefix": "tpl" })),
            DEFAULT_COVER_SIZE
        ),
        "https://p3-luna.douyinpic.com/img/abc~tpl-resize:960:960.png"
    );
    // 自定义尺寸
    assert_eq!(
        build_image_url_from_cover(
            Some(&json!({ "uri": "abc", "template_prefix": "tpl" })),
            "100:100"
        ),
        "https://p3-luna.douyinpic.com/img/abc~tpl-resize:100:100.png"
    );
    // urls 数组：uri 为空 → 取 urls[0]
    assert_eq!(
        build_image_url_from_cover(
            Some(&json!({ "urls": ["https://u/1", "https://u/2"] })),
            DEFAULT_COVER_SIZE
        ),
        "https://u/1"
    );
    // urls[0] 包含 uri → 取 urls[0]
    assert_eq!(
        build_image_url_from_cover(
            Some(&json!({ "uri": "u/1", "urls": ["https://x/u/1?k=1"] })),
            DEFAULT_COVER_SIZE
        ),
        "https://x/u/1?k=1"
    );
    // urls[0] 不含 uri → 拼接
    assert_eq!(
        build_image_url_from_cover(
            Some(&json!({ "uri": "img/9", "urls": ["https://p/"] })),
            DEFAULT_COVER_SIZE
        ),
        "https://p/img/9"
    );
    // template_prefix 为空 → 走 urls 分支；urls[0] 不含 uri 时追加 uri
    assert_eq!(
        build_image_url_from_cover(
            Some(&json!({ "uri": "z", "template_prefix": "", "urls": ["https://u/3"] })),
            DEFAULT_COVER_SIZE
        ),
        "https://u/3z"
    );
}

#[test]
fn test_parse_playlist_item() {
    let page: Value = serde_json::from_str(API_FIXTURE).unwrap();
    let sheet = parse_playlist_item(page.get("playlist"));
    assert_eq!(sheet.title, "测试歌单");
    assert_eq!(sheet.artist, "作者");
    assert_eq!(
        sheet.artwork,
        "https://p3-luna.douyinpic.com/img/abc~tpl-resize:960:960.png"
    );
    assert_eq!(sheet.works_num, 2);

    // raw 缺失 → 全空
    let empty = parse_playlist_item(None);
    assert_eq!(empty.title, "");
    assert_eq!(empty.artist, "");
    assert_eq!(empty.artwork, "");
    assert_eq!(empty.description, "");
    assert_eq!(empty.works_num, 0);
}

#[test]
fn test_extract_id_from_url() {
    assert_eq!(
        extract_id_from_url("https://qishui.douyin.com/playlist/7345678901234"),
        Some("7345678901234".to_string())
    );
    assert_eq!(
        extract_id_from_url("https://x.com/a?playlist_id=11122233344455"),
        Some("11122233344455".to_string())
    );
    assert_eq!(
        extract_id_from_url("https://x.com/a?ugc_video_id=9998887776665"),
        Some("9998887776665".to_string())
    );
    assert_eq!(
        extract_id_from_url("https://x.com/a?id=42"),
        Some("42".to_string())
    );
    assert_eq!(extract_id_from_url("https://x.com/nothing"), None);
}

#[test]
fn test_normalize_duration_seconds() {
    assert_eq!(normalize_duration_seconds(Some(&json!(1000))), Some(1000));
    assert_eq!(normalize_duration_seconds(Some(&json!(20000))), Some(20));
    assert_eq!(normalize_duration_seconds(Some(&json!(269000))), Some(269));
    assert_eq!(normalize_duration_seconds(Some(&json!(0))), None);
    assert_eq!(normalize_duration_seconds(Some(&json!(-5))), None);
    assert_eq!(normalize_duration_seconds(Some(&Value::Null)), None);
    assert_eq!(normalize_duration_seconds(Some(&json!("300"))), None);
    assert_eq!(normalize_duration_seconds(None), None);
}

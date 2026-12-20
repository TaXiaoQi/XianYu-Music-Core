use super::*;

#[test]
fn payload_serializes_camel_case() {
    let payload = CloudTrackMetaPayload {
        cloud_path: "cloud://a/_/x".into(),
        url: "https://example.com/f.mp3".into(),
        lyrics_raw: Some("[00:00.00]hi".into()),
        cover_path: Some("/data/covers/x.jpg".into()),
        duration_secs: Some(238),
    };
    let j = serde_json::to_value(&payload).unwrap();
    assert!(j.get("cloudPath").is_some());
    assert!(j.get("lyricsRaw").is_some());
    assert!(j.get("coverPath").is_some());
    assert!(j.get("durationSecs").is_some());
}

#[test]
fn headers_json_parse() {
    assert!(parse_headers_json("").unwrap().is_none());
    let m = parse_headers_json(r#"{"User-Agent":"ua1","Referer":"r1"}"#)
        .unwrap()
        .unwrap();
    assert_eq!(m.get("User-Agent").map(String::as_str), Some("ua1"));
    assert!(parse_headers_json("[]").is_err());
}

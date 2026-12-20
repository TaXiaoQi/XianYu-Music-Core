use super::*;

#[test]
fn test_qs_quality_type() {
    assert_eq!(qs_quality_type("medium"), Some("128k"));
    assert_eq!(qs_quality_type("highest"), Some("320k"));
    assert_eq!(qs_quality_type("lossless"), Some("flac"));
    assert_eq!(qs_quality_type("spatial"), Some("spatial"));
    assert_eq!(qs_quality_type("hi_res"), Some("hires"));
    assert_eq!(qs_quality_type("higher"), None);
}

#[test]
fn test_qs_item_from_track() {
    let raw = serde_json::json!({
        "id": "7157130433749059585",
        "name": "晴天",
        "duration": 238098,
        "artists": [{"name": "周杰伦"}],
        "album": {"id": "7157130433149274113", "name": "叶惠美", "url_cover": {
            "uri": "tos-cn-v-2774c002/abc",
            "urls": ["https://p3-luna.douyinpic.com/img/"],
            "template_prefix": "tplv-b829550vbb"
        }},
        "bit_rates": [
            {"br": 66135, "size": 1968355, "quality": "medium"},
            {"br": 132203, "size": 3934689, "quality": "higher"},
            {"br": 260239, "size": 7745354, "quality": "highest"},
            {"br": 971164, "size": 28904158, "quality": "lossless"},
            {"br": 324229, "size": 9650744, "quality": "spatial"},
            {"br": 283951, "size": 8451542, "quality": "hi_res"}
        ]
    });
    let it = qs_item_from_track(&raw).unwrap();
    assert_eq!(it.songmid, "7157130433749059585");
    assert_eq!(it.name, "晴天");
    assert_eq!(it.singer, "周杰伦");
    assert_eq!(it.album_name, "叶惠美");
    assert_eq!(it.source, "qs");
    assert_eq!(it.interval, "03:58");
    let types: Vec<&str> = it.types.iter().map(|t| t.quality_type.as_str()).collect();
    // higher(192k) 无 LX 对应被跳过，其余保持上游顺序
    assert_eq!(types, vec!["128k", "320k", "flac", "spatial", "hires"]);
    assert!(it.img.is_some());
}

#[test]
fn test_qs_item_from_track_skips_empty_id() {
    let raw = serde_json::json!({"id": "", "name": "x"});
    assert!(qs_item_from_track(&raw).is_none());
}

// ===== spade PlayAuth → CEK =====

/// 测试专用：由期望明文逆推 spade 内层（decode 的逆运算，选 x=(t+c) mod 255）
#[cfg(test)]
fn spade_encode_for_test(payload: &[u8]) -> Vec<u8> {
    let mut inner = vec![0u8; payload.len()];
    for i in 0..payload.len() {
        let c = (i as u32).count_ones() as i32 + 21;
        let buff_i = match i {
            0 => 0xfa,
            1 => 0x55,
            _ => inner[i - 2],
        };
        let x = ((payload[i] as i32 + c) % 255) as u8;
        inner[i] = x ^ buff_i;
    }
    inner
}

/// 构造合法 playAuth：bin = [b0] ++ spade(inner) ++ padding，其中
/// b0^inner[0]^inner[1] = 48+padding，inner 解码后 = [skip_char] ++ key_hex ++ [冗余]
#[cfg(test)]
fn make_play_auth(key_hex: &str, skip_char: u8, padding: usize) -> String {
    use base64::Engine;
    let mut payload = vec![skip_char];
    payload.extend_from_slice(key_hex.as_bytes());
    payload.push(b'0');
    let inner = spade_encode_for_test(&payload);
    let b0 = ((48 + padding) as u8) ^ inner[0] ^ inner[1];
    let mut bin = vec![b0];
    bin.extend_from_slice(&inner);
    bin.extend(std::iter::repeat(0xAAu8).take(padding));
    base64::engine::general_purpose::STANDARD.encode(bin)
}

#[test]
fn test_spade_roundtrip() {
    let key = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
    let auth = make_play_auth(key, b'0', 0);
    // endIndex 公式会带上 payload 末尾 1 字节冗余（真实 playAuth 同构）
    assert_eq!(qs_play_auth_to_cek(&auth).unwrap(), format!("{}0", key));
}

#[test]
fn test_spade_roundtrip_with_padding() {
    let key = "0123456789abcdef0123456789abcdef";
    let auth = make_play_auth(key, b'0', 5);
    assert_eq!(qs_play_auth_to_cek(&auth).unwrap(), format!("{}0", key));
}

#[test]
fn test_spade_fixed_vector() {
    // 用 ly-music-source decrypt.js extractKeyFromPlayAuth 实际运行生成的固定向量
    assert_eq!(
        qs_play_auth_to_cek("rb8i+FuwIfpdsCH8X7EX/l2wFOBfmBPiXZgT5EOZEuZBoAY=").unwrap(),
        "a1b2c3d4e5f60718293a4b5c6d7e8f900"
    );
    assert_eq!(
        qs_play_auth_to_cek("mb8T+FqxEf1fsBDgaZkS5WyZK9Fhmy3WYpgyyUizNM5Lsgyqqqqqqg==").unwrap(),
        "0123456789abcdef0123456789abcdef0"
    );
}

#[test]
fn test_spade_invalid() {
    assert!(qs_play_auth_to_cek("").is_err());
    assert!(qs_play_auth_to_cek("!!!").is_err());
    assert!(qs_play_auth_to_cek(&base64_encode_raw(&[0x00, 0x01])).is_err());
}

fn base64_encode_raw(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(data)
}

// ===== 品质选择 =====

fn entry(quality: &str, size: u64, auth: &str) -> QsPlayEntry {
    QsPlayEntry {
        url: format!("https://stream/{}", quality),
        quality: quality.into(),
        bitrate: 0,
        size,
        play_auth: auth.into(),
    }
}

#[test]
fn test_pick_exact_match() {
    let list = vec![
        entry("medium", 100, ""),
        entry("lossless", 400, "AUTH"),
        entry("highest", 200, ""),
    ];
    let p = qs_pick_play_info(&list, "flac").unwrap();
    assert_eq!(p.quality, "flac");
    assert_eq!(p.play_auth, "AUTH");
}

#[test]
fn test_pick_lower_fallback() {
    // 请求 flac 无 lossless → spatial(90)/highest(90) 并列取大 size
    let list = vec![
        entry("medium", 100, ""),
        entry("spatial", 300, "SPATIAL"),
        entry("highest", 350, "HIGHEST"),
    ];
    let p = qs_pick_play_info(&list, "flac").unwrap();
    assert_eq!(p.quality, "320k");
    assert_eq!(p.play_auth, "HIGHEST");
}

#[test]
fn test_pick_all_above_takes_lowest() {
    let list = vec![entry("hi_res", 500, "HIRES"), entry("lossless", 400, "LL")];
    let p = qs_pick_play_info(&list, "128k").unwrap();
    assert_eq!(p.quality, "flac");
    assert_eq!(p.play_auth, "LL");
}

#[test]
fn test_pick_empty() {
    assert!(qs_pick_play_info(&[], "320k").is_none());
}

// ===== track_v2 响应解析 =====

#[test]
fn test_extract_play_list_from_video_model_string() {
    let vm = serde_json::json!({
        "video_list": [
            {
                "main_url": "https://s/hi",
                "video_meta": {"quality": "hi_res", "bitrate": 283951, "size": 8451542},
                "encrypt_info": {"spade_a": "SPADE_A"}
            },
            {"main_url": "https://s/med", "video_meta": {"quality": "medium"}},
            {"main_url": "", "video_meta": {"quality": "higher"}}
        ]
    });
    let payload = serde_json::json!({ "track_player": { "video_model": vm.to_string() } });
    let list = qs_extract_play_list(&payload);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].url, "https://s/hi");
    assert_eq!(list[0].quality, "hi_res");
    assert_eq!(list[0].play_auth, "SPADE_A");
    assert_eq!(list[1].bitrate, 0);
}

#[test]
fn test_extract_play_list_pascal_case_and_object() {
    let payload = serde_json::json!({
        "trackPlayer": {
            "videoModel": {
                "VideoList": [
                    {
                        "MainPlayUrl": "https://s/pascal",
                        "VideoMeta": {"Quality": "lossless", "Size": 123},
                        "EncryptInfo": {"PlayAuth": "PA"}
                    }
                ]
            }
        }
    });
    let list = qs_extract_play_list(&payload);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].url, "https://s/pascal");
    assert_eq!(list[0].quality, "lossless");
    assert_eq!(list[0].play_auth, "PA");
    // 请求 hires 无精确档 → 选 rank≤100 的最高档 lossless，品质报实际档位
    let p = qs_pick_play_info(&list, "hires").unwrap();
    assert_eq!(p.quality, "flac");
}

#[test]
fn test_normalize_backup_url() {
    let list = qs_extract_play_list(&serde_json::json!({
        "track_player": { "video_model": serde_json::json!({
            "video_list": [{ "backup_url": "https://s/bk", "video_meta": {"quality": "medium"} }]
        }).to_string() }
    }));
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].url, "https://s/bk");
}

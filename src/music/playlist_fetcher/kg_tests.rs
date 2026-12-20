use super::*;

const KG_V9_HTML: &str = include_str!("../fixtures/playlist/kg_v9.html");
const KG_GATEWAY_JSON: &str = include_str!("../fixtures/playlist/kg_gateway.json");

/// v9 fixture 中提取的 global.data 数组
fn v9_list() -> Vec<Value> {
    let caps = kg_global_data_re()
        .captures(KG_V9_HTML)
        .expect("global.data 应可提取");
    let list_json = caps.get(1).unwrap().as_str();
    serde_json::from_str(list_json).expect("global.data 应为合法 JSON 数组")
}

/// gateway fixture 中的指定歌曲条目
fn gateway_song(index: usize) -> Value {
    let body: Value = serde_json::from_str(KG_GATEWAY_JSON).unwrap();
    body.pointer("/data/songs")
        .and_then(|v| v.get(index))
        .cloned()
        .expect("songs 条目应存在")
}

fn raw_str(song: &PlaylistSong, key: &str) -> String {
    song.raw_data
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

// ---------- v9 页面提取 ----------

#[test]
fn v9_data_and_info_regex_extraction() {
    let list = v9_list();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["hash"], json!("HASHAAA000111"));

    let caps = kg_list_info_re()
        .captures(KG_V9_HTML)
        .expect("global info 应可提取");
    assert_eq!(caps.get(1).unwrap().as_str(), "测试歌单");
    assert_eq!(caps.get(2).unwrap().as_str(), "https://img.kugou.com/p.jpg");
}

// ---------- parse_kg_song ----------

#[test]
fn parse_kg_song_prefers_audio_id_and_maps_fields() {
    let song = parse_kg_song(&v9_list()[0]).expect("应解析成功");
    assert_eq!(song.id, "100001");
    assert_eq!(song.platform_id, "100001");
    assert_eq!(song.title, "歌曲一");
    assert_eq!(song.artist, "歌手甲");
    assert_eq!(song.album, "专辑一");
    assert_eq!(song.cover_url, "");
    assert_eq!(song.platform, "酷狗");
    assert_eq!(song.plugin_id, "kg");
    // duration 为毫秒
    assert_eq!(song.duration, 245000);
    // rawData 键集合
    let keys: Vec<String> = song.raw_data.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        vec!["hash", "interval", "name", "singer", "songmid", "source"]
    );
    assert_eq!(raw_str(&song, "songmid"), "100001");
    assert_eq!(raw_str(&song, "hash"), "HASHAAA000111");
    assert_eq!(raw_str(&song, "name"), "歌曲一");
    assert_eq!(raw_str(&song, "singer"), "歌手甲");
    assert_eq!(raw_str(&song, "source"), "kg");
    assert_eq!(raw_str(&song, "interval"), "04:05");
}

#[test]
fn parse_kg_song_falls_back_to_hash_and_decodes_entities() {
    let song = parse_kg_song(&v9_list()[1]).expect("应解析成功");
    // audio_id 为空串 → songId 回落到 hash
    assert_eq!(song.id, "HASHBBB000222");
    assert_eq!(raw_str(&song, "songmid"), "HASHBBB000222");
    // singername HTML 实体解码
    assert_eq!(song.artist, "歌手乙 & 歌手丙");
    assert_eq!(song.album, "");
    assert_eq!(song.duration, 180000);
    assert_eq!(raw_str(&song, "interval"), "03:00");
}

#[test]
fn parse_kg_song_without_hash_omits_hash_key() {
    let item = json!({"hash": "", "audio_id": 100002, "songname": "纯AudioId"});
    let song = parse_kg_song(&item).expect("应解析成功");
    assert_eq!(song.id, "100002");
    assert!(song.raw_data.get("hash").is_none());
    let keys: Vec<String> = song.raw_data.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        vec!["interval", "name", "singer", "songmid", "source"]
    );
    assert_eq!(raw_str(&song, "songmid"), "100002");
}

#[test]
fn parse_kg_song_rejects_empty_identifiers() {
    assert!(parse_kg_song(&json!({"hash": "", "audio_id": null})).is_none());
    assert!(parse_kg_song(&json!({})).is_none());
}

// ---------- parse_gateway_song ----------

#[test]
fn parse_gateway_song_splits_name_and_maps_fields() {
    let song = parse_gateway_song(&gateway_song(0)).expect("应解析成功");
    // singername 已存在 → 拆分只影响 title
    assert_eq!(song.title, "歌曲一");
    assert_eq!(song.artist, "歌手甲");
    assert_eq!(song.id, "200001");
    assert_eq!(song.platform_id, "200001");
    assert_eq!(song.album, "专辑甲");
    // cover 走 item.cover，{size} → 400
    assert_eq!(song.cover_url, "https://img.kugou.com/c1/400.jpg");
    assert_eq!(song.duration, 245000);
    let keys: Vec<String> = song.raw_data.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        vec!["audioId", "hash", "interval", "name", "singer", "songmid", "source"]
    );
    assert_eq!(raw_str(&song, "songmid"), "200001");
    assert_eq!(raw_str(&song, "audioId"), "200001");
    assert_eq!(raw_str(&song, "hash"), "GWHASH000111");
    assert_eq!(raw_str(&song, "interval"), "04:05");
}

#[test]
fn parse_gateway_song_artist_from_name_and_union_cover() {
    let song = parse_gateway_song(&gateway_song(1)).expect("应解析成功");
    // singername 为空 → artist 取 name 第一段
    assert_eq!(song.artist, "无名组合");
    assert_eq!(song.title, "未拆分歌名");
    // albuminfo 缺失 → remark 兜底
    assert_eq!(song.album, "备注专辑");
    // cover 走 trans_param.union_cover，{size} → 400
    assert_eq!(song.cover_url, "https://img.kugou.com/c2/400.jpg");
    // audio_id 为空串 → songId 回落 hash，且不写 audioId
    assert_eq!(song.id, "GWHASH000222");
    assert!(song.raw_data.get("audioId").is_none());
    assert_eq!(raw_str(&song, "songmid"), "GWHASH000222");
    assert_eq!(raw_str(&song, "singer"), "无名组合");
    assert_eq!(song.duration, 200000);
    assert_eq!(raw_str(&song, "interval"), "03:20");
}

#[test]
fn parse_gateway_song_unknown_singer_fallback_and_rejects_missing_hash() {
    let item = json!({"hash": "SoloHash", "name": "没有分隔符的歌名"});
    let song = parse_gateway_song(&item).expect("应解析成功");
    assert_eq!(song.artist, "未知歌手");
    assert_eq!(raw_str(&song, "singer"), "未知歌手");
    assert_eq!(song.title, "没有分隔符的歌名");

    assert!(parse_gateway_song(&json!({"name": "无hash"})).is_none());
}

// ---------- gateway 去重键 ----------

#[test]
fn gateway_dedup_key_uses_hash_audio_id_and_raw_name() {
    // audio_id 非空 → 取 audio_id
    assert_eq!(
        gateway_dedup_key(&gateway_song(0)),
        "GWHASH000111|200001|歌手甲 - 歌曲一"
    );
    // audio_id 为空串（非 nullish）→ 不回落 album_audio_id
    assert_eq!(
        gateway_dedup_key(&gateway_song(1)),
        "GWHASH000222||无名组合 - 未拆分歌名"
    );
    // 两者都缺 → 0
    assert_eq!(
        gateway_dedup_key(&json!({"hash": "H", "name": "n"})),
        "H|0|n"
    );
}

// ---------- parse_kg_song_detail_v2 ----------

#[test]
fn parse_kg_song_detail_v2_maps_fields() {
    let item = json!({
        "audio_info": {"hash": "DetailHash001", "audio_id": 300001, "timelength": 245000},
        "album_info": {"album_name": "专辑X", "sizable_cover": "https://img.kugou.com/x/{size}.jpg"},
        "author_name": "歌手X",
        "songname": "歌名X"
    });
    let song = parse_kg_song_detail_v2(&item).expect("应解析成功");
    assert_eq!(song.id, "300001");
    assert_eq!(song.platform_id, "300001");
    assert_eq!(song.title, "歌名X");
    assert_eq!(song.artist, "歌手X");
    assert_eq!(song.album, "专辑X");
    // sizable_cover 优先，{size} → 400
    assert_eq!(song.cover_url, "https://img.kugou.com/x/400.jpg");
    // timelength 为毫秒
    assert_eq!(song.duration, 245000);
    let keys: Vec<String> = song.raw_data.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        vec!["hash", "interval", "name", "singer", "songmid", "source"]
    );
    assert_eq!(raw_str(&song, "songmid"), "300001");
    assert_eq!(raw_str(&song, "hash"), "DetailHash001");
    assert_eq!(raw_str(&song, "interval"), "04:05");
}

#[test]
fn parse_kg_song_detail_v2_cover_fallback_and_rejects_empty() {
    // sizable_cover 缺失 → album_info.cover 兜底；audio_id 缺失 → songId 回落 hash
    let item = json!({
        "audio_info": {"hash": "DetailHash002", "timelength": 60000},
        "album_info": {"cover": "https://img.kugou.com/y/{size}.jpg"}
    });
    let song = parse_kg_song_detail_v2(&item).expect("应解析成功");
    assert_eq!(song.id, "DetailHash002");
    assert_eq!(song.cover_url, "https://img.kugou.com/y/400.jpg");
    assert_eq!(song.duration, 60000);
    assert_eq!(raw_str(&song, "interval"), "01:00");

    // hash 与 audio_id 皆空 → None
    assert!(
        parse_kg_song_detail_v2(&json!({"audio_info": {"hash": "", "audio_id": null}})).is_none()
    );
}

use super::*;

pub(super) fn is_video_track(raw: &Value, track: &Value) -> bool {
    if let Some(entity) = raw.get("entity") {
        if is_object_like(entity)
            && (entity.get("video").is_some_and(|v| !v.is_null())
                || entity.get("ugc_video").is_some_and(|v| !v.is_null()))
        {
            return true;
        }
    }
    if raw.get("type").and_then(Value::as_str) == Some("video") {
        return true;
    }
    if raw.get("media_type").and_then(Value::as_str) == Some("video") {
        return true;
    }
    if track.get("video_id").is_some_and(|v| !v.is_null()) {
        return true;
    }
    if track.get("ugc_video_id").is_some_and(|v| !v.is_null()) {
        return true;
    }
    if track.get("type").and_then(Value::as_str) == Some("ugc_video") {
        return true;
    }
    if track.get("video_type").and_then(Value::as_str) == Some("ugc_video") {
        return true;
    }
    if track.get("media_type").and_then(Value::as_str) == Some("ugc_video") {
        return true;
    }
    if track.get("videoName").is_some_and(|v| !v.is_null()) {
        return true;
    }
    false
}

pub(super) fn build_singer_list(artists: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for artist in artists {
        let user_info = match artist.get("user_info") {
            Some(v) if is_object_like(v) => v,
            _ => match artist.get("author_info") {
                Some(v) if is_object_like(v) => v,
                _ => artist,
            },
        };
        let avatar = first_not_empty(&[
            js_string(user_info.get("avatar")),
            build_image_url_from_cover(user_info.get("url_avatar"), "100:100"),
            build_image_url_from_cover(user_info.get("medium_avatar_url"), "100:100"),
            build_image_url_from_cover(user_info.get("thumb_avatar_url"), "100:100"),
            String::new(),
        ]);
        let id = match user_info.get("id") {
            Some(v) if !v.is_null() => js_string(Some(v)),
            _ => match artist.get("id") {
                Some(v) if !v.is_null() => js_string(Some(v)),
                _ => String::new(),
            },
        };
        let name = first_not_empty(&[
            js_string(user_info.get("name")),
            js_string(user_info.get("nickname")),
            js_string(artist.get("name")),
            String::new(),
        ]);
        if !id.is_empty() || !name.is_empty() {
            out.push(json!({ "id": id, "name": name, "avatar": avatar }));
        }
    }
    out
}

pub(super) fn qualities_from_bit_rates(bit_rates: Option<&Value>) -> Value {
    let mut qualities = serde_json::Map::new();
    let mut spatial_entries: Vec<Value> = Vec::new();
    for item in as_map_list(bit_rates) {
        let qishui_quality = js_string(item.get("quality"));
        let bitrate = match item.get("br") {
            Some(br) if br.is_number() => br.clone(),
            _ => FALLBACK_BITRATE
                .iter()
                .find(|entry| qishui_quality == entry.0)
                .map(|entry| json!(entry.1))
                .unwrap_or(Value::Null),
        };
        if qishui_quality == "spatial" {
            spatial_entries.push(json!({
                "size": item.get("size").cloned().unwrap_or(Value::Null),
                "bitrate": bitrate,
                "qishuiQuality": qishui_quality,
            }));
            continue;
        }
        let quality_key = QUALITY_TO_BAKA
            .iter()
            .find(|entry| qishui_quality == entry.0)
            .map(|entry| entry.1);
        let Some(quality_key) = quality_key else {
            continue;
        };
        // 同键首个保留
        if !qualities.contains_key(quality_key) {
            qualities.insert(
                quality_key.to_string(),
                json!({
                    "size": item.get("size").cloned().unwrap_or(Value::Null),
                    "bitrate": bitrate,
                    "qishuiQuality": qishui_quality,
                }),
            );
        }
    }
    // spatial（全景声）在导入场景取首个条目映射为 atmos
    if !spatial_entries.is_empty() && !qualities.contains_key("atmos") {
        if let Some(first) = spatial_entries.first() {
            qualities.insert("atmos".to_string(), first.clone());
        }
    }
    Value::Object(qualities)
}

// ==================== 歌单信息（抄 parsePlaylistItem） ====================

pub(super) struct ParsedPlaylistItem {
    pub(super) title: String,
    pub(super) artist: String,
    pub(super) artwork: String,
    pub(super) description: String,
    pub(super) works_num: i64,
}

pub(super) fn parse_playlist_item(raw: Option<&Value>) -> ParsedPlaylistItem {
    let Some(raw) = raw else {
        return ParsedPlaylistItem {
            title: String::new(),
            artist: String::new(),
            artwork: String::new(),
            description: String::new(),
            works_num: 0,
        };
    };
    let owner = raw.get("owner").filter(|v| is_object_like(v));
    let user_brief = raw
        .get("user_artist_info")
        .filter(|v| is_object_like(v))
        .and_then(|info| info.get("user_brief"));
    let works_num = as_int(raw.get("count_tracks"))
        .or_else(|| {
            raw.get("resource_cnt")
                .filter(|v| is_object_like(v))
                .and_then(|cnt| as_int(cnt.get("track_cnt")))
        })
        .unwrap_or(0);
    ParsedPlaylistItem {
        title: first_not_empty(&[
            js_string(raw.get("title")),
            js_string(raw.get("public_title")),
            js_string(raw.get("name")),
            String::new(),
        ]),
        artist: first_not_empty(&[
            js_string(owner.and_then(|o| o.get("nickname"))),
            js_string(user_brief),
            String::new(),
        ]),
        artwork: build_image_url_from_cover(raw.get("url_cover"), DEFAULT_COVER_SIZE),
        description: js_string(raw.get("desc")),
        works_num,
    }
}

// ==================== 单测（仅纯函数，网络相关不测） ====================

#[cfg(test)]
#[path = "qishui_tests.rs"]
pub(super) mod tests;

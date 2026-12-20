use crate::error::CoreError;
// resolve_plan.rs - 音乐直链解析策略收口（三端单点）。
//
// 此前「插件候选排序 / kg 分档 hash 改写 / 缓存键 / 不支持档位错误解析
// 与回退挑选」在 Mobile 与 Watch 的 plugin_engine.dart、桌面的
// lxUrlResolver.ts 各有一份拷贝，口径漂移（桌面 lx:// 下载只取单个插件、
// 移动端曾按入库 pluginId 快照锁死——「10 首只成 1 首」的根因）。
// 本模块把**纯策略**（无 IO / 无插件执行）下沉 core，各端经 frb / tauri
// 取用；插件执行（QuickJS call）仍留在端侧编排层。
//
// 档位梯子（qualityLadder）由调用方传入：各端梯子可能被设置页动态改写，
// core 不持有状态，只按传入顺序比较 rank。

use serde_json::{json, Value};

/// lx 档位键归一：mgg 是酷狗加密容器描述，hash 选择按 128k 对齐。
pub fn lx_quality_key_for(quality: &str) -> String {
    if quality == "mgg" {
        "128k".to_string()
    } else {
        quality.to_string()
    }
}

/// 解析缓存键的歌曲 id：kg 取对应档位 hash（无则 songmid）、mg 取
/// copyrightId、其余取 songmid。三端口径单点。
pub fn lx_cache_song_id(song_info_json: &str, quality: &str) -> Result<String, CoreError> {
    let info: Value =
        serde_json::from_str(song_info_json).map_err(|e| format!("songInfo 解析失败: {e}"))?;
    let songmid = info.get("songmid").and_then(Value::as_str).unwrap_or("");
    let source = info.get("source").and_then(Value::as_str).unwrap_or("");
    let id = match source {
        "kg" => {
            let mut hash = String::new();
            if let Some(types) = info.get("_types").filter(|v| v.is_object()) {
                if let Some(entry) = types.get(lx_quality_key_for(quality).as_str()) {
                    if let Some(h) = entry.get("hash").and_then(Value::as_str) {
                        if !h.trim().is_empty() {
                            hash = h.trim().to_string();
                        }
                    }
                }
            }
            if hash.is_empty() {
                if let Some(h) = info.get("hash").and_then(Value::as_str) {
                    if !h.trim().is_empty() {
                        hash = h.trim().to_string();
                    }
                }
            }
            if hash.is_empty() {
                songmid.to_string()
            } else {
                hash
            }
        }
        "mg" => {
            let cid = info
                .get("copyrightId")
                .and_then(Value::as_str)
                .unwrap_or("");
            if cid.trim().is_empty() {
                songmid.to_string()
            } else {
                cid.to_string()
            }
        }
        _ => songmid.to_string(),
    };
    Ok(id)
}

fn kg_hash_field(info: &Value, field: &str) -> String {
    info.get(field)
        .and_then(Value::as_str)
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

/// kg 源按请求档位改写 hash（对齐 Dart _kgQualityHashSongInfo / 桌面
/// withKgQualityHash）：优先 _types 中该档位的 hash，否则按档位取顶层
/// 字段（320k→320hash、flac→sqhash、扩展档→ResFileHash 回落）。选中档
/// 同时写入 hash 与对应档位字段并清掉更高档字段，防止插件误选。
pub fn kg_quality_hash_song_info(song_info_json: &str, quality: &str) -> Result<String, CoreError> {
    let info: Value =
        serde_json::from_str(song_info_json).map_err(|e| format!("songInfo 解析失败: {e}"))?;
    if info.get("source").and_then(Value::as_str) != Some("kg") {
        return Ok(song_info_json.to_string());
    }

    let mut selected = String::new();
    if let Some(types) = info.get("_types").filter(|v| v.is_object()) {
        if let Some(entry) = types.get(lx_quality_key_for(quality).as_str()) {
            if let Some(h) = entry.get("hash").and_then(Value::as_str) {
                if !h.trim().is_empty() {
                    selected = h.trim().to_string();
                }
            }
        }
    }
    if selected.is_empty() {
        selected = match quality {
            "320k" => kg_hash_field(&info, "320hash"),
            "flac" => {
                let v = kg_hash_field(&info, "sqhash");
                if v.is_empty() {
                    kg_hash_field(&info, "SQFileHash")
                } else {
                    v
                }
            }
            "flac24bit" | "hires" | "master" | "vinyl" | "dolby" | "dts" | "atmos"
            | "atmos_plus" | "atmos_pro" => {
                let mut v = kg_hash_field(&info, "ResFileHash");
                if v.is_empty() {
                    v = kg_hash_field(&info, "origin_hash");
                }
                if v.is_empty() {
                    v = kg_hash_field(&info, "sqhash");
                }
                if v.is_empty() {
                    v = kg_hash_field(&info, "SQFileHash");
                }
                v
            }
            // 128k/192k/mgg 走默认 hash，无需改写
            _ => return Ok(song_info_json.to_string()),
        };
    }
    if selected.is_empty() {
        return Ok(song_info_json.to_string());
    }

    let mut out = info.clone();
    out["hash"] = json!(selected);
    match quality {
        "128k" | "192k" | "mgg" => {
            out["sqhash"] = Value::Null;
            out["ResFileHash"] = Value::Null;
        }
        "320k" => {
            out["320hash"] = json!(selected);
            out["sqhash"] = Value::Null;
            out["ResFileHash"] = Value::Null;
        }
        "flac" => {
            out["sqhash"] = json!(selected);
        }
        _ => {
            out["ResFileHash"] = json!(selected);
            out["sqhash"] = json!(selected);
        }
    }
    serde_json::to_string(&out)
        .map_err(|e| e.to_string())
        .map_err(CoreError::from)
}

/// 解析候选计划：输入启用插件列表 JSON（[{id,name,format,enabled,sources}]），
/// 输出有序尝试列表 JSON（[{pluginId,pluginName}]）。
///
/// 口径（对齐移动端播放链路，桌面/下载回退统一 adopt）：
/// - 仅 `format == "lx"` 且 `enabled` 的插件参与；
/// - 声明支持该音源的插件优先（保持传入顺序）；
/// - 没有任何插件声明支持时返回空计划——lx 协议 musicUrl 的 source 必须是
///   插件声明支持的平台，逐插件盲试只会收获「未开放平台」错误，不做注定
///   失败的网络空转（此前桌面端「无声明则全插件盲试」与移动端「直接放弃」
///   口径不一，本模块统一为后者）。
pub fn plan_music_url_resolve(plugins_json: &str, source: &str) -> Result<String, CoreError> {
    let plugins: Vec<Value> =
        serde_json::from_str(plugins_json).map_err(|e| format!("plugins 解析失败: {e}"))?;
    let mut matched: Vec<Value> = Vec::new();
    for p in &plugins {
        let enabled = p.get("enabled").and_then(Value::as_bool).unwrap_or(false);
        let is_lx = p.get("format").and_then(Value::as_str) == Some("lx");
        if !enabled || !is_lx {
            continue;
        }
        let declares = p
            .get("sources")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().any(|s| s.as_str() == Some(source)))
            .unwrap_or(false);
        if declares {
            matched.push(json!({
                "pluginId": p.get("id").and_then(Value::as_str).unwrap_or(""),
                "pluginName": p.get("name").and_then(Value::as_str).unwrap_or(""),
            }));
        }
    }
    serde_json::to_string(&matched)
        .map_err(|e| e.to_string())
        .map_err(CoreError::from)
}

/// 从「不支持的音质: 192k」这类报错里解析出插件自报**支持的档位**。
/// 对齐 Dart parseSupportedQualities：排除「不支持的音质」半句（Rust regex
/// 无 lookbehind，改为扫描全部命中并回看前一字符），仅收录在梯子内的档位。
pub fn parse_supported_qualities(message: &str, ladder_json: &str) -> Result<String, CoreError> {
    let ladder: Vec<String> =
        serde_json::from_str(ladder_json).map_err(|e| format!("ladder 解析失败: {e}"))?;
    let mut found: Vec<String> = Vec::new();
    let lower = message.to_lowercase();
    // 标记语义（小写化后与 (?i) 编译一致）：命中「不支持」的区间跳过
    let mut skip_until = 0usize;
    let pat = "支持";
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find(pat) {
        let start = search_from + rel;
        search_from = start + pat.len();
        if start < skip_until {
            continue;
        }
        // 前一字符是「不」→ 否定表述，跳过并标记其覆盖区间
        if start >= 3 && lower.is_char_boundary(start - 3) && &lower[start - 3..start] == "不" {
            skip_until = start + pat.len();
            continue;
        }
        // 允许「的」连接：支持的音质 / 支持音质
        let after = &lower[search_from..];
        let after = after.strip_prefix("的").unwrap_or(after);
        let after = match after.strip_prefix("音质") {
            Some(rest) => rest,
            None => continue,
        };
        let after = after.trim_start_matches(|c: char| c == ':' || c == '：' || c.is_whitespace());
        let line_end = after.find('\n').unwrap_or(after.len());
        let raw = &after[..line_end];
        for token in raw.split([',', '，', '、', '/', ' ', '\t']) {
            let q = token.trim().to_lowercase();
            if q.is_empty() || !ladder.iter().any(|l| l.to_lowercase() == q) {
                continue;
            }
            if !found.iter().any(|f| f == &q) {
                found.push(q);
            }
        }
    }
    serde_json::to_string(&found)
        .map_err(|e| e.to_string())
        .map_err(CoreError::from)
}

/// 按用户偏好从插件自报的可用档位里挑一个：优先不低于偏好（升档），
/// 没有更高的则退回其中最高档（降档）。对齐 Dart pickSupportedQuality。
/// 返回空串 = 无可挑档位。
pub fn pick_supported_quality(
    preferred: &str,
    fallback: &str,
    supported_json: &str,
    ladder_json: &str,
) -> Result<String, CoreError> {
    let supported: Vec<String> =
        serde_json::from_str(supported_json).map_err(|e| format!("supported 解析失败: {e}"))?;
    let ladder: Vec<String> =
        serde_json::from_str(ladder_json).map_err(|e| format!("ladder 解析失败: {e}"))?;
    if supported.is_empty() {
        return Ok(String::new());
    }
    let rank = |q: &str| ladder.iter().position(|l| l == q);
    let mut by_rank: Vec<&String> = supported.iter().collect();
    by_rank.sort_by_key(|q| rank(q).unwrap_or(usize::MAX));
    let pref_rank = rank(preferred);
    let Some(pref_rank) = pref_rank else {
        return Ok(by_rank.last().map(|s| (*s).clone()).unwrap_or_default());
    };
    if fallback == "higher" {
        for q in &by_rank {
            if let Some(r) = rank(q) {
                if r > pref_rank {
                    return Ok((*q).clone());
                }
            }
        }
    } else {
        for q in by_rank.iter().rev() {
            if let Some(r) = rank(q) {
                if r < pref_rank {
                    return Ok((*q).clone());
                }
            }
        }
    }
    Ok(by_rank.last().map(|s| (*s).clone()).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lx_quality_key_for() {
        assert_eq!(lx_quality_key_for("mgg"), "128k");
        assert_eq!(lx_quality_key_for("320k"), "320k");
    }

    #[test]
    fn test_lx_cache_song_id() {
        let info = json!({"songmid": "M1", "source": "mg", "copyrightId": "C9"});
        assert_eq!(lx_cache_song_id(&info.to_string(), "320k").unwrap(), "C9");
        let info = json!({"songmid": "M1", "source": "kg", "hash": "H1",
            "_types": {"320k": {"hash": "H320"}}});
        assert_eq!(lx_cache_song_id(&info.to_string(), "320k").unwrap(), "H320");
        assert_eq!(lx_cache_song_id(&info.to_string(), "128k").unwrap(), "H1");
        let info = json!({"songmid": "M1", "source": "wy"});
        assert_eq!(lx_cache_song_id(&info.to_string(), "flac").unwrap(), "M1");
    }

    #[test]
    fn test_kg_quality_hash_song_info() {
        let info = json!({"source": "kg", "songmid": "M", "hash": "default",
            "320hash": "h320", "sqhash": "hsq", "ResFileHash": "hres"});
        // 320k：取 320hash，清更高档
        let out: Value =
            serde_json::from_str(&kg_quality_hash_song_info(&info.to_string(), "320k").unwrap())
                .unwrap();
        assert_eq!(out["hash"], "h320");
        assert_eq!(out["320hash"], "h320");
        assert!(out["sqhash"].is_null());
        // flac：取 sqhash
        let out: Value =
            serde_json::from_str(&kg_quality_hash_song_info(&info.to_string(), "flac").unwrap())
                .unwrap();
        assert_eq!(out["hash"], "hsq");
        assert_eq!(out["sqhash"], "hsq");
        // 128k：不改写
        let out = kg_quality_hash_song_info(&info.to_string(), "128k").unwrap();
        assert_eq!(out, info.to_string());
        // 非 kg：原样返回
        let wy = json!({"source": "wy", "songmid": "M"});
        assert_eq!(
            kg_quality_hash_song_info(&wy.to_string(), "flac").unwrap(),
            wy.to_string()
        );
    }

    #[test]
    fn test_plan_music_url_resolve() {
        let plugins = json!([
            {"id": "a", "name": "甲", "format": "lx", "enabled": true, "sources": ["kg"]},
            {"id": "b", "name": "乙", "format": "lx", "enabled": true, "sources": ["kg", "wy"]},
            {"id": "c", "name": "丙", "format": "lx", "enabled": false, "sources": ["kg"]},
            {"id": "d", "name": "丁", "format": "musicfree", "enabled": true, "sources": ["kg"]},
        ])
        .to_string();
        let out: Vec<Value> =
            serde_json::from_str(&plan_music_url_resolve(&plugins, "kg").unwrap()).unwrap();
        let ids: Vec<&str> = out
            .iter()
            .map(|v| v["pluginId"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["a", "b"]);
        // 无声明：空计划（不做盲试）
        let out: Vec<Value> =
            serde_json::from_str(&plan_music_url_resolve(&plugins, "tx").unwrap()).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn test_parse_supported_qualities() {
        let ladder = json!(["128k", "192k", "320k", "flac", "flac24bit", "hires"]).to_string();
        // 肯定表述收录，否定半句排除（曾实测把被拒档位解析进清单）
        let msg = "不支持的音质: 192k，支持的音质: 128k, 320k, flac24bit, badq";
        let out: Vec<String> =
            serde_json::from_str(&parse_supported_qualities(msg, &ladder).unwrap()).unwrap();
        assert_eq!(out, vec!["128k", "320k", "flac24bit"]);
        let msg = "不支持音质: hires";
        let out: Vec<String> =
            serde_json::from_str(&parse_supported_qualities(msg, &ladder).unwrap()).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn test_pick_supported_quality() {
        let ladder = json!(["128k", "192k", "320k", "flac", "flac24bit", "hires"]).to_string();
        let supported = json!(["128k", "320k", "hires"]).to_string();
        // lower 偏好：320k 被拒 → 降到 128k
        assert_eq!(
            pick_supported_quality("320k", "lower", &supported, &ladder).unwrap(),
            "128k"
        );
        // higher 偏好：升到 flac 之上不存在 → hires
        assert_eq!(
            pick_supported_quality("flac", "higher", &supported, &ladder).unwrap(),
            "hires"
        );
        // 偏好已是最低档仍被拒 → 退最高可用档
        assert_eq!(
            pick_supported_quality("128k", "lower", &supported, &ladder).unwrap(),
            "hires"
        );
        // 未知偏好 → 最高可用档
        assert_eq!(
            pick_supported_quality("xxx", "lower", &supported, &ladder).unwrap(),
            "hires"
        );
        assert_eq!(
            pick_supported_quality("320k", "lower", "[]", &ladder).unwrap(),
            ""
        );
    }
}

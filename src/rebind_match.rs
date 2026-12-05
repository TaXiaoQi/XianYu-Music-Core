//! 失效条目重绑定匹配（移植自 Mobile `favorites_provider.dart` 与
//! `playlist_provider.dart` 中完全相同的两份"曲名一致 + 时长门槛 + 歌手互含加分"算法）。
//!
//! 行为契约（与两端 Dart 实现逐条对齐）：
//! - `norm(s) = s.trim().toLowerCase()`；
//! - 候选标题 trim 后为空 → 跳过；`norm(候选标题) != norm(条目标题)` → 跳过；
//! - 时长门槛：`条目时长 <= 0 || 候选时长 <= 0 || |差| <= 2000ms`，否则跳过
//!   （条目时长未知传 `None`，按 0 处理，等同放行）；
//! - 歌手加分：任一方歌手 trim 后为空，或 `norm` 互相 contains → `artistHit`；
//! - `score = artistHit ? 1000000 : 0 - |时长差|`（注意运算优先级：artistHit 为 1000000 - diff，否则 -diff）；
//! - 取 `score` 最大者；同分保持首个（严格 `>` 比较，`bestScore` 初始 -1，
//!   即 `score <= -1` 的候选不会入选——纯负分且 diff>1 的情形）。

use serde_json::Value;

/// 在曲库 JSON 数组中为失效条目挑选重绑定目标，返回命中的下标。
///
/// `fields = (标题字段名, 歌手字段名, 时长毫秒字段名)`。
pub fn rebind_pick(
    title: &str,
    artist: &str,
    duration_ms: Option<i64>,
    library: &[Value],
    fields: (&str, &str, &str),
) -> Option<usize> {
    let (title_key, artist_key, dur_key) = fields;
    let norm = |s: &str| s.trim().to_lowercase();
    let entry_title = norm(title);
    let entry_artist = norm(artist);
    let entry_dur = duration_ms.unwrap_or(0);

    let mut best: Option<usize> = None;
    let mut best_score: i64 = -1;
    for (idx, item) in library.iter().enumerate() {
        let cand_title_raw = item.get(title_key).and_then(Value::as_str).unwrap_or("");
        if cand_title_raw.trim().is_empty() {
            continue;
        }
        if norm(cand_title_raw) != entry_title {
            continue;
        }
        let cand_dur = item
            .get(dur_key)
            .and_then(Value::as_i64)
            .or_else(|| item.get(dur_key).and_then(Value::as_f64).map(|f| f as i64))
            .unwrap_or(0);
        let diff = (cand_dur - entry_dur).abs();
        let dur_ok = entry_dur <= 0 || cand_dur <= 0 || diff <= 2000;
        if !dur_ok {
            continue;
        }
        let cand_artist_raw = item.get(artist_key).and_then(Value::as_str).unwrap_or("");
        let cand_artist = norm(cand_artist_raw);
        let artist_hit = entry_artist.is_empty()
            || cand_artist.is_empty()
            || cand_artist.contains(&entry_artist)
            || entry_artist.contains(&cand_artist);
        let score = if artist_hit { 1_000_000 - diff } else { -diff };
        if score > best_score {
            best_score = score;
            best = Some(idx);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lib() -> Vec<Value> {
        vec![
            json!({"title": "晴天", "artist": "周杰伦", "durationMs": 269000, "path": "a.mp3"}),
            json!({"title": "晴天", "artist": "周杰伦/小雨", "durationMs": 240000, "path": "b.mp3"}),
            json!({"title": "晴天", "artist": "张三", "durationMs": 269100, "path": "c.mp3"}),
            json!({"title": " 晴天 ", "artist": "", "durationMs": 100000, "path": "d.mp3"}),
        ]
    }

    const FIELDS: (&str, &str, &str) = ("title", "artist", "durationMs");

    #[test]
    fn 曲名一致时长达标选歌手互含者() {
        // 条目时长 269000：候选 c(张三, diff=100) 无歌手加分得 -100；
        // 候选 a(周杰伦, diff=0) 加分得 1000000 → 选 a
        let hit = rebind_pick("晴天", "周杰伦", Some(269000), &lib(), FIELDS);
        assert_eq!(hit, Some(0));
    }

    #[test]
    fn 歌手互包含加分_子串双向() {
        // 条目歌手"周杰"：a 候选 norm 包含它 → 加分 1000000 - 0
        let hit = rebind_pick("晴天", "周杰", Some(269000), &lib(), FIELDS);
        assert_eq!(hit, Some(0));
        // 条目歌手"周杰伦/小雨"是候选 b 的子串：diff=29000 但加分为 971000，
        // 仍胜过 c 的 -100
        let hit2 = rebind_pick("晴天", "周杰伦/小雨", Some(240000), &lib(), FIELDS);
        assert_eq!(hit2, Some(1));
    }

    #[test]
    fn 时长差超门槛放行未知时长_拒绝已知时长() {
        // 候选 d 时长未知(100000 与 269000 差巨大)但双方之一为 0 → durOk 放行；
        // 条目歌手空 → 加分。diff = 169000，score = 831000，仍入选（候选 a diff=0 加分更高）
        let hit = rebind_pick("晴天", "", Some(269000), &lib(), FIELDS);
        assert_eq!(hit, Some(0));
        // 条目时长未知(None→0)：所有候选放行；a 得 1000000-269000=731000，
        // b 得 760000，d（歌手空→加分）得 1000000-100000=900000 最高 → d
        let hit2 = rebind_pick("晴天", "周杰伦", None, &lib(), FIELDS);
        assert_eq!(hit2, Some(3));
    }

    #[test]
    fn 曲名不一致或候选标题为空跳过() {
        let library = vec![
            json!({"title": "晴天", "artist": "周杰伦", "durationMs": 269000}),
            json!({"title": "  ", "artist": "周杰伦", "durationMs": 269000}),
        ];
        let hit = rebind_pick("晚晴", "周杰伦", Some(269000), &library, FIELDS);
        assert_eq!(hit, None);
        // 候选标题 trim 后为空：跳过
        let hit2 = rebind_pick("", "周杰伦", Some(269000), &library, FIELDS);
        assert_eq!(hit2, None);
    }

    #[test]
    fn 时长门槛拒绝且无歌手加分时返回空() {
        // 无歌手命中，diff = 30000 > 2000 → 全部跳过
        let hit = rebind_pick("晴天", "李四", Some(239000), &lib(), FIELDS);
        assert_eq!(hit, None);
    }

    #[test]
    fn 同分保持首个候选() {
        let library = vec![
            json!({"title": "晴天", "artist": "王五", "durationMs": 269000}),
            json!({"title": "晴天", "artist": "赵六", "durationMs": 269000}),
        ];
        // 两个候选都无歌手加分且 diff=0，score=0，严格 > 使首个胜出
        let hit = rebind_pick("晴天", "李四", Some(269000), &library, FIELDS);
        assert_eq!(hit, Some(0));
    }

    #[test]
    fn playlist端用例_秒转毫秒由调用方负责_含trim与大小写归一() {
        // playlist_provider 用 duration*1000，此处调用方已换算为毫秒
        let library = vec![
            json!({"title": "Lemon", "artist": "Kenshi Yonezu", "durationMs": 255000, "path": "x.flac"}),
            json!({"title": "lemon", "artist": "米津玄師", "durationMs": 254000, "path": "y.mp3"}),
        ];
        // norm 为 trim+lowercase，两个候选标题等价；条目歌手空 → 都加分；
        // a diff=1000 得 999000，b diff=0 得 1000000 → b 胜出
        let hit = rebind_pick("LEMON", "", Some(254000), &library, FIELDS);
        assert_eq!(hit, Some(1));
    }
}

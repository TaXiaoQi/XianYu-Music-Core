//! 歌词行/词时间边界规整（单点实现）。
//!
//! 移植自移动端 Dart 三份逐行相同的 `_normalizeBoundaries`：
//! - Mobile `lib/src/lyrics/lyrics_repository.dart:760`
//! - Mobile `lib/pages/player/player_page.controls.dart:1816`
//! - Watch `lib/src/lyrics/lyrics_repository.dart:232`
//!
//! 三份实现算法逐行一致（Watch 版的 `gap < 1200 ? gap*0.25 : 300` 与
//! Mobile 版的 `min(300, gap*0.25)` 数学等价），规则：
//! 1. `end_ms <= start_ms` 时：有下一行则 `end = next_start - min(300, gap*0.25)`；
//!    无下一行（最后一行）则 `end = start + 5000`。
//! 2. 行时长下限：`end >= start + 40`（ms）。
//! 3. 词级：词尾与邻词起点取 min，且不超过行尾；词时长下限 20ms。
//! 4. 多字词按 rune 均分拆成单字词（romaji 仅保留在首字词上）。
//!
//! JSON 契约（与 Dart `LyricLine`/`LyricWord` 数据形状对齐）：
//!
//! 输入/输出均为数组，每个元素：
//! ```json
//! {
//!   "time_ms": 23590,            // 行起点，整数毫秒（必填）
//!   "end_ms": 24000,             // 行终点，整数毫秒（必填）
//!   "text": "塞纳河畔",           // 行文本（可选，原样透传）
//!   "words": [                   // 逐字词（可选，缺省输出为空数组）
//!     { "text": "塞", "start": 23.59, "end": 23.80, "romaji": null }
//!   ]
//! }
//! ```
//! 注意：`words[].start/end` 单位为**秒**（f64，对齐 Dart `LyricWord`），
//! 行级 `time_ms/end_ms` 单位为毫秒（i64）。输出保持相同结构，仅
//! `end_ms` 与各词 `start/end` 被规整；多字词会被拆分为单字词，
//! 非首字词的 `romaji` 置 null。未知字段原样透传。

use serde_json::{Map, Value};

/// 规整一行：返回（规整后的 end_ms，规整后的词数组）。
fn normalize_one(line: &Map<String, Value>, next_start: Option<i64>) -> (i64, Vec<Value>) {
    let start_ms = line.get("time_ms").and_then(Value::as_i64).unwrap_or(0);
    let raw_end = line.get("end_ms").and_then(Value::as_i64).unwrap_or(0);

    // 1) 无效终点：按与下一行的间隔补 lead-in，或最后一行补 5s
    let mut end_ms = raw_end as f64;
    if end_ms <= start_ms as f64 {
        end_ms = match next_start {
            Some(next) => {
                let gap = (next - start_ms) as f64;
                let lead_in = 300.0_f64.min(gap * 0.25);
                next as f64 - lead_in
            }
            None => (start_ms + 5000) as f64,
        };
    }
    // 2) 行时长下限 40ms
    end_ms = end_ms.max(start_ms as f64 + 40.0);
    let end_ms = end_ms.round() as i64;

    // 3) 词级规整 + 4) 多字词拆分
    let mut out_words = Vec::new();
    if let Some(words) = line.get("words").and_then(Value::as_array) {
        for (j, w) in words.iter().enumerate() {
            let text = w.get("text").and_then(Value::as_str).unwrap_or("");
            let w_start_sec = w.get("start").and_then(Value::as_f64).unwrap_or(0.0);
            let w_start_ms = w_start_sec * 1000.0;
            let mut w_end_ms = w.get("end").and_then(Value::as_f64).unwrap_or(0.0) * 1000.0;
            if j + 1 < words.len() {
                let next_w_start = words[j + 1]
                    .get("start")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    * 1000.0;
                w_end_ms = w_end_ms.min(next_w_start);
            }
            w_end_ms = w_end_ms.min(end_ms as f64);
            w_end_ms = w_end_ms.max(w_start_ms + 20.0);

            let romaji = w.get("romaji").cloned();
            let chars: Vec<char> = text.chars().collect();
            if chars.len() > 1 {
                let dur = (w_end_ms - w_start_ms) / chars.len() as f64;
                for (c, ch) in chars.iter().enumerate() {
                    let mut obj = Map::new();
                    obj.insert("text".into(), Value::String(ch.to_string()));
                    obj.insert(
                        "start".into(),
                        Value::from((w_start_ms + dur * c as f64) / 1000.0),
                    );
                    obj.insert(
                        "end".into(),
                        Value::from((w_start_ms + dur * (c + 1) as f64) / 1000.0),
                    );
                    // 对齐 Dart：romaji 仅保留在拆分后的首字词上
                    obj.insert(
                        "romaji".into(),
                        if c == 0 {
                            romaji.clone().unwrap_or(Value::Null)
                        } else {
                            Value::Null
                        },
                    );
                    out_words.push(Value::Object(obj));
                }
            } else {
                let mut obj = Map::new();
                obj.insert("text".into(), Value::String(text.to_string()));
                obj.insert("start".into(), Value::from(w_start_ms / 1000.0));
                obj.insert("end".into(), Value::from(w_end_ms / 1000.0));
                obj.insert("romaji".into(), romaji.unwrap_or(Value::Null));
                out_words.push(Value::Object(obj));
            }
        }
    }
    (end_ms, out_words)
}

/// 规整歌词行时间边界（三份 Dart `_normalizeBoundaries` 的单点移植）。
///
/// 入参为 JSON 行数组（契约见模块文档）；返回新数组，不修改入参。
/// 非 JSON 对象的元素原样透传（保持宽容，与 Dart 调用方约定每项均为对象不同，
/// Rust 侧对脏数据不 panic）。
pub fn normalize_line_boundaries(lines: &[Value]) -> Vec<Value> {
    let mut result = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        let Some(obj) = line.as_object() else {
            result.push(line.clone());
            continue;
        };
        let next_start = lines
            .get(i + 1)
            .and_then(|l| l.get("time_ms"))
            .and_then(Value::as_i64);
        let (end_ms, words) = normalize_one(obj, next_start);
        let mut out = obj.clone();
        out.insert(
            "time_ms".into(),
            Value::from(obj.get("time_ms").and_then(Value::as_i64).unwrap_or(0)),
        );
        out.insert("end_ms".into(), Value::from(end_ms));
        out.insert("words".into(), Value::Array(words));
        result.push(Value::Object(out));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn norm(lines: Value) -> Vec<Value> {
        normalize_line_boundaries(lines.as_array().unwrap())
    }

    #[test]
    fn keeps_valid_boundary_untouched() {
        let out = norm(json!([{"time_ms": 1000, "end_ms": 5000, "text": "a", "words": []}]));
        assert_eq!(out[0]["end_ms"], 5000);
    }

    #[test]
    fn invalid_end_uses_lead_in_of_gap() {
        // gap=4000 → lead-in=min(300, 1000)=300 → end=5000-300
        let out = norm(json!([
            {"time_ms": 1000, "end_ms": 1000, "words": []},
            {"time_ms": 5000, "end_ms": 8000, "words": []},
        ]));
        assert_eq!(out[0]["end_ms"], 4700);
    }

    #[test]
    fn invalid_end_small_gap_uses_quarter() {
        // gap=800 → lead-in=min(300, 200)=200 → end=1800-200
        let out = norm(json!([
            {"time_ms": 1000, "end_ms": 0, "words": []},
            {"time_ms": 1800, "end_ms": 2500, "words": []},
        ]));
        assert_eq!(out[0]["end_ms"], 1600);
    }

    #[test]
    fn last_line_invalid_end_gets_5s() {
        let out = norm(json!([{"time_ms": 1000, "end_ms": 1000, "words": []}]));
        assert_eq!(out[0]["end_ms"], 6000);
    }

    #[test]
    fn line_floor_is_40ms() {
        // gap=40 → lead-in=10 → end=1040-10=1030；再无下限问题
        // 构造 end<start+40：终点被钳到 start+40
        let out = norm(json!([{"time_ms": 1000, "end_ms": 1020, "words": []}]));
        assert_eq!(out[0]["end_ms"], 1040);
    }

    #[test]
    fn word_end_clamped_by_next_word_and_line_floor_20ms() {
        let out = norm(json!([{
            "time_ms": 1000, "end_ms": 5000,
            "words": [
                {"text": "a", "start": 1.0, "end": 3.0},
                {"text": "b", "start": 2.0, "end": 2.005},
            ],
        }]));
        // 词0 尾被词1 起点钳到 2.0（≥ 起点+20ms，合法）
        assert_eq!(out[0]["words"][0]["end"], 2.0);
        // 词1 尾 2.005 < 起点+20ms → 钳到 2.02
        assert_eq!(out[0]["words"][1]["end"], 2.02);
    }

    #[test]
    fn multi_char_word_splits_into_single_chars() {
        let out = norm(json!([{
            "time_ms": 0, "end_ms": 2000,
            "words": [{"text": "中文", "start": 0.0, "end": 1.0, "romaji": "zh"}],
        }]));
        let words = out[0]["words"].as_array().unwrap();
        assert_eq!(words.len(), 2);
        assert_eq!(words[0]["text"], "中");
        assert_eq!(words[1]["text"], "文");
        assert_eq!(words[0]["start"], 0.0);
        assert_eq!(words[0]["end"], 0.5);
        assert_eq!(words[1]["end"], 1.0);
        // romaji 仅保留首字
        assert_eq!(words[0]["romaji"], "zh");
        assert!(words[1]["romaji"].is_null());
    }

    #[test]
    fn word_end_never_exceeds_line_end() {
        let out = norm(json!([{
            "time_ms": 0, "end_ms": 1000,
            "words": [{"text": "a", "start": 0.0, "end": 9.0}],
        }]));
        assert_eq!(out[0]["words"][0]["end"], 1.0);
    }
}

use super::*;

pub fn track_source_format(lines: &[LyricTrackLine]) -> LyricTrackSourceFormat {
    let mut formats = lines
        .iter()
        .map(|line| map_track_source_format(&line.source_format))
        .collect::<Vec<_>>();
    formats.dedup();

    if formats.len() == 1 {
        formats[0].clone()
    } else {
        LyricTrackSourceFormat::Mixed
    }
}

pub fn track_timing_mode(lines: &[LyricTrackLine]) -> LyricTimingMode {
    if lines.iter().any(|line| {
        line.words
            .as_ref()
            .map(|words| !words.is_empty())
            .unwrap_or(false)
    }) {
        return LyricTimingMode::Word;
    }
    if !lines.is_empty() {
        return LyricTimingMode::Line;
    }
    LyricTimingMode::None
}

pub fn track_dominant_script(lines: &[LyricTrackLine]) -> DominantScript {
    let latin_count = lines
        .iter()
        .map(|line| line.script_profile.latin_count)
        .sum::<u32>();
    let han_count = lines
        .iter()
        .map(|line| line.script_profile.han_count)
        .sum::<u32>();
    let kana_count = lines
        .iter()
        .map(|line| line.script_profile.kana_count)
        .sum::<u32>();
    let hangul_count = lines
        .iter()
        .map(|line| line.script_profile.hangul_count)
        .sum::<u32>();
    resolve_dominant_script(latin_count, han_count, kana_count, hangul_count)
}

pub fn build_candidate_lines(lines: &[ParsedLine]) -> Vec<LyricTrackLine> {
    let mut candidates = Vec::new();

    for (index, line) in lines.iter().enumerate() {
        // 制作信息行（作词/作曲/演唱名单等）不是可演唱歌词，不进入主轨候选
        // （对齐桌面端 candidate_track_rows 的 is_production_credit 过滤）。
        if !line.text.is_empty() && !is_credit_line(&line.text) {
            candidates.push(LyricTrackLine {
                id: format!("parsed:{index}:main"),
                start_ms: line.start_ms,
                end_ms: line.end_ms.max(line.start_ms),
                text: line.text.clone(),
                words: line.words.clone(),
                source_index: line.source_index,
                explicit_role: line.explicit_role.clone(),
                role_source: Some(if line.explicit_role.is_some() {
                    ClassificationConfidence::Explicit
                } else {
                    ClassificationConfidence::Heuristic
                }),
                cluster_index: None,
                slot_index: None,
                source_format: line.source_format.clone(),
                script_profile: get_line_script_profile(&line.text),
                speaker: line.speaker.clone(),
                is_bg: line.is_bg,
                is_duet: line.is_duet,
                is_duet_partner: line.is_duet_partner,
            });
        }

        if let Some(translation) = line
            .translated_text
            .as_ref()
            .filter(|text| !text.trim().is_empty())
        {
            candidates.push(LyricTrackLine {
                id: format!("parsed:{index}:translation"),
                start_ms: line.start_ms,
                end_ms: line.end_ms.max(line.start_ms),
                text: sanitize_line_text(translation),
                words: None,
                source_index: line.source_index + 0.1,
                explicit_role: Some(ExplicitLineRole::Translation),
                role_source: Some(ClassificationConfidence::ParserNative),
                cluster_index: None,
                slot_index: None,
                source_format: line.source_format.clone(),
                script_profile: get_line_script_profile(translation),
                speaker: None,
                is_bg: false,
                is_duet: false,
                is_duet_partner: false,
            });
        }

        let roman_from_words = line.words.as_ref().and_then(|words| {
            let roman_words = words
                .iter()
                .filter_map(|word| {
                    word.roman_text
                        .as_ref()
                        .filter(|text| !text.trim().is_empty())
                        .map(|text| ParsedWord {
                            text: text.clone(),
                            start_ms: word.start_ms,
                            end_ms: word.end_ms,
                            roman_text: None,
                        })
                })
                .collect::<Vec<_>>();
            if roman_words.is_empty() {
                None
            } else {
                Some(roman_words)
            }
        });

        let roman_text = line
            .roman_text
            .clone()
            .filter(|text| !text.trim().is_empty())
            .or_else(|| {
                roman_from_words.as_ref().map(|words| {
                    words
                        .iter()
                        .map(|word| word.text.clone())
                        .collect::<String>()
                })
            });

        if let Some(roman_text) = roman_text.filter(|text| !text.trim().is_empty()) {
            candidates.push(LyricTrackLine {
                id: format!("parsed:{index}:roman"),
                start_ms: line.start_ms,
                end_ms: line.end_ms.max(line.start_ms),
                text: sanitize_line_text(&roman_text),
                words: roman_from_words.clone(),
                source_index: line.source_index + 0.2,
                explicit_role: Some(ExplicitLineRole::Roman),
                role_source: Some(ClassificationConfidence::ParserNative),
                cluster_index: None,
                slot_index: None,
                source_format: line.source_format.clone(),
                script_profile: get_line_script_profile(&roman_text),
                speaker: None,
                is_bg: false,
                is_duet: false,
                is_duet_partner: false,
            });
        }
    }

    candidates.sort_by(|left, right| {
        left.start_ms
            .cmp(&right.start_ms)
            .then_with(|| compare_source_index(left.source_index, right.source_index))
            .then_with(|| left.end_ms.cmp(&right.end_ms))
    });

    candidates
}

pub fn get_effective_tolerance(
    current_start_ms: u32,
    prev_start_ms: Option<u32>,
    next_start_ms: Option<u32>,
) -> u32 {
    let prev_gap = prev_start_ms
        .map(|start| current_start_ms.abs_diff(start))
        .unwrap_or(u32::MAX);
    let next_gap = next_start_ms
        .map(|start| current_start_ms.abs_diff(start))
        .unwrap_or(u32::MAX);

    MAX_GROUP_TOLERANCE_MS.min(prev_gap / 4).min(next_gap / 4)
}

pub fn find_context_start(
    lines: &[LyricTrackLine],
    origin_index: usize,
    direction: isize,
) -> Option<u32> {
    let origin_start_ms = lines[origin_index].start_ms;
    let mut index = origin_index as isize + direction;

    while index >= 0 && index < lines.len() as isize {
        let candidate = &lines[index as usize];
        if candidate.start_ms.abs_diff(origin_start_ms) > MAX_GROUP_TOLERANCE_MS {
            return Some(candidate.start_ms);
        }
        index += direction;
    }

    None
}

pub fn should_keep_separate_for_script_similarity(
    group: &[LyricTrackLine],
    candidate: &LyricTrackLine,
) -> bool {
    if candidate.start_ms
        == group
            .first()
            .map(|line| line.start_ms)
            .unwrap_or(candidate.start_ms)
    {
        return false;
    }
    if group.iter().any(|line| line.explicit_role.is_some()) || candidate.explicit_role.is_some() {
        return false;
    }

    if is_japanese_like(&candidate.script_profile) {
        return group
            .iter()
            .any(|line| is_japanese_like(&line.script_profile));
    }

    if matches!(
        candidate.script_profile.dominant_script,
        DominantScript::Mixed | DominantScript::Other
    ) {
        return false;
    }

    group
        .iter()
        .any(|line| line.script_profile.dominant_script == candidate.script_profile.dominant_script)
}

/// 译文行可能比主行早或晚几十到几百毫秒（不同歌词源的主行/译文先后与偏移都不一样）。
/// 分组容差按行距收缩，译文与主行相邻时容差会被压到偏移的 1/4，非零偏移就合不上组，
/// 译文被迫成为独立一行。这里对「一侧是纯汉字、另一侧不是」的相邻行在 800ms 窗口内
/// 单独放行；谁当主行、谁当译文仍由既有角色判定决定（对齐桌面端
/// is_script_changed_attachment）。
const TRANSLATION_ATTACH_WINDOW_MS: u32 = 800;

fn is_script_changed_attachment(group: &[LyricTrackLine], candidate: &LyricTrackLine) -> bool {
    let Some(first) = group.first() else {
        return false;
    };
    if candidate.start_ms.abs_diff(first.start_ms) > TRANSLATION_ATTACH_WINDOW_MS {
        return false;
    }
    if matches!(candidate.explicit_role, Some(ExplicitLineRole::Translation)) {
        return true;
    }
    // 候选行自身像日语（含假名）→ 更可能是「下一句歌词」，不该被当成译文
    if is_japanese_like(&candidate.script_profile) {
        return false;
    }
    // 一侧是纯汉字（无假名/谚文）、另一侧不是 → 疑似「主行 + 译文」对。
    // 罗马音（纯拉丁）刻意不在此列：合组后既有角色判定不会把文本挂回主行的 roman_text，
    // 放行只会把罗马音行整行吞掉，故维持原行为。
    has_han_translation_content(&candidate.script_profile)
        != has_han_translation_content(&first.script_profile)
}

pub fn group_candidate_lines(lines: &[LyricTrackLine]) -> Vec<Vec<LyricTrackLine>> {
    if lines.is_empty() {
        return Vec::new();
    }

    let mut groups: Vec<Vec<LyricTrackLine>> = Vec::new();
    let mut group_start_index = 0usize;

    for (index, line) in lines.iter().enumerate() {
        if groups.is_empty() {
            groups.push(vec![line.clone()]);
            group_start_index = index;
            continue;
        }

        let current_group = match groups.last_mut() {
            Some(g) => g,
            None => {
                groups.push(vec![line.clone()]);
                group_start_index = index;
                continue;
            }
        };
        if current_group.len() >= MAX_GROUP_SIZE {
            groups.push(vec![line.clone()]);
            group_start_index = index;
            continue;
        }

        let tolerance = get_effective_tolerance(
            lines[group_start_index].start_ms,
            find_context_start(lines, group_start_index, -1),
            find_context_start(lines, group_start_index, 1),
        );
        let within_tolerance = line.start_ms.abs_diff(current_group[0].start_ms) <= tolerance
            || is_script_changed_attachment(current_group, line);

        if within_tolerance && !should_keep_separate_for_script_similarity(current_group, line) {
            current_group.push(line.clone());
            continue;
        }

        groups.push(vec![line.clone()]);
        group_start_index = index;
    }

    groups
}

pub fn track_role_hint(track: &LyricTrack) -> Option<LyricTrackRole> {
    let translation_count = track
        .lines
        .iter()
        .filter(|line| line.explicit_role == Some(ExplicitLineRole::Translation))
        .count();
    let romanization_count = track
        .lines
        .iter()
        .filter(|line| line.explicit_role == Some(ExplicitLineRole::Roman))
        .count();

    if translation_count == 0 && romanization_count == 0 {
        return None;
    }

    if translation_count >= romanization_count {
        Some(LyricTrackRole::Translation)
    } else {
        Some(LyricTrackRole::Romanization)
    }
}

pub fn score_script_compatibility(track: &LyricTrack, candidate: &LyricTrackLine) -> f64 {
    if track.dominant_script == candidate.script_profile.dominant_script {
        return 4.0;
    }
    if track.dominant_script == DominantScript::Han
        && has_han_translation_content(&candidate.script_profile)
    {
        return 2.8;
    }
    if matches!(
        track.dominant_script,
        DominantScript::Mixed | DominantScript::Other
    ) || matches!(
        candidate.script_profile.dominant_script,
        DominantScript::Mixed | DominantScript::Other
    ) {
        return 1.2;
    }

    let family = |script: &DominantScript| match script {
        DominantScript::Latin => "latin",
        DominantScript::Han | DominantScript::Kana | DominantScript::Mixed => "cjk",
        DominantScript::Hangul => "hangul",
        DominantScript::Other => "other",
    };

    if family(&track.dominant_script) == family(&candidate.script_profile.dominant_script) {
        return 0.8;
    }

    -2.2
}

pub fn score_track_match(
    track: &LyricTrack,
    candidate: &LyricTrackLine,
    cluster_index: usize,
    slot_index: usize,
) -> f64 {
    let Some(last_line) = track.lines.last() else {
        return 0.0;
    };

    if last_line.cluster_index == Some(cluster_index) || candidate.start_ms <= last_line.start_ms {
        return f64::NEG_INFINITY;
    }

    let track_role_hint = track_role_hint(track);
    let candidate_role_hint = match candidate.explicit_role {
        Some(ExplicitLineRole::Translation) => Some(LyricTrackRole::Translation),
        Some(ExplicitLineRole::Roman) => Some(LyricTrackRole::Romanization),
        None => None,
    };
    if track_role_hint.is_some()
        && candidate_role_hint.is_some()
        && track_role_hint != candidate_role_hint
    {
        return f64::NEG_INFINITY;
    }

    let mut score = 0.0;
    if track_role_hint.is_some() && track_role_hint == candidate_role_hint {
        score += 6.0;
    }
    if track_role_hint.is_none() && candidate_role_hint.is_some() {
        score += 1.2;
    }

    score += score_script_compatibility(track, candidate);

    let average_slot = average(
        &track
            .lines
            .iter()
            .map(|line| line.slot_index.unwrap_or(0) as f64)
            .collect::<Vec<_>>(),
    );
    score += (-1.8f64).max(2.2 - ((average_slot - slot_index as f64).abs() * 1.35));

    let average_source_index = average(
        &track
            .lines
            .iter()
            .map(|line| line.source_index)
            .collect::<Vec<_>>(),
    );
    score += (-1.0f64).max(1.4 - ((average_source_index - candidate.source_index).abs() * 0.35));

    let cluster_gap =
        cluster_index.saturating_sub(last_line.cluster_index.unwrap_or(cluster_index));
    score += if cluster_gap == 1 { 1.2 } else { 0.4 };

    let time_gap = candidate.start_ms.saturating_sub(last_line.start_ms);
    if time_gap < 120
        && track.dominant_script == candidate.script_profile.dominant_script
        && candidate.explicit_role.is_none()
    {
        score -= 1.4;
    }

    score
}

pub fn build_tracks(groups: Vec<Vec<LyricTrackLine>>) -> Vec<LyricTrack> {
    let mut tracks: Vec<LyricTrack> = Vec::new();

    for (cluster_index, group) in groups.into_iter().enumerate() {
        let mut used_track_ids: Vec<String> = Vec::new();

        for (slot_index, candidate) in group.into_iter().enumerate() {
            let mut best_track_index = None;
            let mut best_score = f64::NEG_INFINITY;

            for (track_index, track) in tracks.iter().enumerate() {
                if used_track_ids.iter().any(|id| id == &track.id) {
                    continue;
                }

                let score = score_track_match(track, &candidate, cluster_index, slot_index);
                if score > best_score {
                    best_score = score;
                    best_track_index = Some(track_index);
                }
            }

            if best_track_index.is_none() || best_score < MIN_TRACK_MATCH_SCORE {
                let mut line = candidate.clone();
                line.cluster_index = Some(cluster_index);
                line.slot_index = Some(slot_index);

                let track = LyricTrack {
                    id: format!("track:{}", tracks.len()),
                    role: LyricTrackRole::Unknown,
                    lang: None,
                    timing_mode: track_timing_mode(&[line.clone()]),
                    source_format: map_track_source_format(&line.source_format),
                    confidence: 0.0,
                    dominant_script: line.script_profile.dominant_script.clone(),
                    lines: vec![line],
                    attachments: Vec::new(),
                    scores: None,
                };

                used_track_ids.push(track.id.clone());
                tracks.push(track);
                continue;
            }

            let track = match best_track_index.and_then(|idx| tracks.get_mut(idx)) {
                Some(t) => t,
                None => continue,
            };
            let mut line = candidate.clone();
            line.cluster_index = Some(cluster_index);
            line.slot_index = Some(slot_index);
            track.lines.push(line);
            track.dominant_script = track_dominant_script(&track.lines);
            track.source_format = track_source_format(&track.lines);
            track.timing_mode = track_timing_mode(&track.lines);
            used_track_ids.push(track.id.clone());
        }
    }

    tracks
}

pub fn score_pair_alignment(drift_ms: i64) -> f64 {
    let abs_drift = drift_ms.unsigned_abs() as u32;
    if abs_drift <= ALIGNMENT_HIGH_WINDOW_MS {
        1.0
    } else if abs_drift <= ALIGNMENT_MEDIUM_WINDOW_MS {
        0.72
    } else if abs_drift <= ALIGNMENT_LOW_WINDOW_MS {
        0.42
    } else {
        0.0
    }
}

pub fn compute_track_alignment(main_track: &LyricTrack, aux_track: &LyricTrack) -> TrackAlignment {
    let main_lines = &main_track.lines;
    let aux_lines = &aux_track.lines;
    let mut pairs = Vec::new();
    let mut main_index = 0usize;
    let mut aux_index = 0usize;

    while main_index < main_lines.len() && aux_index < aux_lines.len() {
        let main_line = &main_lines[main_index];
        let mut best_aux_index = None;
        let mut best_drift = i64::MAX;

        for index in aux_index..aux_lines.len() {
            let drift = aux_lines[index].start_ms as i64 - main_line.start_ms as i64;
            if drift.unsigned_abs() as u32 > ALIGNMENT_LOW_WINDOW_MS
                && aux_lines[index].start_ms > main_line.start_ms
            {
                break;
            }
            if drift.unsigned_abs() as u32 > ALIGNMENT_LOW_WINDOW_MS {
                continue;
            }
            if drift.abs() < best_drift.abs() {
                best_drift = drift;
                best_aux_index = Some(index);
            }
        }

        if let Some(found_index) = best_aux_index {
            pairs.push(TrackAlignmentPair {
                main_index,
                aux_index: found_index,
                drift_ms: best_drift,
                quality: score_pair_alignment(best_drift),
            });
            main_index += 1;
            aux_index = found_index + 1;
            continue;
        }

        if aux_lines[aux_index].start_ms + ALIGNMENT_LOW_WINDOW_MS < main_line.start_ms {
            aux_index += 1;
        } else {
            main_index += 1;
        }
    }

    let main_coverage = pairs.len() as f64 / main_lines.len().max(1) as f64;
    let aux_coverage = pairs.len() as f64 / aux_lines.len().max(1) as f64;
    let weighted_score = average(&pairs.iter().map(|pair| pair.quality).collect::<Vec<_>>())
        * main_coverage.min(aux_coverage);

    TrackAlignment {
        pairs,
        main_coverage,
        aux_coverage,
        weighted_score,
    }
}

#[path = "tracks_english.rs"]
mod english;
use english::*;
pub use english::*;

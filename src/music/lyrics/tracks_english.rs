use super::*;

pub fn tokenize_latin_words(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();

    for ch in text.chars().flat_map(|ch| ch.to_lowercase()) {
        if ch.is_ascii_alphabetic() || (ch == '\'' && !current.is_empty()) {
            current.push(ch);
        } else if !current.is_empty() {
            tokens.push(current.clone());
            current.clear();
        }
    }

    if !current.is_empty() {
        tokens.push(current);
    }

    tokens
}

pub fn looks_like_english_phrase(text: &str) -> bool {
    let tokens = tokenize_latin_words(text);
    if tokens.len() < 4 {
        return false;
    }

    let average_token_length =
        tokens.iter().map(|token| token.len() as f64).sum::<f64>() / tokens.len() as f64;
    let english_phrase_words = [
        "can", "give", "hey", "i", "kiss", "last", "love", "me", "more", "one", "than", "you",
        "your",
    ];
    let keyword_hits = tokens
        .iter()
        .filter(|token| english_phrase_words.contains(&token.as_str()))
        .count();

    average_token_length >= 3.0 && keyword_hits >= 2 && score_romanized_latin_text(text) < 0.42
}

pub fn looks_like_non_romaji_english_latin_text(text: &str) -> bool {
    let profile = get_line_script_profile(text);
    if profile.dominant_script != DominantScript::Latin {
        return false;
    }

    let tokens = tokenize_latin_words(text);
    if tokens.is_empty() {
        return false;
    }

    let lower = text.to_lowercase();
    let romanization = score_romanized_latin_text(text);
    let englishness = score_englishness(text);
    let english_hint_words = [
        "be", "believe", "but", "dream", "dreamt", "i", "leave", "need", "needing", "so", "still",
        "wait", "you", "yet",
    ];
    let hint_matches = tokens
        .iter()
        .filter(|token| english_hint_words.contains(&token.as_str()))
        .count();

    if CONTRACTION_RE
        .get_or_init(|| {
            Regex::new(r"(?i)\b(i'm|you're|we're|it's|i'll|don't|can't)\b")
                .expect("内置静态正则必须可编译")
        })
        .is_match(text)
    {
        return true;
    }

    if tokens.iter().any(|token| token.contains('v')) {
        return true;
    }

    if ENGLISH_DIGRAPH_RE
        .get_or_init(|| Regex::new(r"(th|gh|ph|wh|ck|ee|oo)").expect("内置静态正则必须可编译"))
        .is_match(&lower)
    {
        return romanization < 0.52 || hint_matches > 0;
    }

    if ENGLISH_CONSONANT_RE
        .get_or_init(|| Regex::new(r"(str|scr|dr|st|mp?t)").expect("内置静态正则必须可编译"))
        .is_match(&lower)
    {
        return romanization < 0.52 || hint_matches > 0;
    }

    let has_english_word_ending = tokens.iter().any(|token| {
        token.len() > 1
            && token
                .chars()
                .last()
                .map(|last| {
                    matches!(
                        last,
                        'd' | 't' | 'l' | 'p' | 'm' | 'k' | 'g' | 'f' | 's' | 'z' | 'r'
                    )
                })
                .unwrap_or(false)
    });

    has_english_word_ending && (hint_matches >= 2 || englishness >= romanization + 0.12)
}

pub fn score_englishness(text: &str) -> f64 {
    let tokens = tokenize_latin_words(text);
    if tokens.is_empty() {
        return 0.0;
    }

    let english_hint_words = [
        "a", "all", "am", "and", "are", "be", "care", "do", "for", "had", "have", "hello", "i",
        "in", "is", "it", "know", "love", "me", "my", "not", "of", "on", "that", "the", "there",
        "to", "want", "we", "with", "you", "your",
    ];
    let hint_matches = tokens
        .iter()
        .filter(|token| english_hint_words.contains(&token.as_str()))
        .count() as f64;
    let contraction_bonus = if CONTRACTION_RE
        .get_or_init(|| {
            Regex::new(r"(?i)\b(i'm|you're|we're|it's|i'll|don't|can't)\b")
                .expect("内置静态正则必须可编译")
        })
        .is_match(text)
    {
        0.15
    } else {
        0.0
    };

    clamp01((hint_matches / tokens.len() as f64) * 0.85 + contraction_bonus)
}

pub fn score_romanized_latin_text(text: &str) -> f64 {
    let profile = get_line_script_profile(text);
    if profile.dominant_script != DominantScript::Latin {
        return 0.0;
    }

    let tokens = tokenize_latin_words(text);
    if tokens.is_empty() {
        return 0.0;
    }

    let roman_re = ROMANIZATION_RE.get_or_init(|| Regex::new(
        r"(?i)(shi|chi|tsu?|kyo|ryo|ryu|nya|hya|gya|sha|sya|jya|ja|yeo|gye|sarang|geudae|uri|nani|kimo|kimi|watashi|boku|anata|kara|made|desu|xiang|zh|ch|sh|ang|eng|ing|ong|iao|ian|uan|uang|yuan|yin|ying|xin|meng)",
    ).expect("内置静态正则必须可编译"));
    let roman_pattern_ratio = tokens
        .iter()
        .filter(|token| roman_re.is_match(token))
        .count() as f64
        / tokens.len() as f64;
    let short_token_ratio =
        tokens.iter().filter(|token| token.len() <= 4).count() as f64 / tokens.len() as f64;
    let syllable_ending_ratio = tokens
        .iter()
        .filter(|token| {
            token.ends_with(['a', 'e', 'i', 'o', 'u'])
                || token.ends_with('n')
                || token.ends_with("ng")
        })
        .count() as f64
        / tokens.len() as f64;
    let vowel_ratio = average(
        &tokens
            .iter()
            .map(|token| {
                let vowels = token
                    .chars()
                    .filter(|ch| matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u'))
                    .count() as f64;
                if token.is_empty() {
                    0.0
                } else {
                    vowels / token.len() as f64
                }
            })
            .collect::<Vec<_>>(),
    );
    let token_count_penalty = if tokens.len() == 1 {
        0.25
    } else if tokens.len() == 2 {
        0.1
    } else {
        0.0
    };
    let englishness = score_englishness(text);

    clamp01(
        (roman_pattern_ratio * 0.45)
            + (short_token_ratio * 0.2)
            + (syllable_ending_ratio * if tokens.len() >= 3 { 0.14 } else { 0.06 })
            + (vowel_ratio * 0.22)
            + if tokens.iter().any(|token| token.len() == 1) {
                0.08
            } else {
                0.0
            }
            - token_count_penalty
            - (englishness * 0.62),
    )
}

pub fn score_track_englishness(track: &LyricTrack) -> f64 {
    average(
        &track
            .lines
            .iter()
            .map(|line| score_englishness(&line.text))
            .collect::<Vec<_>>(),
    )
}

pub fn score_track_romanization(track: &LyricTrack) -> f64 {
    average(
        &track
            .lines
            .iter()
            .map(|line| score_romanized_latin_text(&line.text))
            .collect::<Vec<_>>(),
    )
}

pub fn score_track_roles(
    main_track: &LyricTrack,
    candidate_track: &LyricTrack,
    alignment: &TrackAlignment,
) -> TrackRoleScores {
    let role_hint = track_role_hint(candidate_track);
    let englishness = score_track_englishness(candidate_track);
    let romanization = score_track_romanization(candidate_track);

    let mut translation = alignment.weighted_score * 0.6;
    let mut roman = alignment.weighted_score * 0.6;

    if candidate_track.dominant_script != main_track.dominant_script {
        translation += 0.16;
    }
    if candidate_track.dominant_script == DominantScript::Han
        && main_track.dominant_script != DominantScript::Han
    {
        translation += 0.18;
    }
    if candidate_track.dominant_script == DominantScript::Latin && englishness > 0.28 {
        translation += 0.18;
    }
    translation += englishness * 0.22;
    translation -= romanization * 0.3;
    if candidate_track.dominant_script == main_track.dominant_script {
        translation -= 0.18;
    }

    if main_track.dominant_script != DominantScript::Latin
        && candidate_track.dominant_script == DominantScript::Latin
    {
        roman += 0.32;
    } else if main_track.dominant_script == DominantScript::Latin {
        roman -= 0.55;
    } else {
        roman -= 0.15;
    }
    roman += romanization * 0.38;
    roman -= englishness * 0.38;
    if candidate_track.dominant_script != DominantScript::Latin {
        roman -= 0.28;
    }

    if role_hint == Some(LyricTrackRole::Translation) {
        translation += 0.85;
    }
    if role_hint == Some(LyricTrackRole::Romanization) {
        roman += 0.85;
    }

    let has_direct_grouped_pair = alignment.pairs.iter().any(|pair| {
        main_track.lines[pair.main_index].cluster_index.is_some()
            && main_track.lines[pair.main_index].cluster_index
                == candidate_track.lines[pair.aux_index].cluster_index
    });
    if alignment.pairs.len() == 1 && !has_direct_grouped_pair && role_hint.is_none() {
        translation *= 0.5;
        roman *= 0.4;
    }

    TrackRoleScores {
        main: 0.0,
        translation: clamp01(translation),
        romanization: clamp01(roman),
    }
}

pub fn shared_source_origin_match_ratio(
    main_track: &LyricTrack,
    aux_track: &LyricTrack,
    alignment: &TrackAlignment,
    role_source: Option<ClassificationConfidence>,
) -> f64 {
    if alignment.pairs.is_empty() {
        return 0.0;
    }

    let matched_pairs = alignment
        .pairs
        .iter()
        .filter(|pair| {
            let main_line = &main_track.lines[pair.main_index];
            let aux_line = &aux_track.lines[pair.aux_index];
            if role_source.is_some() && aux_line.role_source != role_source {
                return false;
            }

            main_line.source_index.floor() as i64 == aux_line.source_index.floor() as i64
        })
        .count();

    matched_pairs as f64 / alignment.pairs.len() as f64
}

pub fn score_main_track(
    candidate_track: &LyricTrack,
    tracks: &[LyricTrack],
    alignments: &[Vec<TrackAlignment>],
    track_index: usize,
) -> f64 {
    let max_line_count = tracks
        .iter()
        .map(|track| track.lines.len())
        .max()
        .unwrap_or(1) as f64;
    let max_slot = tracks
        .iter()
        .flat_map(|track| track.lines.iter().map(|line| line.slot_index.unwrap_or(0)))
        .max()
        .unwrap_or(0) as f64;
    let role_hint = track_role_hint(candidate_track);
    let average_slot = average(
        &candidate_track
            .lines
            .iter()
            .map(|line| line.slot_index.unwrap_or(0) as f64)
            .collect::<Vec<_>>(),
    );
    let average_source_index = average(
        &candidate_track
            .lines
            .iter()
            .map(|line| line.source_index)
            .collect::<Vec<_>>(),
    );
    let word_coverage = candidate_track
        .lines
        .iter()
        .filter(|line| {
            line.words
                .as_ref()
                .map(|words| !words.is_empty())
                .unwrap_or(false)
        })
        .count() as f64
        / candidate_track.lines.len().max(1) as f64;

    let mut score = 0.0;
    score += (candidate_track.lines.len() as f64 / max_line_count) * 3.0;
    score += word_coverage * 1.4;
    score += if max_slot > 0.0 {
        (1.0 - (average_slot / max_slot)) * 1.2
    } else {
        1.0
    };

    if matches!(
        role_hint,
        Some(LyricTrackRole::Translation | LyricTrackRole::Romanization)
    ) {
        score -= 4.0;
    }

    let has_romanized_latin_sibling = tracks.iter().enumerate().any(|(other_index, track)| {
        if other_index == track_index {
            return false;
        }
        let alignment = &alignments[track_index][other_index];
        alignment.weighted_score >= 0.35
            && track.dominant_script == DominantScript::Latin
            && score_track_romanization(track) >= 0.35
    });
    let has_japanese_like_sibling = tracks.iter().enumerate().any(|(other_index, track)| {
        other_index != track_index
            && alignments[track_index][other_index].weighted_score >= 0.35
            && track_has_japanese_like_lines(track)
    });
    let has_any_romanized_latin_track = tracks.iter().any(|track| {
        track.dominant_script == DominantScript::Latin && score_track_romanization(track) >= 0.35
    });
    let has_any_japanese_like_track = tracks.iter().any(track_has_japanese_like_lines);

    let mut attachment_support = 0.0;
    for (other_index, track) in tracks.iter().enumerate() {
        if other_index == track_index {
            continue;
        }
        let alignment = &alignments[track_index][other_index];
        if alignment.weighted_score < 0.28 {
            continue;
        }
        let role_scores = score_track_roles(candidate_track, track, alignment);
        attachment_support += role_scores.translation.max(role_scores.romanization);
    }
    score += attachment_support.min(3.0);

    score += tracks
        .iter()
        .enumerate()
        .filter(|(other_index, _)| *other_index != track_index)
        .map(|(other_index, track)| {
            let alignment = &alignments[track_index][other_index];
            if alignment.weighted_score < 0.28 {
                0.0
            } else {
                shared_source_origin_match_ratio(
                    candidate_track,
                    track,
                    alignment,
                    Some(ClassificationConfidence::ParserNative),
                ) * 3.2
            }
        })
        .sum::<f64>()
        .min(2.0);

    if candidate_track.dominant_script != DominantScript::Latin && has_romanized_latin_sibling {
        score += 3.2;
    }

    if (has_japanese_like_sibling && has_romanized_latin_sibling)
        || (has_any_japanese_like_track && has_any_romanized_latin_track)
    {
        score += (1.2 - average_slot) * 1.8;
        if track_has_japanese_like_lines(candidate_track) {
            score += 4.8;
        } else if candidate_track.dominant_script == DominantScript::Han {
            score -= 5.2;
            if average_source_index > 1.15 {
                score -= 1.2;
            }
        }
    }

    if candidate_track.dominant_script == DominantScript::Latin
        && score_track_englishness(candidate_track) < 0.28
        && score_track_romanization(candidate_track) >= 0.28
        && tracks.iter().enumerate().any(|(other_index, track)| {
            other_index != track_index
                && alignments[track_index][other_index].weighted_score >= 0.45
                && track.dominant_script != DominantScript::Latin
        })
    {
        score -= 4.2;
    }

    score
}

pub fn track_confidence(role: &LyricTrackRole, scores: &TrackRoleScores) -> f64 {
    match role {
        LyricTrackRole::Main => clamp01(scores.main / 6.0),
        LyricTrackRole::Translation => scores.translation,
        LyricTrackRole::Romanization => scores.romanization,
        LyricTrackRole::Secondary => scores.translation.max(scores.romanization) * 0.7,
        LyricTrackRole::AlternateMain => clamp01(scores.main / 6.0),
        _ => 0.25,
    }
}

pub fn is_han_translation_track(track: &LyricTrack) -> bool {
    track.dominant_script == DominantScript::Han && !track_has_japanese_like_lines(track)
}

pub fn has_han_translation_content(profile: &LineScriptProfile) -> bool {
    profile.han_count > 0 && profile.kana_count == 0 && profile.hangul_count == 0
}

pub fn looks_like_romanization_track(track: &LyricTrack) -> bool {
    track.dominant_script == DominantScript::Latin
        && score_track_romanization(track) >= (score_track_englishness(track) + 0.05).max(0.34)
}

pub fn detect_japanese_with_romaji_translation_template(
    tracks: &[LyricTrack],
    alignments: &[Vec<TrackAlignment>],
) -> Option<LayoutTemplateResolution> {
    let japanese_candidates = tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| track_has_japanese_like_lines(track))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let han_candidates = tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| is_han_translation_track(track))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let latin_candidates = tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| looks_like_romanization_track(track))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();

    let mut best_resolution = None;
    let mut best_score = f64::NEG_INFINITY;

    for japanese_index in japanese_candidates {
        for han_index in &han_candidates {
            if *han_index == japanese_index {
                continue;
            }
            let translation_alignment = &alignments[japanese_index][*han_index];
            if translation_alignment.weighted_score < 0.42 {
                continue;
            }

            for latin_index in &latin_candidates {
                if *latin_index == japanese_index || *latin_index == *han_index {
                    continue;
                }
                let roman_alignment = &alignments[japanese_index][*latin_index];
                if roman_alignment.weighted_score < 0.42 {
                    continue;
                }

                let latin_track = &tracks[*latin_index];
                let score = translation_alignment.weighted_score
                    + roman_alignment.weighted_score
                    + (tracks[japanese_index].lines.len() as f64
                        / latin_track.lines.len().max(1) as f64)
                        .min(1.0)
                    + track_word_coverage(&tracks[japanese_index]) * 0.4
                    + if track_role_hint(latin_track) == Some(LyricTrackRole::Romanization) {
                        0.35
                    } else {
                        0.0
                    };

                if score > best_score {
                    let mut track_roles = vec![None; tracks.len()];
                    track_roles[japanese_index] = Some(LyricTrackRole::Main);
                    track_roles[*han_index] = Some(LyricTrackRole::Translation);
                    track_roles[*latin_index] = Some(LyricTrackRole::Romanization);
                    best_score = score;
                    best_resolution = Some(LayoutTemplateResolution {
                        display_track_index: japanese_index,
                        track_roles,
                    });
                }
            }
        }
    }

    best_resolution
}

pub fn detect_main_with_translation_template(
    tracks: &[LyricTrack],
    alignments: &[Vec<TrackAlignment>],
) -> Option<LayoutTemplateResolution> {
    let translation_candidates = tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| is_han_translation_track(track))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();

    let mut best_resolution = None;
    let mut best_score = f64::NEG_INFINITY;

    for (main_index, main_track) in tracks.iter().enumerate() {
        let has_japanese_like_sibling = tracks.iter().enumerate().any(|(other_index, track)| {
            other_index != main_index
                && alignments[main_index][other_index].weighted_score >= 0.4
                && track_has_japanese_like_lines(track)
        });

        if is_han_translation_track(main_track)
            || (has_japanese_like_sibling && looks_like_romanization_track(main_track))
        {
            continue;
        }

        for translation_index in &translation_candidates {
            if *translation_index == main_index {
                continue;
            }
            let alignment = &alignments[main_index][*translation_index];
            if alignment.weighted_score < 0.42 {
                continue;
            }

            let score = alignment.weighted_score
                + (main_track.lines.len() as f64
                    / tracks[*translation_index].lines.len().max(1) as f64)
                    .min(1.0)
                + track_word_coverage(main_track) * 0.35
                + if track_role_hint(&tracks[*translation_index])
                    == Some(LyricTrackRole::Translation)
                {
                    0.2
                } else {
                    0.0
                };

            if score > best_score {
                let mut track_roles = vec![None; tracks.len()];
                track_roles[main_index] = Some(LyricTrackRole::Main);
                track_roles[*translation_index] = Some(LyricTrackRole::Translation);
                best_score = score;
                best_resolution = Some(LayoutTemplateResolution {
                    display_track_index: main_index,
                    track_roles,
                });
            }
        }
    }

    best_resolution
}

pub fn detect_layout_template(
    tracks: &[LyricTrack],
    alignments: &[Vec<TrackAlignment>],
) -> Option<LayoutTemplateResolution> {
    if tracks.is_empty() {
        return None;
    }

    if tracks.len() == 1 {
        return Some(LayoutTemplateResolution {
            display_track_index: 0,
            track_roles: vec![Some(LyricTrackRole::Main)],
        });
    }

    detect_japanese_with_romaji_translation_template(tracks, alignments)
        .or_else(|| detect_main_with_translation_template(tracks, alignments))
}

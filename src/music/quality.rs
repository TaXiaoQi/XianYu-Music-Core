//! 音质档位单点数据源：梯子顺序、别名、降级映射、尝试序列生成。
//!
//! 从三端实现统一抽取（行为以 Mobile `plugin_engine_quality.dart` 与
//! Watch `plugin_engine.dart` / `baka_plugin_manager.dart` 为准）：
//! - Mobile: `pluginQualityLadder` / `pluginQualityAliases` / `_mfQualityOrder`
//!   / `_pluginMusicFreeNativeCandidates` / `baka_plugin_manager._legacyQuality`
//! - Watch: `_qualityLadder` / `_qualityAliases` / `_qualityCandidates`
//! 纯数据 + 纯函数，不做任何探测（probe）。

/// 音质梯子（从低到高）。`mgg` 为内部规范键，传给插件前经
/// [`quality_key_to_plugin_string`] 转成 `96k`。
pub const QUALITY_LADDER: [&str; 14] = [
    "mgg",
    "128k",
    "192k",
    "320k",
    "flac",
    "flac24bit",
    "hires",
    "vinyl",
    "dolby",
    "dts",
    "atmos",
    "atmos_plus",
    "atmos_pro",
    "master",
];

/// 别名表：非规范键 → 梯子规范键（含 atmospro/galaxy916→atmos_pro 等）。
pub const QUALITY_ALIASES: [(&str, &str); 36] = [
    ("96k", "mgg"),
    ("ogg96", "mgg"),
    ("mgg", "mgg"),
    ("128", "128k"),
    ("128k", "128k"),
    ("192", "192k"),
    ("192k", "192k"),
    ("ogg192", "192k"),
    ("320", "320k"),
    ("320k", "320k"),
    ("ogg320", "320k"),
    ("exhigh", "320k"),
    ("flac", "flac"),
    ("sq", "flac"),
    ("super", "flac"),
    ("lossless", "flac"),
    ("flac24", "flac24bit"),
    ("24bit", "flac24bit"),
    ("24bits", "flac24bit"),
    ("24_bit", "flac24bit"),
    ("flac24bit", "flac24bit"),
    ("hires", "hires"),
    ("hi-res", "hires"),
    ("hi_res", "hires"),
    ("hr", "hires"),
    ("vinyl", "vinyl"),
    ("dolby", "dolby"),
    ("dts", "dts"),
    ("atmos", "atmos"),
    ("galaxy", "atmos"),
    ("atmosplus", "atmos_plus"),
    ("atmos_plus", "atmos_plus"),
    ("atmos+", "atmos_plus"),
    ("galaxy51", "atmos_plus"),
    ("atmospro", "atmos_pro"),
    ("atmos_pro", "atmos_pro"),
];

/// 别名表中的 galaxy916→atmos_pro 在数组字面量外补齐（保持与 Dart 表逐项一致）。
const EXTRA_ALIASES: [(&str, &str); 2] = [("galaxy916", "atmos_pro"), ("master", "master")];

/// MusicFree 音质档位顺序（low/standard/high/super）。
pub const MF_QUALITY_ORDER: [&str; 4] = ["low", "standard", "high", "super"];

/// 音质尝试策略（对应 Watch `baka_plugin_manager._qualityCandidates` 的
/// fallback 参数：'lower' / 'higher' / 'pause'）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityFallbackPolicy {
    /// 从 preferred 向低档尝试（默认）。
    Lower,
    /// 从 preferred 向高档尝试。
    Higher,
    /// 只尝试 preferred 本身，失败即暂停。
    Pause,
}

impl QualityFallbackPolicy {
    /// 解析各端传入的策略字符串；未知值按 Lower 处理（对齐 Dart else 分支）。
    pub fn parse(s: &str) -> Self {
        match s {
            "higher" => Self::Higher,
            "pause" => Self::Pause,
            _ => Self::Lower,
        }
    }
}

/// 梯子顺序（从低到高）。
pub fn quality_ladder() -> &'static [&'static str] {
    &QUALITY_LADDER
}

/// 别名表（非规范键 → 规范键），按表内顺序返回。
pub fn quality_aliases() -> &'static [(&'static str, &'static str)] {
    // EXTRA_ALIASES 中的两项在 Dart 表中位于末尾，顺序一致。
    const ALL: [(&str, &str); QUALITY_ALIASES.len() + EXTRA_ALIASES.len()] = {
        let mut all = [("", ""); QUALITY_ALIASES.len() + EXTRA_ALIASES.len()];
        let mut i = 0;
        while i < QUALITY_ALIASES.len() {
            all[i] = QUALITY_ALIASES[i];
            i += 1;
        }
        let mut j = 0;
        while j < EXTRA_ALIASES.len() {
            all[i + j] = EXTRA_ALIASES[j];
            j += 1;
        }
        all
    };
    &ALL
}

/// 输入规范化：trim + 小写 + 去空白 + `-`→`_`，再查梯子/别名。
/// 对齐 Dart `_pluginNormalizeQualityKey`（非字符串输入各端调用前已排除）。
pub fn normalize_quality_key(raw: &str) -> Option<&'static str> {
    // Dart replaceAll(r'\s+', '')：删除全部空白；'-' → '_'
    let mut normalized = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_whitespace() {
            continue;
        }
        normalized.push(if lower == '-' { '_' } else { lower });
    }
    if normalized.is_empty() {
        return None;
    }
    if QUALITY_LADDER.contains(&normalized.as_str()) {
        // 所有梯子键均为 'static 字面量，可安全提升生命周期
        return Some(
            QUALITY_LADDER
                .iter()
                .find(|k| **k == normalized)
                .copied()
                .unwrap(),
        );
    }
    quality_aliases()
        .iter()
        .find(|(k, _)| *k == normalized)
        .map(|(_, v)| *v)
}

/// 内部规范键 → 插件字符串：`mgg` → `96k`，其余原样。
pub fn quality_key_to_plugin_string(q: &str) -> &str {
    if q == "mgg" {
        "96k"
    } else {
        q
    }
}

/// 是否无损及以上（梯子中位于 `flac` 及之后）。
pub fn is_lossless(q: &str) -> bool {
    match (
        QUALITY_LADDER.iter().position(|&x| x == q),
        QUALITY_LADDER.iter().position(|&x| x == "flac"),
    ) {
        (Some(i), Some(f)) => i >= f,
        _ => false,
    }
}

/// 梯子排名 → MusicFree 档位（对齐 `_pluginQualityKeyToMfQuality`）。
/// 未知键返回 `standard`。
pub fn quality_key_to_mf_quality(q: &str) -> &'static str {
    match QUALITY_LADDER.iter().position(|&x| x == q) {
        None => "standard",
        Some(rank) if rank >= 5 => "super",
        Some(4) => "high",
        Some(3) => "standard",
        Some(_) => "low",
    }
}

/// Baka 插件 legacy 音质降级映射（对齐 `baka_plugin_manager._legacyQuality`）：
/// mgg/128k→low，192k→standard，320k→high，flac 及以上（含 dts/atmos_pro/master
/// 等）→super；未知键返回 None。
pub fn baka_to_mf_quality(q: &str) -> Option<&'static str> {
    match q {
        "mgg" | "128k" => Some("low"),
        "192k" => Some("standard"),
        "320k" => Some("high"),
        "flac" | "flac24bit" | "hires" | "vinyl" | "dolby" | "dts" | "atmos" | "atmos_plus"
        | "atmos_pro" | "master" => Some("super"),
        _ => None,
    }
}

/// 生成插件原生音质尝试序列（纯函数，不做探测）。
/// 对齐 Watch `baka_plugin_manager._qualityCandidates`：
/// - `Pause`：只含 preferred；
/// - `Higher`：从 preferred 沿梯子向高遍历；
/// - `Lower`（默认）：从 preferred 沿梯子向低遍历；
/// - preferred 不在梯子内时只含 preferred 本身；
/// - `declared_keys` 非空时按插件声明键过滤（过滤后为空则保留原序列）；
/// - `declared_keys` 为空时补一个相邻档位（higher 取高一档，否则低一档）。
pub fn quality_candidates(
    preferred: &str,
    policy: QualityFallbackPolicy,
    declared_keys: &[&str],
) -> Vec<String> {
    let ladder = &QUALITY_LADDER;
    let mut native: Vec<String> = Vec::new();
    let add = |qk: &str, native: &mut Vec<String>| {
        if !native.iter().any(|x| x == qk) {
            native.push(qk.to_string());
        }
    };

    match policy {
        QualityFallbackPolicy::Pause => add(preferred, &mut native),
        QualityFallbackPolicy::Higher => match ladder.iter().position(|&x| x == preferred) {
            Some(start) => {
                for qk in &ladder[start..] {
                    add(qk, &mut native);
                }
            }
            None => add(preferred, &mut native),
        },
        QualityFallbackPolicy::Lower => {
            let ladder_desc: Vec<&str> = ladder.iter().rev().copied().collect();
            match ladder_desc.iter().position(|&x| x == preferred) {
                Some(start) => {
                    for qk in &ladder_desc[start..] {
                        add(qk, &mut native);
                    }
                }
                None => add(preferred, &mut native),
            }
        }
    }

    if !declared_keys.is_empty() {
        let filtered: Vec<String> = native
            .iter()
            .filter(|c| declared_keys.contains(&c.as_str()))
            .cloned()
            .collect();
        if !filtered.is_empty() {
            return filtered;
        }
        return native;
    }

    // declared 为空：补相邻档位（higher 取高一档，否则低一档，含 pause）
    if let Some(idx) = ladder.iter().position(|&x| x == preferred) {
        let adj = match policy {
            QualityFallbackPolicy::Higher => ladder.get(idx + 1).copied(),
            _ => {
                if idx > 0 {
                    Some(ladder[idx - 1])
                } else {
                    None
                }
            }
        };
        if let Some(adj) = adj {
            add(adj, &mut native);
        }
    }
    native
}

/// 生成 MusicFree 档位尝试序列（对齐 Mobile `_pluginMusicFreeQualityCandidates`）：
/// - `Pause`：只含 preferred 映射出的 base 档；
/// - 其余：base 档起向高遍历到底，再从 base 向低遍历。
pub fn mf_quality_candidates(preferred: &str, policy: QualityFallbackPolicy) -> Vec<&'static str> {
    let base_mf = quality_key_to_mf_quality(preferred);
    if policy == QualityFallbackPolicy::Pause {
        return vec![base_mf];
    }
    let base_idx = MF_QUALITY_ORDER
        .iter()
        .position(|&x| x == base_mf)
        .unwrap_or(1);
    let mut order = vec![base_mf];
    for i in base_idx + 1..MF_QUALITY_ORDER.len() {
        order.push(MF_QUALITY_ORDER[i]);
    }
    let mut i = base_idx;
    while i > 0 {
        i -= 1;
        order.push(MF_QUALITY_ORDER[i]);
    }
    order
}

/// 生成 MusicFree 插件原生音质候选序列（纯函数，不做探测）。
/// 对齐 Mobile `_pluginMusicFreeNativeCandidates`，与 Watch 版
/// [`quality_candidates`] 的差异点：
/// - 无损档位后插入 `super`（Dart `_pluginIsLossless` 分支）；
/// - `declared_keys` 非空时对候选先经 [`normalize_quality_key`] 归一再与
///   声明键比对（因此 `super`/`96k` 等插件串也能命中声明表）；
///   过滤后为空则回退原序列；
/// - `declared_keys` 为空时只取首个候选（Dart `take(1)`，不补相邻档位）。
pub fn mf_native_candidates(
    preferred: &str,
    policy: QualityFallbackPolicy,
    declared_keys: &[&str],
) -> Vec<String> {
    let ladder = &QUALITY_LADDER;
    let ladder_desc: Vec<&str> = ladder.iter().rev().copied().collect();
    let mut seen: Vec<String> = Vec::new();
    let mut candidates: Vec<String> = Vec::new();
    let add = |qk: &str, seen: &mut Vec<String>, candidates: &mut Vec<String>| {
        let plugin_q = quality_key_to_plugin_string(qk).to_string();
        if !seen.contains(&plugin_q) {
            seen.push(plugin_q.clone());
            candidates.push(plugin_q);
        }
        if is_lossless(qk) && !seen.iter().any(|x| x == "super") {
            seen.push("super".to_string());
            candidates.push("super".to_string());
        }
    };

    match policy {
        QualityFallbackPolicy::Pause => add(preferred, &mut seen, &mut candidates),
        QualityFallbackPolicy::Higher => match ladder.iter().position(|&x| x == preferred) {
            Some(start) => {
                for qk in &ladder[start..] {
                    add(qk, &mut seen, &mut candidates);
                }
            }
            None => add(preferred, &mut seen, &mut candidates),
        },
        QualityFallbackPolicy::Lower => match ladder_desc.iter().position(|&x| x == preferred) {
            Some(start) => {
                for qk in &ladder_desc[start..] {
                    add(qk, &mut seen, &mut candidates);
                }
            }
            None => add(preferred, &mut seen, &mut candidates),
        },
    }

    if !declared_keys.is_empty() {
        let filtered: Vec<String> = candidates
            .iter()
            .filter(|c| {
                normalize_quality_key(c)
                    .map(|norm| declared_keys.contains(&norm))
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        if !filtered.is_empty() {
            return filtered;
        }
    }
    candidates.into_iter().take(1).collect()
}

#[cfg(test)]
#[path = "quality_tests.rs"]
mod tests;

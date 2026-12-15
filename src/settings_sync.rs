//! 设置分节 LWW 合并（移植自 Desktop `src/services/domain/settingsSync.ts` 的
//! `mergeSettingsBySection`，并与 Mobile `sync_provider.settings.dart` 的手写循环对齐）。
//!
//! 语义（严格按桌面实现）：
//! - `cloud_ts[key] > local_ts[key]` 且云端 payload 含该分节 → 采纳云端分节，记入 `cloud_won_keys`；
//! - 否则保持本端值；若 `local_ts > cloud_ts` 记入 `local_won_keys`（待上传云端）；
//! - 持平（`cts == lts`）保持本端值，不记入任何一侧；
//! - 时间戳缺失按 0 处理（全新设备优先采纳云端，旧数据不反覆盖云端）；
//! - 云端 payload 缺失该分节时不采纳云端，即使时间戳更大。

use serde_json::{Map, Value, json};

/// 合并结果：`merged` 为合并后的完整设置（本端为基底，云端较新分节已替换），
/// `merged_ts` 为合并后各分节的时间戳账本（section → 毫秒）。
#[derive(Debug, Clone, PartialEq)]
pub struct MergedSettings {
    pub merged: Value,
    pub cloud_won_keys: Vec<String>,
    pub local_won_keys: Vec<String>,
    pub merged_ts: Value,
}

/// 读取时间戳账本中某分节的毫秒值；缺失或非数字按 0 处理。
fn ts_of(table: &Value, key: &str) -> i64 {
    table
        .get(key)
        .and_then(Value::as_i64)
        .or_else(|| table.get(key).and_then(Value::as_f64).map(|f| f as i64))
        .unwrap_or(0)
}

/// 按分节 LWW 合并本地与云端设置。
///
/// `section_keys` 为参与同步的分节键集合（桌面端由 `isSyncableSettingSection`
/// 过滤得到，此处由调用方传入）；两端时间戳账本为 `{ 分节: 毫秒 }` JSON 对象。
pub fn merge_settings_by_section(
    local_ts: &Value,
    cloud_ts: &Value,
    local_payload: &Value,
    cloud_payload: &Value,
    section_keys: &[&str],
) -> MergedSettings {
    let mut merged_map: Map<String, Value> = match local_payload {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    let mut cloud_won_keys = Vec::new();
    let mut local_won_keys = Vec::new();
    let mut merged_ts_map = Map::new();

    for key in section_keys {
        let cts = ts_of(cloud_ts, key);
        let lts = ts_of(local_ts, key);
        let cloud_has = cloud_payload.get(*key).is_some_and(|v| !v.is_null());
        if cts > lts && cloud_has {
            merged_map.insert((*key).to_string(), cloud_payload[*key].clone());
            merged_ts_map.insert((*key).to_string(), Value::from(cts));
            cloud_won_keys.push((*key).to_string());
        } else {
            merged_ts_map.insert((*key).to_string(), Value::from(lts));
            if lts > cts {
                local_won_keys.push((*key).to_string());
            }
        }
    }

    MergedSettings {
        merged: Value::Object(merged_map),
        cloud_won_keys,
        local_won_keys,
        merged_ts: Value::Object(merged_ts_map),
    }
}

// ==================== 设置键 → 分节映射 + LWW 账本写入语义（三端单点） ====================
//
// 两端原表比对结论（差异清单见 tests 内嵌夹具注释）：
// - 桌面 sectionChangeTracker.ts：分节 = AppSettings 顶层字段键（identity），
//   仅设备本地排除 ['upload','organizeRoot']，无公共/平台两层路由；
// - Mobile account_api.dart：三层模型（公共 12 canonical 键 + 平台层
//   15 扁平 + audio 嵌套分节 + mobileExtras 嵌套分节）+ 设备本地 12 键排除；
// - 冲突以桌面为准（identity 为默认映射），覆盖面更大者为准（三层模型保留）。

/// 公共层 canonical 键 v1（来源：Mobile/Watch `kCommonSettingKeys`，桌面可部分接入）。
/// 单位规范：lyricOffsetMs 毫秒、lyricFontSize 0-3 档、onlineQuality 枚举字符串。
pub const COMMON_SETTING_KEYS: &[&str] = &[
    "volume",
    "playMode",
    "keepScreenOn",
    "onlineQuality",
    "libraryMinDurationSeconds",
    "libraryMinFileSizeMb",
    "showLyricsTranslation",
    "lyricFontSize",
    "lyricOffsetMs",
    "streamCacheSizeMB",
    "autoResumeAfterInterruption",
    "showRealQualitySizes",
];

/// 设备本地键（值随端不同，不参与同步，不戳任何分节账本）。
/// 并集来源（两份原表逐键合并）：
/// - 桌面 `SETTINGS_DEVICE_LOCAL_KEYS`：upload、organizeRoot；
/// - Mobile `_mobileExtrasCodec` 注释设备本地清单：lastTab、customBackground、
///   downloadPath、lyricFontName、lyricFontPath、usbExclusiveDeviceId、
///   floatingLyricsX、floatingLyricsY、appLockEnabled、scanFormats、
///   watchLinkCloudKey、watchLinkAskGranted。
pub const DEVICE_LOCAL_KEYS: &[&str] = &[
    // 桌面
    "upload",
    "organizeRoot",
    // Mobile
    "lastTab",
    "customBackground",
    "downloadPath",
    "lyricFontName",
    "lyricFontPath",
    "usbExclusiveDeviceId",
    "floatingLyricsX",
    "floatingLyricsY",
    "appLockEnabled",
    "scanFormats",
    "watchLinkCloudKey",
    "watchLinkAskGranted",
];

/// Mobile 平台层 `audio` 嵌套分节聚合的播放引擎字段（对齐 settingsToSyncMap.audio）。
pub const AUDIO_SECTION_FIELDS: &[&str] = &[
    "crossfadeEnabled",
    "crossfadeSeconds",
    "gaplessEnabled",
    "skipSilenceEnabled",
    "skipSilenceThresholdDb",
    "skipSilenceKeepMs",
];

/// Mobile 平台层 `mobileExtras` 嵌套分节聚合的扩展字段
/// （对齐 account_api.dart `_mobileExtrasCodec` 全部键，97 项）。
pub const MOBILE_EXTRAS_FIELDS: &[&str] = &[
    "enableScrollToTopButton",
    "showLyricsRomaji",
    "lyricBlur",
    "songClickAction",
    "enablePredictiveBack",
    "language",
    "listSize",
    "fontSize",
    "uiScaleIndex",
    "uiScaleUnified",
    "uiScaleIndexLandscape",
    "hapticStrength",
    "performanceMode",
    "updateCheckMode",
    "liquidGlass",
    "playerLiquidGlass",
    "playerFlowingBackground",
    "frostedGlass",
    "frostedGlassLevel",
    "liquidGlassQuality",
    "playerStyle",
    "immersiveCover",
    "floatingNavBar",
    "floatingSearchBar",
    "navShowPlugins",
    "navOrderPortrait",
    "navOrderLandscape",
    "navBarPosition",
    "pageTransitionStyle",
    "landscapeTransitionEnabled",
    "sideBarExpandDirection",
    "landscapeAutoHideChrome",
    "landscapeTapToHideChrome",
    "landscapeBarSize",
    "miniBarLockPortrait",
    "miniBarLockLandscape",
    "lyricAlignment",
    "floatingLyricsEnabled",
    "floatingLyricsLocked",
    "floatingLyricsTextColor",
    "floatingLyricsUnplayedColor",
    "lyricsPlayedColor",
    "lyricsUnplayedColor",
    "floatingLyricsOpacity",
    "floatingLyricsFontScale",
    "floatingLyricsSecondaryScale",
    "floatingLyricsShowTranslation",
    "floatingLyricsShowNextLine",
    "floatingLyricsShowRomanization",
    "floatingLyricsShowBackground",
    "floatingLyricsHideWhenPaused",
    "floatingLyricsHideInLandscape",
    "floatingLyricsWidthPercent",
    "floatingLyricsUseLyricFont",
    "statusBarLyricsEnabled",
    "bluetoothLyricsEnabled",
    "bluetoothLyricsAutoEnabled",
    "bluetoothAutoResumeEnabled",
    "autoPlayOnLaunch",
    "simultaneousPlaybackEnabled",
    "usbExclusiveOutput",
    "dspEngineEnabled",
    "bitPerfectOutput",
    "dsdNativePassthrough",
    "honorHiResEnabled",
    "volumeBalanceEnabled",
    "volumeBalanceGainOffsetDb",
    "volumeBalancePreventClipping",
    "onlineFailureBehavior",
    "onlineQualityFallbackBehavior",
    "preferredOnlineSource",
    "showRealSourceName",
    "downloadConcurrency",
    "overwriteExisting",
    "downloadFileNameStyle",
    "embedDownloadMetadata",
    "embedDownloadLyrics",
    "embedDownloadCover",
    "downloadBehavior",
    "downloadQualityFallbackBehavior",
    "onlineDefaultMvQuality",
    "onlineMvQualityFallbackBehavior",
    "downloadMvQuality",
    "downloadMvQualityFallbackBehavior",
    "keepSourceFilename",
    "downloadLyricsFormat",
    "downloadLyricsStyle",
    "shareLinkValidityMinutes",
    "dlnaRendererEnabled",
    "dlnaRendererName",
    "watchLinkageEnabled",
    "watchLinkTransferMode",
    "watchLinkAutoTransfer",
    "watchLinkAskDate",
    "watchLinkCloudEnabled",
];

/// 显式非 identity 映射（canonical 重命名）：Mobile Dart 字段 onlineDefaultQuality
/// 上云用 canonical 键 onlineQuality（对齐 commonSettingsToSyncMap）。
pub const CANONICAL_RENAMES: &[(&str, &str)] = &[("onlineDefaultQuality", "onlineQuality")];

fn is_device_local_setting_key(key: &str) -> bool {
    DEVICE_LOCAL_KEYS.contains(&key)
}

/// 公共层 / 平台层 / 设备本地 三层路由（Mobile 账本分流语义单点）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingSectionLayer {
    /// 公共层 settings_common.json（canonical 键逐字段 LWW）
    Common,
    /// 平台层 settings_<platform>.json（端内多设备同步）
    Platform,
    /// 设备本地，不同步
    DeviceLocal,
}

/// 设置键的账本层路由：公共 canonical 键 → Common，设备本地键 → DeviceLocal，
/// 其余 → Platform（桌面单层账本即 Platform 语义）。
pub fn section_ledger_layer(key: &str) -> SettingSectionLayer {
    if is_device_local_setting_key(key) {
        SettingSectionLayer::DeviceLocal
    } else if COMMON_SETTING_KEYS.contains(&key) {
        SettingSectionLayer::Common
    } else {
        SettingSectionLayer::Platform
    }
}

/// 设置键 → 受影响分节列表（LWW 账本打点单点映射）。
///
/// 语义（合并两端原表，冲突以桌面 identity 为准）：
/// - 设备本地键 → `[]`（不戳任何账本）；
/// - canonical 重命名 → `["onlineQuality"]`；
/// - `audio` 聚合字段（Mobile 播放引擎 6 字段）→ `["audio"]`；
/// - `mobileExtras` 聚合字段（Mobile 扩展设置 97 字段）→ `["mobileExtras"]`；
/// - 其余键 → `[key]`（identity：分节 = 设置键本身，桌面语义）。
pub fn section_affected<'a>(key: &'a str) -> Vec<&'a str> {
    if is_device_local_setting_key(key) {
        return Vec::new();
    }
    if let Some((_, canonical)) = CANONICAL_RENAMES.iter().find(|(from, _)| *from == key) {
        return vec![*canonical];
    }
    if AUDIO_SECTION_FIELDS.contains(&key) {
        return vec!["audio"];
    }
    if MOBILE_EXTRAS_FIELDS.contains(&key) {
        return vec!["mobileExtras"];
    }
    vec![key]
}

/// LWW 账本写入语义（何时戳单分节 / 多分节 / 全分节）。
///
/// - `None`：设备本地键，任何路径都不戳账本；
/// - `Sections`：单键变更按 [`section_affected`] 展开（通常单分节；
///   Mobile 聚合字段如 crossfadeEnabled → ["audio"] 也是单分节，聚合展开
///   保留多分节能力以支持未来跨分节字段）；
/// - `All`：全分节统一打点，仅由调用方在「整机恢复 / 保留本地整体上传 /
///   公共层首次入网重打点」路径显式触发（对应桌面 `buildFullSectionTs` 与
///   Mobile `buildFullSettingsSectionTs`）；单键变更永远不会产生 `All`，
///   避免一次小改动把全部分节标成新改、反向覆盖其他端。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LedgerWriteScope {
    None,
    Sections(Vec<String>),
    All,
}

/// 单键变更的账本打点范围。
pub fn ledger_write_scope(key: &str) -> LedgerWriteScope {
    let sections = section_affected(key);
    if sections.is_empty() {
        LedgerWriteScope::None
    } else {
        LedgerWriteScope::Sections(sections.into_iter().map(String::from).collect())
    }
}

/// 全分节时间戳（本端时刻）打点键序：All 语义的可同步分节清单，
/// 调用方在整机恢复 / 保留本地 / 首入网重打点路径遍历使用
/// （对齐桌面 buildFullSectionTs 的 isSyncableSettingSection 过滤）。
pub fn full_stamp_section_keys<'a>(section_keys: &'a [&'a str]) -> Vec<&'a str> {
    section_keys
        .iter()
        .copied()
        .filter(|k| !is_device_local_setting_key(k))
        .collect()
}

/// 全表 JSON 导出（供端侧一次性消费 / fixture 锁）。
pub fn section_affected_table_json() -> String {
    let build = |key: &str| {
        json!({
            "key": key,
            "sections": section_affected(key),
            "layer": match section_ledger_layer(key) {
                SettingSectionLayer::Common => "common",
                SettingSectionLayer::Platform => "platform",
                SettingSectionLayer::DeviceLocal => "deviceLocal",
            },
            "scope": match ledger_write_scope(key) {
                LedgerWriteScope::None => "none",
                LedgerWriteScope::Sections(_) => "sections",
                LedgerWriteScope::All => "all",
            },
        })
    };
    let keys: Vec<&str> = ["theme", "sidebar", "footerLayout", "topBarLayout", "audio", "mobileExtras", "onlineDefaultQuality"]
        .into_iter()
        .chain(COMMON_SETTING_KEYS.iter().copied())
        .chain(AUDIO_SECTION_FIELDS.iter().copied())
        .chain(MOBILE_EXTRAS_FIELDS.iter().copied())
        .chain(DEVICE_LOCAL_KEYS.iter().copied())
        .chain(std::iter::once("__unknown_key__"))
        .collect();
    json!({
        "source": "XianYu-Music-Core src/settings_sync.rs section_affected（设置键→分节映射 + LWW 账本写入语义单点）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test core_fixtures；随后复制到桌面 fixtures/core/ 与移动端 test/fixtures/core/",
        "common_keys": COMMON_SETTING_KEYS,
        "device_local_keys": DEVICE_LOCAL_KEYS,
        "audio_section_fields": AUDIO_SECTION_FIELDS,
        "mobile_extras_fields": MOBILE_EXTRAS_FIELDS,
        "canonical_renames": CANONICAL_RENAMES,
        "vectors": keys.iter().map(|k| build(k)).collect::<Vec<_>>(),
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: &Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn 云端较新分节采纳云端() {
        let local = json!({"theme": "dark", "volume": 0.5});
        let cloud = json!({"theme": "light", "volume": 0.8, "playMode": 1});
        let keys = ["theme", "volume", "playMode"];
        let r = merge_settings_by_section(
            &json!({"theme": 100, "volume": 200}),
            &json!({"theme": 300, "volume": 50}),
            &local,
            &cloud,
            &keys,
        );
        // 桌面语义：merged 以本端为基底，持平的云端独有分节不进入 merged，
        // 但时间戳账本仍为其建项
        assert_eq!(
            r.merged,
            json!({"theme": "light", "volume": 0.5}),
            "持平的云端独有分节不进入 merged，但 merged_ts 有账目"
        );
        assert_eq!(
            obj(&r.merged_ts),
            obj(&json!({"theme": 300, "volume": 200, "playMode": 0}))
        );
        assert_eq!(r.cloud_won_keys, vec!["theme".to_string()]);
        assert_eq!(r.local_won_keys, vec!["volume".to_string()]);
    }

    #[test]
    fn 持平保持本端值() {
        let local = json!({"theme": "dark"});
        let cloud = json!({"theme": "light"});
        let r = merge_settings_by_section(
            &json!({"theme": 100}),
            &json!({"theme": 100}),
            &local,
            &cloud,
            &["theme"],
        );
        assert_eq!(r.merged["theme"], "dark");
        assert!(r.cloud_won_keys.is_empty());
        assert!(r.local_won_keys.is_empty());
        assert_eq!(r.merged_ts["theme"], 100);
    }

    #[test]
    fn 缺失时间戳按0处理_全新设备采纳云端() {
        let local = json!({"theme": "dark"});
        let cloud = json!({"theme": "light"});
        // 本地无账本、云端有分节账本 → 云端较新
        let r = merge_settings_by_section(
            &json!({}),
            &json!({"theme": 999}),
            &local,
            &cloud,
            &["theme"],
        );
        assert_eq!(r.cloud_won_keys, vec!["theme".to_string()]);
        assert_eq!(r.merged["theme"], "light");
        // 双方都缺失 → 都按 0，持平保持本端（旧数据不反覆盖云端）
        let r2 = merge_settings_by_section(&json!({}), &json!({}), &local, &cloud, &["theme"]);
        assert_eq!(r2.merged["theme"], "dark");
        assert!(r2.cloud_won_keys.is_empty());
        assert_eq!(r2.merged_ts["theme"], 0);
    }

    #[test]
    fn 云端载荷缺失分节时不采纳云端() {
        let local = json!({"theme": "dark"});
        let cloud = json!({});
        let r = merge_settings_by_section(
            &json!({"theme": 100}),
            &json!({"theme": 999}),
            &local,
            &cloud,
            &["theme"],
        );
        assert_eq!(r.merged["theme"], "dark");
        // 时间戳账本记本端 lts（桌面 else 分支 mergedSectionTs[key] = lts）
        assert_eq!(r.merged_ts["theme"], 100);
        assert!(r.cloud_won_keys.is_empty());
        assert!(r.local_won_keys.is_empty());
    }

    #[test]
    fn 云端空值分节视为缺失() {
        let local = json!({"theme": "dark"});
        let cloud = json!({"theme": null});
        let r = merge_settings_by_section(
            &json!({"theme": 100}),
            &json!({"theme": 999}),
            &local,
            &cloud,
            &["theme"],
        );
        assert_eq!(r.merged["theme"], "dark");
    }

    #[test]
    fn 本地较新整体待上传() {
        let local = json!({"theme": "dark", "volume": 0.9});
        let cloud = json!({"theme": "light", "volume": 0.1});
        let r = merge_settings_by_section(
            &json!({"theme": 500, "volume": 600}),
            &json!({"theme": 100, "volume": 100}),
            &local,
            &cloud,
            &["theme", "volume"],
        );
        assert_eq!(r.merged, local);
        assert_eq!(
            r.local_won_keys,
            vec!["theme".to_string(), "volume".to_string()]
        );
        assert!(r.cloud_won_keys.is_empty());
        assert_eq!(obj(&r.merged_ts), obj(&json!({"theme": 500, "volume": 600})));
    }

    // ==================== 设置键→分节映射 单测 ====================
    //
    // 内嵌夹具：两端原表逐键拷贝（再生成/改动时以各端源文件为准同步）。
    // TS 原表：XianYu-Music-Desktop/src/features/settings/sectionChangeTracker.ts
    //   SETTINGS_DEVICE_LOCAL_KEYS = ['upload', 'organizeRoot']（其余键 identity）。
    // Dart 原表：XianYu-Music-Mobile/lib/src/auth/account_api.dart
    //   kCommonSettingKeys（12）、_mobileExtrasCodec 注释设备本地清单（12）、
    //   settingsToSyncMap.audio 聚合（6）、_mobileExtrasCodec 全键（97）。

    /// TS 原表：设备本地键（桌面）
    const TS_DEVICE_LOCAL: &[&str] = &["upload", "organizeRoot"];
    /// Dart 原表：公共 canonical 键（Mobile/Watch kCommonSettingKeys）
    const DART_COMMON_KEYS: &[&str] = &[
        "volume",
        "playMode",
        "keepScreenOn",
        "onlineQuality",
        "libraryMinDurationSeconds",
        "libraryMinFileSizeMb",
        "showLyricsTranslation",
        "lyricFontSize",
        "lyricOffsetMs",
        "streamCacheSizeMB",
        "autoResumeAfterInterruption",
        "showRealQualitySizes",
    ];
    /// Dart 原表：设备本地键（_mobileExtrasCodec 注释清单）
    const DART_DEVICE_LOCAL: &[&str] = &[
        "lastTab",
        "customBackground",
        "downloadPath",
        "lyricFontName",
        "lyricFontPath",
        "usbExclusiveDeviceId",
        "floatingLyricsX",
        "floatingLyricsY",
        "appLockEnabled",
        "scanFormats",
        "watchLinkCloudKey",
        "watchLinkAskGranted",
    ];
    /// Dart 原表：audio 聚合字段（settingsToSyncMap.audio）
    const DART_AUDIO_FIELDS: &[&str] = &[
        "crossfadeEnabled",
        "crossfadeSeconds",
        "gaplessEnabled",
        "skipSilenceEnabled",
        "skipSilenceThresholdDb",
        "skipSilenceKeepMs",
    ];
    /// Dart 原表：mobileExtras 聚合字段（_mobileExtrasCodec 全键）
    const DART_MOBILE_EXTRAS: &[&str] = &[
        "enableScrollToTopButton",
        "showLyricsRomaji",
        "lyricBlur",
        "songClickAction",
        "enablePredictiveBack",
        "language",
        "listSize",
        "fontSize",
        "uiScaleIndex",
        "uiScaleUnified",
        "uiScaleIndexLandscape",
        "hapticStrength",
        "performanceMode",
        "updateCheckMode",
        "liquidGlass",
        "playerLiquidGlass",
        "playerFlowingBackground",
        "frostedGlass",
        "frostedGlassLevel",
        "liquidGlassQuality",
        "playerStyle",
        "immersiveCover",
        "floatingNavBar",
        "floatingSearchBar",
        "navShowPlugins",
        "navOrderPortrait",
        "navOrderLandscape",
        "navBarPosition",
        "pageTransitionStyle",
        "landscapeTransitionEnabled",
        "sideBarExpandDirection",
        "landscapeAutoHideChrome",
        "landscapeTapToHideChrome",
        "landscapeBarSize",
        "miniBarLockPortrait",
        "miniBarLockLandscape",
        "lyricAlignment",
        "floatingLyricsEnabled",
        "floatingLyricsLocked",
        "floatingLyricsTextColor",
        "floatingLyricsUnplayedColor",
        "lyricsPlayedColor",
        "lyricsUnplayedColor",
        "floatingLyricsOpacity",
        "floatingLyricsFontScale",
        "floatingLyricsSecondaryScale",
        "floatingLyricsShowTranslation",
        "floatingLyricsShowNextLine",
        "floatingLyricsShowRomanization",
        "floatingLyricsShowBackground",
        "floatingLyricsHideWhenPaused",
        "floatingLyricsHideInLandscape",
        "floatingLyricsWidthPercent",
        "floatingLyricsUseLyricFont",
        "statusBarLyricsEnabled",
        "bluetoothLyricsEnabled",
        "bluetoothLyricsAutoEnabled",
        "bluetoothAutoResumeEnabled",
        "autoPlayOnLaunch",
        "simultaneousPlaybackEnabled",
        "usbExclusiveOutput",
        "dspEngineEnabled",
        "bitPerfectOutput",
        "dsdNativePassthrough",
        "honorHiResEnabled",
        "volumeBalanceEnabled",
        "volumeBalanceGainOffsetDb",
        "volumeBalancePreventClipping",
        "onlineFailureBehavior",
        "onlineQualityFallbackBehavior",
        "preferredOnlineSource",
        "showRealSourceName",
        "downloadConcurrency",
        "overwriteExisting",
        "downloadFileNameStyle",
        "embedDownloadMetadata",
        "embedDownloadLyrics",
        "embedDownloadCover",
        "downloadBehavior",
        "downloadQualityFallbackBehavior",
        "onlineDefaultMvQuality",
        "onlineMvQualityFallbackBehavior",
        "downloadMvQuality",
        "downloadMvQualityFallbackBehavior",
        "keepSourceFilename",
        "downloadLyricsFormat",
        "downloadLyricsStyle",
        "shareLinkValidityMinutes",
        "dlnaRendererEnabled",
        "dlnaRendererName",
        "watchLinkageEnabled",
        "watchLinkTransferMode",
        "watchLinkAutoTransfer",
        "watchLinkAskDate",
        "watchLinkCloudEnabled",
    ];

    #[test]
    fn 抽样键映射() {
        assert_eq!(section_affected("theme"), vec!["theme"]);
        assert_eq!(section_affected("crossfadeEnabled"), vec!["audio"]);
        assert_eq!(section_affected("lyricBlur"), vec!["mobileExtras"]);
        assert_eq!(section_affected("onlineDefaultQuality"), vec!["onlineQuality"]);
        assert_eq!(section_affected("upload"), Vec::<&str>::new());
        assert_eq!(section_affected("lastTab"), Vec::<&str>::new());
        // 桌面 identity 分节（store.ts 显式打点键）
        for key in ["sidebar", "footerLayout", "topBarLayout"] {
            assert_eq!(section_affected(key), vec![key]);
        }
        // 公共键 identity（公共层逐字段 LWW，分节=键本身）
        assert_eq!(section_affected("volume"), vec!["volume"]);
        // 未知键回落 identity（对齐桌面 isSyncableSettingSection 语义）
        assert_eq!(section_affected("__unknown__"), vec!["__unknown__"]);
        // 聚合分节本身也是 identity 分节键
        assert_eq!(section_affected("audio"), vec!["audio"]);
        assert_eq!(section_affected("mobileExtras"), vec!["mobileExtras"]);
    }

    #[test]
    fn 账本写入语义_单键永不触发全分节() {
        assert_eq!(ledger_write_scope("upload"), LedgerWriteScope::None);
        assert_eq!(ledger_write_scope("volume"), LedgerWriteScope::Sections(vec!["volume".into()]));
        assert_eq!(
            ledger_write_scope("crossfadeEnabled"),
            LedgerWriteScope::Sections(vec!["audio".into()])
        );
        // All 仅由调用方在整机恢复/保留本地/首入网重打点路径显式触发
        assert_eq!(
            ledger_write_scope("theme"),
            LedgerWriteScope::Sections(vec!["theme".into()])
        );
        // full_stamp 保留可同步键、剔除设备本地键
        let keys = ["theme", "upload", "volume", "lastTab"];
        assert_eq!(full_stamp_section_keys(&keys), vec!["theme", "volume"]);
    }

    #[test]
    fn 全键两两比对_两端原表() {
        // 公共键：Core 表 == Dart 原表（逐键有序）
        assert_eq!(COMMON_SETTING_KEYS, DART_COMMON_KEYS);
        // 设备本地键：Core 并集 ⊇ TS 原表 且 ⊇ Dart 原表（TS/Dart 各自子集逐键在位）
        for k in TS_DEVICE_LOCAL {
            assert!(DEVICE_LOCAL_KEYS.contains(k), "TS 设备本地键缺失: {k}");
        }
        for k in DART_DEVICE_LOCAL {
            assert!(DEVICE_LOCAL_KEYS.contains(k), "Dart 设备本地键缺失: {k}");
        }
        // TS 原表 identity 语义：TS 设备本地键之外的键映射到自身
        for k in TS_DEVICE_LOCAL {
            assert!(section_affected(k).is_empty());
        }
        // audio/mobileExtras 聚合：Core 表 == Dart 原表（逐键有序）
        assert_eq!(AUDIO_SECTION_FIELDS, DART_AUDIO_FIELDS);
        assert_eq!(MOBILE_EXTRAS_FIELDS, DART_MOBILE_EXTRAS);
        for k in AUDIO_SECTION_FIELDS {
            assert_eq!(section_affected(k), vec!["audio"]);
        }
        for k in MOBILE_EXTRAS_FIELDS {
            assert_eq!(section_affected(k), vec!["mobileExtras"]);
        }
        // canonical 重命名
        assert_eq!(section_affected("onlineDefaultQuality"), vec!["onlineQuality"]);
        // 层路由抽样
        assert_eq!(section_ledger_layer("volume"), SettingSectionLayer::Common);
        assert_eq!(section_ledger_layer("theme"), SettingSectionLayer::Platform);
        assert_eq!(section_ledger_layer("organizeRoot"), SettingSectionLayer::DeviceLocal);
    }
}

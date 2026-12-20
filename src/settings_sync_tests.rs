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
    assert_eq!(
        obj(&r.merged_ts),
        obj(&json!({"theme": 500, "volume": 600}))
    );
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
    assert_eq!(
        section_affected("onlineDefaultQuality"),
        vec!["onlineQuality"]
    );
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
    assert_eq!(
        ledger_write_scope("volume"),
        LedgerWriteScope::Sections(vec!["volume".into()])
    );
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
    assert_eq!(
        section_affected("onlineDefaultQuality"),
        vec!["onlineQuality"]
    );
    // 层路由抽样
    assert_eq!(section_ledger_layer("volume"), SettingSectionLayer::Common);
    assert_eq!(section_ledger_layer("theme"), SettingSectionLayer::Platform);
    assert_eq!(
        section_ledger_layer("organizeRoot"),
        SettingSectionLayer::DeviceLocal
    );
}

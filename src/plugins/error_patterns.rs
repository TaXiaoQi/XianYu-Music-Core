// error_patterns.rs - 插件错误识别正则常量收口（三端单点）。
//
// 基准（逐字核对结果见各常量注释与模块尾差异矩阵）：
// - Watch lib/src/plugin/plugin_engine.dart:1488（isUnsupportedQualityError）、
//   :841（isAuthFailureMessage）、:848（isCapabilityFailureMessage）、
//   :854（_isPlatformUnsupportedMessage）、:866（_isDeterministicFailureMessage）、
//   :914（无此音质 档位级判定）
// - Mobile lib/src/plugin/plugin_engine_exceptions.dart:45（isUnsupportedQualityError）、
//   lib/src/plugin/plugin_engine_auth_ban.dart:24（鉴权）、:32（能力型）、:39（平台级）
// - Desktop src/services/domain/pluginEngineBase.ts:237（isUnsupportedQualityError）、
//   src/services/domain/pluginSandboxManager.ts:233（isCapabilityError）、
//   src/services/domain/bakaPluginManagerBase.ts:270（isFatalMediaSourceError，含 playauth 扩展）
//
// 三端差异矩阵：
// | 规则            | Watch                          | Mobile                         | Desktop                          |
// | 音质不支持      | :1488 同式                     | :45 同式                       | :237 同式                        |
// | 能力型（平台/档位熔断开关） | :848 同式           | auth_ban:32 同式               | sandbox:233 同式                 |
// | 平台级          | :854 同式                      | auth_ban:39 同式               | 无独立实现（复用能力型）          |
// | 档位级兜底      | :914 `无此音质`                | 同（能力型已含）               | 同                               |
// | 鉴权熔断        | :841 同式                      | auth_ban:24 同式               | baka:270 同式 + playauth 前缀扩展 |
// | 确定性失败      | :866 `block\s*ip|插件实例不存在` | 无（Dart 端未实现）           | 无                               |
//
// 取舍：三端一致的式子取该式为单点常量；Desktop 的 playauth 前缀为源级
// （isFatalMediaSourceError）特有，并入 AUTH_FAIL_PATTERNS 并集（Watch/Mobile
// 报错不含 playauth 字样，匹配上多出的分支为空操作，行为兼容）；Watch 的
// 确定性失败式子单列，供宿主按需启用。三端无互相矛盾的式子，无需逐端取舍。

use regex::Regex;
use std::sync::OnceLock;

/// 音质不支持（三端逐字一致：Watch :1488 / Mobile :45 / Desktop :237）。
pub fn quality_unsupported_patterns() -> &'static [&'static str] {
    &[
        r"不支持.*音质",
        r"音质.*不支持",
        r"quality.*not\s+support",
        r"not\s+support.*quality",
    ]
}

/// 平台级能力缺失（该平台所有档位不可用；Watch :854 / Mobile auth_ban:39 一致；
/// Desktop 无独立实现，复用能力型判定）。
pub fn platform_banned_patterns() -> &'static [&'static str] {
    &[r"不支持该平台", r"未开放平台"]
}

/// 能力型报错（平台或档位，与鉴权熔断解耦；三端逐字一致：
/// Watch :848 / Mobile auth_ban:32 / Desktop sandbox:233）。
pub fn capability_patterns() -> &'static [&'static str] {
    &[
        r"不支持该平台",
        r"不支持.{0,8}音质",
        r"音质.{0,8}不支持",
        r"无此音质",
        r"未开放平台",
    ]
}

/// 鉴权失效（熔断关键词）。Watch :841 / Mobile auth_ban:24 一致；Desktop
/// baka:270 为并集扩展（playauth 三式，源级致命判定复用）。
pub fn auth_fail_patterns() -> &'static [&'static str] {
    &[
        // Desktop 独有（isFatalMediaSourceError 前缀，其余端报错不含 playauth）。
        r"解密\s*playauth\s*失败",
        r"decrypt\s*playauth\s*failed",
        r"playauth",
        // 三端共有。
        r"API密钥",
        r"API\s*key",
        r"api[_\s-]?secret",
        r"卡密",
        r"\b40[13]\b",
        r"鉴权失效已临时熔断",
    ]
}

/// 确定性失败（封 IP / 插件实例缺失，重试注定失败；Watch :866 独有）。
pub fn deterministic_failure_patterns() -> &'static [&'static str] {
    &[r"block\s*ip", r"插件实例不存在"]
}

/// 档位级音质缺失兜底（Watch :914 与平台级并用的档位级判定；
/// 能力型集合已含，单列以对齐 Watch 的分级用法）。
pub fn quality_banned_patterns() -> &'static [&'static str] {
    &[r"无此音质"]
}

fn compile(patterns: &[&str]) -> Vec<Regex> {
    patterns
        .iter()
        .map(|p| Regex::new(&format!("(?i){p}")).expect("内置错误正则必须可编译"))
        .collect()
}

fn compiled(patterns: &[&str], cache: &'static OnceLock<Vec<Regex>>) -> &'static [Regex] {
    cache.get_or_init(|| compile(patterns))
}

fn matches_any(msg: &str, compiled_list: &[Regex]) -> bool {
    compiled_list.iter().any(|re| re.is_match(msg))
}

fn compile_ci_filtered<'a>(patterns: impl Iterator<Item = &'a str>) -> Vec<Regex> {
    patterns
        .filter_map(|p| Regex::new(&format!("(?i){p}")).ok())
        .collect()
}

fn custom_regexes(patterns: &[String]) -> std::sync::Arc<Vec<Regex>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    const CACHE_CAP: usize = 64;
    static CACHE: OnceLock<Mutex<HashMap<Vec<String>, Arc<Vec<Regex>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(patterns)
        .cloned()
    {
        return hit;
    }
    let compiled = Arc::new(compile_ci_filtered(patterns.iter().map(String::as_str)));
    let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
    if map.len() < CACHE_CAP {
        map.insert(patterns.to_vec(), compiled.clone());
    }
    compiled
}

/// 音质不支持判定（case-insensitive，对齐三端 RegExp i 标志）。
pub fn is_unsupported_quality(msg: &str) -> bool {
    static CACHE: OnceLock<Vec<Regex>> = OnceLock::new();
    matches_any(msg, compiled(quality_unsupported_patterns(), &CACHE))
}

/// 平台级能力缺失判定。
pub fn is_platform_banned(msg: &str) -> bool {
    static CACHE: OnceLock<Vec<Regex>> = OnceLock::new();
    matches_any(msg, compiled(platform_banned_patterns(), &CACHE))
}

/// 能力型报错判定（不计入鉴权熔断的开关条件）。
pub fn is_capability(msg: &str) -> bool {
    static CACHE: OnceLock<Vec<Regex>> = OnceLock::new();
    matches_any(msg, compiled(capability_patterns(), &CACHE))
}

/// 鉴权失效判定（含 Desktop playauth 并集分支）。
pub fn is_auth_failure(msg: &str) -> bool {
    static CACHE: OnceLock<Vec<Regex>> = OnceLock::new();
    matches_any(msg, compiled(auth_fail_patterns(), &CACHE))
}

/// 确定性失败判定（Watch 语义）。
pub fn is_deterministic_failure(msg: &str) -> bool {
    static CACHE: OnceLock<Vec<Regex>> = OnceLock::new();
    matches_any(msg, compiled(deterministic_failure_patterns(), &CACHE))
}

/// 档位级音质缺失判定（Watch :914）。
pub fn is_quality_banned(msg: &str) -> bool {
    static CACHE: OnceLock<Vec<Regex>> = OnceLock::new();
    matches_any(msg, compiled(quality_banned_patterns(), &CACHE))
}

/// 外部（如服务端下发）自定义模式列表匹配（对齐三端
/// isSongLevelError/isUnsupportedQualityError 的「非空优先用下发模式」用法）：
/// patterns 非空时用 patterns（逐条 case-insensitive），为空时用内置。
pub fn matches_any_pattern(msg: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return false;
    }
    matches_any(msg, &custom_regexes(patterns))
}

/// 歌曲级错误（歌曲不存在/下架/版权/会员限制等）：三端默认正则表。
pub fn song_level_error_patterns() -> &'static [&'static str] {
    &[
        r"歌曲不存在",
        r"歌曲已下架",
        r"已?下架",
        r"版权.{0,4}(限制|保护|原因)",
        r"需要?登录",
        r"地区限制",
        r"需要?\s*(VIP|会员|付费)",
        r"VIP歌曲",
        r"会员歌曲",
        r"付费歌曲",
        r"无版权",
        r"暂无版权",
    ]
}

/// 歌曲级错误判定：优先使用下发 patterns（非空时），否则使用内置默认表。
pub fn is_song_level_error(message: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        static DEFAULT_CACHE: OnceLock<Vec<Regex>> = OnceLock::new();
        let list = DEFAULT_CACHE.get_or_init(|| {
            compile_ci_filtered(song_level_error_patterns().iter().copied())
        });
        matches_any(message, list)
    } else {
        matches_any_pattern(message, patterns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_quality_messages() {
        // 三端共同形态。
        for msg in [
            "不支持的音质: 192k",
            "插件不支持无损音质",
            "音质 flac 不支持",
            "quality not support",
            "Quality NOT Support",
            "not  support  hires quality",
        ] {
            assert!(is_unsupported_quality(msg), "应命中: {msg}");
        }
        assert!(!is_unsupported_quality("网络超时"));
        // 不支持该平台 ≠ 音质问题。
        assert!(!is_unsupported_quality("不支持该平台 kw"));
    }

    #[test]
    fn capability_and_platform_split() {
        // 能力型全集命中（三端一致式）。
        assert!(is_capability("卡密不支持该平台"));
        assert!(is_capability("此卡密不支持 hi-res 音质")); // 不支持.{0,8}音质
        assert!(is_capability("音质 flac 不支持"));
        assert!(is_capability("无此音质"));
        assert!(is_capability("未开放平台，请升级卡密"));
        assert!(!is_capability("API密钥错误"));
        // 平台级子集。
        assert!(is_platform_banned("未开放平台，请升级卡密"));
        assert!(!is_platform_banned("不支持 320k 音质")); // 音质级 ≠ 平台级
                                                          // 档位级兜底（Watch :914）。
        assert!(is_quality_banned("无此音质: hires"));
        assert!(!is_quality_banned("不支持该平台"));
    }

    #[test]
    fn auth_failure_union() {
        for msg in [
            "API密钥无效",
            "api key expired",
            "invalid api-secret",
            "卡密不存在",
            "HTTP 403 Forbidden", // \b40[13]\b
            "HTTP 401",
            "鉴权失效已临时熔断",
            "解密 playauth 失败: bad token", // Desktop 扩展
            "decrypt playauth failed",
        ] {
            assert!(is_auth_failure(msg), "应命中: {msg}");
        }
        assert!(!is_auth_failure("网络超时"));
    }

    #[test]
    fn capability_guard_over_auth() {
        // 「卡密不支持该平台或音质」同时含鉴权词（卡密）与能力型——
        // 三端先按能力型短路，不计入鉴权熔断。此处验证两类判定各自命中，
        // 由宿主保证先查能力型的顺序（与三端实现一致）。
        let msg = "卡密不支持该平台或音质";
        assert!(is_capability(msg));
        assert!(is_auth_failure(msg));
    }

    #[test]
    fn deterministic_failure_watch_only() {
        assert!(is_deterministic_failure("Block IP detected"));
        assert!(is_deterministic_failure("插件实例不存在"));
        assert!(!is_deterministic_failure("网络超时"));
    }

    #[test]
    fn server_supplied_patterns() {
        let pats = vec!["歌曲已下架".to_string(), r"版权.{0,4}限制".to_string()];
        assert!(matches_any_pattern("该歌曲已下架", &pats));
        assert!(matches_any_pattern("因版权原因限制播放", &pats));
        assert!(!matches_any_pattern("网络超时", &pats));
        // 空列表 → 不命中（由调用方回退内置）。
        assert!(!matches_any_pattern("歌曲已下架", &[]));
        // 非法正则 → 该条按不命中处理。
        assert!(!matches_any_pattern("x", &["(".to_string()]));
    }
}

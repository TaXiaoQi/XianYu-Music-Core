//! 插件格式判定 / 脚本头解析单点（自 XianYu-Music-Server
//! `server/src/handlers/plugin_service.rs:37-212` 下沉，行为逐行保持）。
//!
//! 判定规则与桌面端 lxPluginEngineBase.ts、移动端 plugin_engine.dart 对齐，
//! 由 Core 统一提供，避免各端重复实现与漂移。
//! MusicFree 版本提取见 [`crate::mf_script`]（版本单点，返回 Option）。

use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, OnceLock};

/// 有界正则缓存（同时缓存无效正则的 None 结果，避免非法自定义规则反复编译）。
fn cached_regex(pattern: &str) -> Option<Regex> {
    const CACHE_CAP: usize = 1024;
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Regex>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(pattern)
        .cloned()
    {
        return hit;
    }
    let compiled = Regex::new(pattern).ok();
    let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
    if map.len() < CACHE_CAP {
        map.insert(pattern.to_string(), compiled.clone());
    }
    compiled
}

/// 内置规则单例：供内部判定函数复用，避免每次 json! 构造 4 棵规则 Value 树。
static BUILT_IN_RULES: LazyLock<FormatRules> = LazyLock::new(built_in_format_rules);

/// Baka V2 首行标记
pub const BAKA_V2_MARKER: &str = "// @baka-provider 2";

/// 单条规则：pattern 命中，且 require（可选）也命中才算有效
pub fn rule_item_matches(item: &Value, s: &str) -> bool {
    let pattern = item.get("pattern").and_then(Value::as_str).unwrap_or("");
    if pattern.is_empty() {
        return false;
    }
    let Some(rx) = cached_regex(pattern) else {
        return false;
    };
    if !rx.is_match(s) {
        return false;
    }
    if let Some(req) = item
        .get("require")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    {
        return cached_regex(req).map(|rx2| rx2.is_match(s)).unwrap_or(false);
    }
    true
}

/// 规则数组：任一条目命中即视为命中
fn rule_set_matches(rules: &Value, s: &str) -> bool {
    rules
        .as_array()
        .map(|arr| arr.iter().any(|it| rule_item_matches(it, s)))
        .unwrap_or(false)
}

/// MusicFree 特征（内置默认）：module.exports 赋值 / exports.default / platform+search 同现
fn musicfree_pattern_rules() -> Value {
    json!([
        { "pattern": "\\bmodule\\.exports\\s*[.=]", "desc": "module.exports 赋值" },
        { "pattern": "\\bexports\\s*\\.\\s*default\\s*=", "desc": "exports.default 赋值" },
        { "pattern": "\\bplatform\\s*[=:]\\s*['\"]", "desc": "platform 属性（需与 search 特征同现）", "require": "\\bsearch\\s*[=:]\\s*function|\\.search\\s*=\\s*(async\\s+)?\\(" },
    ])
}

/// lx 判定排除特征（内置默认）：与 MusicFree 特征一致，命中时不判定为 lx
fn musicfree_exclude_pattern_rules() -> Value {
    musicfree_pattern_rules()
}

/// anime 规范特征（内置默认）：声明 "animemusic/1" 协议版本
fn anime_pattern_rules() -> Value {
    json!([
        { "pattern": "[\"']animemusic/1[\"']", "desc": "animemusic/1 协议声明" },
    ])
}

/// lx 判定规则（对齐 lxPluginEngineBase.ts:167-195，顺序即优先级）
fn lx_pattern_rules() -> Value {
    json!([
        { "pattern": "\\blx\\s*\\.\\s*(on|send)\\s*\\(", "desc": "lx.on/lx.send 事件监听调用" },
        { "pattern": "EVENT_NAMES\\s*\\.\\s*request", "desc": "lx 请求事件名常量" },
        { "pattern": "globalThis\\s*\\[\\s*['\"]lx['\"]\\s*\\]", "desc": "globalThis 下标方式挂载 lx" },
        { "pattern": "globalThis\\s*\\.\\s*lx\\b", "desc": "globalThis 属性方式挂载 lx" },
        { "pattern": "globalThis", "desc": "globalThis 与 EVENT_NAMES 同现（需配合下一条件）", "require": "\\bEVENT_NAMES\\b" },
        { "pattern": "SERVER_SCRIPT_CONFIG", "desc": "重度混淆插件内置模板常量" },
        { "pattern": "\\\\u0053\\\\u0043\\\\u0052\\\\u0049\\\\u0050\\\\u0054\\\\u005f\\\\u004d\\\\u0044\\\\u0035", "desc": "unicode 转义的 SCRIPT_MD5 变体" },
        { "pattern": "\\\\u006c\\\\u0078", "desc": "unicode 转义的 lx（需与 unicode 转义的 globalThis 同现）", "require": "\\\\u0067\\\\u006c\\\\u006f\\\\u0062\\\\u0061\\\\u006c\\\\u0054\\\\u0068\\\\u0069\\\\u0073" },
        { "pattern": "SCRIPT_MD5|MUSIC_QUALITY\\s*=", "desc": "VM 加壳插件头部明文模板常量（ikun 等加密音源）" },
    ])
}

/// 格式判定规则集：内置默认 + site_configs `plugin_format_rules` 覆盖合并
/// （覆盖项按键整体替换同名默认数组）
#[derive(Clone, Debug)]
pub struct FormatRules {
    pub lx: Value,
    pub musicfree: Value,
    pub musicfree_exclude: Value,
    pub anime: Value,
}

pub fn built_in_format_rules() -> FormatRules {
    FormatRules {
        lx: lx_pattern_rules(),
        musicfree: musicfree_pattern_rules(),
        musicfree_exclude: musicfree_exclude_pattern_rules(),
        anime: anime_pattern_rules(),
    }
}

/// 合并覆盖：override 里出现的数组键整体替换内置默认
pub fn merge_format_rules(override_cfg: &Value) -> FormatRules {
    let mut rules = built_in_format_rules();
    let take = |rules: &mut Value, key: &str| {
        if let Some(v) = override_cfg.get(key).filter(|v| v.is_array()) {
            *rules = v.clone();
        }
    };
    take(&mut rules.lx, "lxPatterns");
    take(&mut rules.musicfree, "musicfreePatterns");
    take(&mut rules.musicfree_exclude, "musicfreeExcludePatterns");
    take(&mut rules.anime, "animePatterns");
    rules
}

impl FormatRules {
    fn is_musicfree(&self, s: &str) -> bool {
        rule_set_matches(&self.musicfree, s)
    }
    fn is_anime(&self, s: &str) -> bool {
        rule_set_matches(&self.anime, s)
    }
    fn is_lx(&self, s: &str) -> bool {
        // 先按排除特征剔除 MusicFree，再按 lx 规则依次匹配
        if rule_set_matches(&self.musicfree_exclude, s) {
            return false;
        }
        rule_set_matches(&self.lx, s)
    }
}

/// Baka V2：剥 BOM/\r 后首行精确等于 `// @baka-provider 2`
pub fn is_baka_v2_script(script: &str) -> bool {
    let body = script.strip_prefix('\u{feff}').unwrap_or(script);
    let first = body.split('\n').next().unwrap_or("");
    first.replace('\r', "") == BAKA_V2_MARKER
}

/// Baka V2（可下发自定义标记）：marker 为空时走内置精确标记；
/// 非空时按大小写不敏感正则匹配脚本首行（与桌面端 `bakaV2Marker` 语义一致）。
pub fn is_baka_v2_script_with_marker(script: &str, marker: &str) -> bool {
    if marker.is_empty() {
        return is_baka_v2_script(script);
    }
    let body = script.strip_prefix('\u{feff}').unwrap_or(script);
    let first = body
        .trim_start()
        .split('\n')
        .next()
        .unwrap_or("")
        .trim_end_matches('\r');
    cached_regex(&format!("(?i){marker}"))
        .map(|rx| rx.is_match(first))
        .unwrap_or(false)
}

/// lx 判定（内置规则；对齐 lxPluginEngineBase.ts:167-195 / plugin_engine.dart:87-113）
pub fn is_lx_script(script: &str) -> bool {
    BUILT_IN_RULES.is_lx(script.trim())
}

/// 格式判定：baka_v2 / lx / musicfree / anime / unknown（内置规则）
pub fn detect_format(script: &str) -> &'static str {
    detect_format_with(script, &BUILT_IN_RULES)
}

/// 格式判定（内置 + site_configs 覆盖合并后的规则）
pub fn detect_format_with(script: &str, rules: &FormatRules) -> &'static str {
    if is_baka_v2_script(script) {
        return "baka_v2";
    }
    let s = script.trim();
    if rules.is_lx(s) {
        return "lx";
    }
    if rules.is_musicfree(s) {
        return "musicfree";
    }
    if rules.is_anime(s) {
        return "anime";
    }
    "unknown"
}

/// 按字符截断（中文等多字节安全）
fn trunc(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// 解析脚本头首个块注释内的 @name/@version/@author
/// （对齐 parseLxScriptInfo：^\s?\*\s?@(\w+)\s(.+)$，MusicFree 头同构）
pub fn parse_script_header(script: &str) -> (String, String, String) {
    static RX_HEADER: OnceLock<Regex> = OnceLock::new();
    static RX_LINE: OnceLock<Regex> = OnceLock::new();
    let rx_header =
        RX_HEADER.get_or_init(|| Regex::new(r"/\*[\s\S]+?\*/").expect("static regex must compile"));
    let rx_line = RX_LINE
        .get_or_init(|| Regex::new(r"^\s?\*\s?@(\w+)\s(.+)$").expect("static regex must compile"));
    let Some(header) = rx_header.find(script).map(|m| m.as_str()) else {
        return (String::new(), String::new(), String::new());
    };
    let mut name = String::new();
    let mut version = String::new();
    let mut author = String::new();
    for line in header.lines() {
        let Some(m) = rx_line.captures(line) else {
            continue;
        };
        let key = m.get(1).map(|x| x.as_str()).unwrap_or("");
        let val = m
            .get(2)
            .map(|x| x.as_str().trim().to_string())
            .unwrap_or_default();
        match key {
            "name" if name.is_empty() => name = trunc(&val, 24),
            "version" if version.is_empty() => version = trunc(&val, 36),
            "author" if author.is_empty() => author = trunc(&val, 56),
            _ => {}
        }
    }
    (name, version, author)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------- 格式判定 ----------

    #[test]
    fn baka_v2_first_line_marker() {
        let script = "\u{feff}// @baka-provider 2\r\nconst x = 1;\r\nmodule.exports = {};";
        assert_eq!(detect_format(script), "baka_v2");
    }

    #[test]
    fn baka_v2_marker_must_be_first_line() {
        let script = "const x = 1;\n// @baka-provider 2";
        assert_ne!(detect_format(script), "baka_v2");
    }

    #[test]
    fn lx_basic_features() {
        assert_eq!(detect_format("const on = lx.on('request', fn)"), "lx");
        assert_eq!(detect_format("EVENT_NAMES.request = {}"), "lx");
        assert_eq!(detect_format("globalThis['lx'].on('x')"), "lx");
        assert_eq!(detect_format("globalThis.lx.send('x')"), "lx");
        assert_eq!(detect_format("globalThis; EVENT_NAMES;"), "lx");
        assert_eq!(detect_format("const cfg = SERVER_SCRIPT_CONFIG;"), "lx");
    }

    #[test]
    fn lx_unicode_escape_variants() {
        let s = r#"var a = "\u0053\u0043\u0052\u0049\u0050\u0054\u005f\u004d\u0044\u0035";"#;
        assert_eq!(detect_format(s), "lx");
        let s2 = r#"var x = "\u006c\u0078"; var g = "\u0067\u006c\u006f\u0062\u0061\u006c\u0054\u0068\u0069\u0073";"#;
        assert_eq!(detect_format(s2), "lx");
    }

    #[test]
    fn lx_vm_packed_variant() {
        let s = "const SCRIPT_MD5='abc'; (function(vm,cfg){})(globalThis,{})";
        assert_eq!(detect_format(s), "lx");
        let s2 = "const MUSIC_QUALITY = ['128k','320k']";
        assert_eq!(detect_format(s2), "lx");
    }

    #[test]
    fn musicfree_excluded_then_detected() {
        // module.exports 存在时即便出现 EVENT_NAMES 也不算 lx
        let s = "EVENT_NAMES.request; module.exports = { platform: 'netease' }";
        assert_eq!(detect_format(s), "musicfree");
        assert_eq!(
            detect_format("exports.default = { platform: 'kw' }"),
            "musicfree"
        );
        let s3 = "const plugin = { platform: 'kg', search: function(){} }";
        assert_eq!(detect_format(s3), "musicfree");
    }

    #[test]
    fn anime_detected() {
        assert_eq!(detect_format("const proto = \"animemusic/1\";"), "anime");
    }

    #[test]
    fn unknown_when_no_feature() {
        assert_eq!(detect_format("console.log(1)"), "unknown");
        assert_eq!(detect_format(""), "unknown");
    }

    // ---------- 头部解析 ----------

    #[test]
    fn parse_lx_header_info() {
        let s = "/*\n * @name 测试音源\n * @version 1.2.3\n * @author 张三\n*/\nlx.on('request');";
        let (name, version, author) = parse_script_header(s);
        assert_eq!(name, "测试音源");
        assert_eq!(version, "1.2.3");
        assert_eq!(author, "张三");
    }

    #[test]
    fn parse_header_without_block_comment() {
        let (name, version, _) = parse_script_header("// @name no-block");
        assert!(name.is_empty() && version.is_empty());
    }

    // ---------- 规则合并与单条规则 ----------

    #[test]
    fn merge_format_rules_overrides_and_keeps_defaults() {
        // 覆盖 lxPatterns 与 animePatterns；musicfree 键缺省时保持内置
        let override_cfg = json!({
            "lxPatterns": [{ "pattern": "MY_CUSTOM_LX_MARK" }],
            "animePatterns": [{ "pattern": "ANIME_PROTO_V2" }]
        });
        let rules = merge_format_rules(&override_cfg);
        assert_eq!(detect_format_with("MY_CUSTOM_LX_MARK", &rules), "lx");
        // 内置 lx 特征被覆盖后不再命中
        assert_ne!(detect_format_with("lx.on('request')", &rules), "lx");
        assert_eq!(detect_format_with("ANIME_PROTO_V2", &rules), "anime");
        // musicfree 内置默认保留
        assert_eq!(
            detect_format_with("module.exports = {}", &rules),
            "musicfree"
        );
    }

    #[test]
    fn merge_format_rules_musicfree_exclude() {
        // 排除特征覆盖：命中排除特征时不判 lx
        let override_cfg = json!({
            "musicfreeExcludePatterns": [{ "pattern": "NOT_LX_ENGINE" }]
        });
        let rules = merge_format_rules(&override_cfg);
        assert_eq!(
            detect_format_with("NOT_LX_ENGINE lx.on('x')", &rules),
            "unknown"
        );
        // musicfree 特征仍按默认（未被排除干扰）
        assert_eq!(
            detect_format_with("module.exports = {}", &rules),
            "musicfree"
        );
    }

    #[test]
    fn merge_format_rules_ignores_non_array() {
        let rules = merge_format_rules(&json!({ "lxPatterns": "bad" }));
        assert_eq!(detect_format_with("lx.on('request')", &rules), "lx");
    }

    #[test]
    fn rule_item_invalid_regex_never_matches() {
        assert!(!rule_item_matches(&json!({ "pattern": "([" }), "anything"));
        assert!(!rule_item_matches(&json!({}), "anything"));
        assert!(rule_item_matches(
            &json!({ "pattern": "abc", "require": "def" }),
            "abcdef"
        ));
        assert!(!rule_item_matches(
            &json!({ "pattern": "abc", "require": "xyz" }),
            "abcdef"
        ));
    }

    #[test]
    fn built_in_rules_all_compile() {
        let rules = built_in_format_rules();
        for set in [
            &rules.lx,
            &rules.musicfree,
            &rules.musicfree_exclude,
            &rules.anime,
        ] {
            let arr = set.as_array().expect("内置规则必须是数组");
            assert!(!arr.is_empty());
            for item in arr {
                let p = item
                    .get("pattern")
                    .and_then(Value::as_str)
                    .expect("缺少 pattern");
                Regex::new(p).expect("内置规则必须可编译");
            }
        }
    }
}

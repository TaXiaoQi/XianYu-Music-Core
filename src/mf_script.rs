//! MusicFree 插件脚本版本/源地址提取单点（移植自 Server
//! `server/src/handlers/plugin_service.rs:217` 的最完整实现，并兼容
//! Desktop `pluginUpdateVersion.ts:50` 与 Watch `plugin_updates.dart:102`
//! 的两份窄版正则行为）。
//!
//! 语义：版本写在 `module.exports` 对象属性里，优先 `[{,] version : '...'`
//! 取**最后一个**；兼容单/双引号与模板串（反引号）；无对象属性形态时
//! 退回 `version = '...'` / `version="..."` 首个匹配。无命中返回 `None`。

use regex::Regex;
use std::sync::OnceLock;

/// 单字段提取内核：优先对象属性形态取最后一个，退回赋值形态取首个。
fn extract_last_prop(script: &str, field: &'static str) -> Option<String> {
    static PROP_VERSION: OnceLock<Regex> = OnceLock::new();
    static PROP_SRCURL: OnceLock<Regex> = OnceLock::new();
    static ANY_VERSION: OnceLock<Regex> = OnceLock::new();
    static ANY_SRCURL: OnceLock<Regex> = OnceLock::new();

    let prop_rx = match field {
        "srcUrl" => PROP_SRCURL.get_or_init(|| {
            Regex::new(r#"[{,]\s*srcUrl\s*:\s*['"`]([^'"`\n]+)['"`]"#).expect("build mf regex")
        }),
        _ => PROP_VERSION.get_or_init(|| {
            Regex::new(r#"[{,]\s*version\s*:\s*['"`]([^'"`\n]+)['"`]"#).expect("build mf regex")
        }),
    };
    if let Some(m) = prop_rx.captures_iter(script).last() {
        return Some(m.get(1)?.as_str().trim().to_string());
    }
    let any_rx = match field {
        "srcUrl" => ANY_SRCURL.get_or_init(|| {
            Regex::new(r#"\bsrcUrl\s*[=:]\s*['"`]([^'"`\n]+)['"`]"#).expect("build mf regex")
        }),
        _ => ANY_VERSION.get_or_init(|| {
            Regex::new(r#"\bversion\s*[=:]\s*['"`]([^'"`\n]+)['"`]"#).expect("build mf regex")
        }),
    };
    any_rx
        .captures(script)
        .and_then(|m| m.get(1))
        .map(|x| x.as_str().trim().to_string())
}

/// 提取 MusicFree 插件版本号；无命中返回 `None`。
pub fn extract_musicfree_version(script: &str) -> Option<String> {
    extract_last_prop(script, "version")
}

/// 提取 MusicFree 插件源地址（srcUrl）；无命中返回 `None`。
pub fn extract_musicfree_src_url(script: &str) -> Option<String> {
    extract_last_prop(script, "srcUrl")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 从module_exports对象属性提取() {
        let s = "const config = { platform: 'kw', version: '1.2.3', srcUrl: 'https://a.com/x.js' }; module.exports = config;";
        assert_eq!(extract_musicfree_version(s).as_deref(), Some("1.2.3"));
        assert_eq!(
            extract_musicfree_src_url(s).as_deref(),
            Some("https://a.com/x.js")
        );
    }

    #[test]
    fn 真实脚本多行形态() {
        let s = "module.exports = {\n  platform: 'netease',\n  version: '0.4.0',\n  author: 'xxx',\n  srcUrl: 'https://cdn.example.com/plugin.js',\n  imports: {...}\n};";
        assert_eq!(extract_musicfree_version(s).as_deref(), Some("0.4.0"));
        assert_eq!(
            extract_musicfree_src_url(s).as_deref(),
            Some("https://cdn.example.com/plugin.js")
        );
    }

    #[test]
    fn 取最后一个version属性() {
        let s = "{ version: '1.0.0', ... } ... { version: '2.1.0' }";
        assert_eq!(extract_musicfree_version(s).as_deref(), Some("2.1.0"));
    }

    #[test]
    fn 引号变体与模板串() {
        assert_eq!(
            extract_musicfree_version("{ version: \"3.0.1\" }").as_deref(),
            Some("3.0.1")
        );
        assert_eq!(
            extract_musicfree_version("version = '4.5.6';").as_deref(),
            Some("4.5.6")
        );
        assert_eq!(
            extract_musicfree_version("{ version: `5.0.0-beta.1` }").as_deref(),
            Some("5.0.0-beta.1")
        );
        // 头部注释里的 @version 不该被误取
        let s = "/*\n * @version 9.9.9\n */\nmodule.exports = { version: '1.0.1' };";
        assert_eq!(extract_musicfree_version(s).as_deref(), Some("1.0.1"));
    }

    #[test]
    fn 无命中返回None() {
        assert_eq!(extract_musicfree_version("console.log(1)"), None);
        assert_eq!(extract_musicfree_src_url("module.exports = {}"), None);
    }

    #[test]
    fn 赋值形态回退_与值内换行不取() {
        // 无对象属性形态 → 退回赋值形态取首个
        let s = "const v = 1;\nversion = '1.2.9';";
        assert_eq!(extract_musicfree_version(s).as_deref(), Some("1.2.9"));
        // 值内部不允许换行：属性形态值跨行取不到完整值时不误取
        let s2 = "{ srcUrl: 'a\nb' } srcUrl = 'https://ok.com/x.js';";
        assert_eq!(
            extract_musicfree_src_url(s2).as_deref(),
            Some("https://ok.com/x.js")
        );
    }
}

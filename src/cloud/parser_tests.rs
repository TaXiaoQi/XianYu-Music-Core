use super::*;

fn parse(url: &str) -> ShareLinkInfo {
    parse_url_to_provider(url).expect("should parse")
}

#[test]
fn baidu() {
    let i = parse("https://pan.baidu.com/s/1AbC_d-9?pwd=xy12");
    assert_eq!(i.provider_id, "baidu");
    assert_eq!(i.share_id, "AbC_d-9");
    assert_eq!(i.passcode.as_deref(), Some("xy12"));
}

#[test]
fn baidu_short_link() {
    let i = parse("https://pan.baidu.com/share/init?surl=AbC123");
    assert_eq!(i.provider_id, "baidu");
    assert_eq!(i.share_id, "AbC123");
}

#[test]
fn aliyun() {
    let i = parse("https://www.alipan.com/s/abcXYZ123");
    assert_eq!(i.provider_id, "aliyun");
    assert_eq!(i.share_id, "abcXYZ123");
}

#[test]
fn quark_trailing_pwd() {
    let i = parse("https://pan.quark.cn/s/abc123#访问码:xy99");
    assert_eq!(i.provider_id, "quark");
    assert_eq!(i.share_id, "abc123");
    assert_eq!(i.passcode.as_deref(), Some("xy99"));
}

#[test]
fn quark_plain_hash_pwd() {
    let i = parse("https://pan.quark.cn/s/abc123#9zzz");
    assert_eq!(i.passcode.as_deref(), Some("9zzz"));
}

#[test]
fn uc() {
    let i = parse("https://drive.uc.cn/s/ucshare1");
    assert_eq!(i.provider_id, "uc");
    assert_eq!(i.share_id, "ucshare1");
}

#[test]
fn ecloud189() {
    let i = parse("https://cloud.189.cn/t/AbCdEf?accessCode=8899");
    assert_eq!(i.provider_id, "ecloud189");
    assert_eq!(i.share_id, "AbCdEf");
    assert_eq!(i.passcode.as_deref(), Some("8899"));
}

#[test]
fn ecloud189_web_share_code() {
    // web 分享页变体；中文访问码尾巴不参与提取（用户单独填）。
    let i = parse("https://cloud.189.cn/web/share?code=NJRbUfrQfIZb（访问码：cm8n）");
    assert_eq!(i.provider_id, "ecloud189");
    assert_eq!(i.share_id, "NJRbUfrQfIZb");
    assert_eq!(i.passcode, None);
    let i2 = parse("https://cloud.189.cn/web/share?code=NJRbUfrQfIZb&accessCode=cm8n");
    assert_eq!(i2.share_id, "NJRbUfrQfIZb");
    assert_eq!(i2.passcode.as_deref(), Some("cm8n"));
}

#[test]
fn mobile139() {
    let i = parse("https://yun.139.com/shareweb/#/w/i/abcDEF123");
    assert_eq!(i.provider_id, "mobile139");
    assert_eq!(i.share_id, "abcDEF123");
}

#[test]
fn thunder() {
    let i = parse("https://pan.xunlei.com/s/XYabc123#pwd12");
    assert_eq!(i.provider_id, "thunder");
    assert_eq!(i.share_id, "XYabc123");
    assert_eq!(i.passcode.as_deref(), Some("pwd12"));
}

#[test]
fn pan123_new_share_domain() {
    let i = parse("https://1823556104.share.123pan.cn/123pan/4xPFjv-68d5A?pwd=vRuu");
    assert_eq!(i.provider_id, "pan123");
    assert_eq!(i.share_id, "4xPFjv-68d5A");
    assert_eq!(i.passcode.as_deref(), Some("vRuu"));
}

#[test]
fn pan123_classic_domain_hyphen_key() {
    let i = parse("https://www.123684.com/s/4xPFjv-68d5A?pwd=vRuu");
    assert_eq!(i.provider_id, "pan123");
    assert_eq!(i.share_id, "4xPFjv-68d5A");
    assert_eq!(i.passcode.as_deref(), Some("vRuu"));
}

#[test]
fn pan123_classic_domain_plain_key() {
    let i = parse("https://www.123pan.com/s/abc123");
    assert_eq!(i.provider_id, "pan123");
    assert_eq!(i.share_id, "abc123");
    assert_eq!(i.passcode.as_deref(), None);
}

#[test]
fn lanzou_com() {
    let i = parse("https://lanzoui.com/s/abc123");
    assert_eq!(i.provider_id, "lanzou");
    assert_eq!(i.share_id, "abc123");
}

#[test]
fn lanzou_hash_route() {
    let i = parse("https://lanzn.com/#/s/xyz789");
    assert_eq!(i.provider_id, "lanzou");
    assert_eq!(i.share_id, "xyz789");
}

#[test]
fn lanzou_alt_domain() {
    let i = parse("https://lanzouv.com/s/ab12cd");
    assert_eq!(i.provider_id, "lanzou");
    assert_eq!(i.share_id, "ab12cd");
}

#[test]
fn weiyun() {
    let i = parse("https://share.weiyun.com/abc123XYZ");
    assert_eq!(i.provider_id, "weiyun");
    assert_eq!(i.share_id, "abc123XYZ");
}

#[test]
fn unknown_returns_none() {
    assert!(parse_url_to_provider("https://example.com/s/xxx").is_none());
    assert!(parse_url_to_provider("").is_none());
}

#[test]
fn query_param_skips_value_with_equals() {
    // Dart 版 kv.length==2 才命中：值里含 '=' 视为不匹配
    assert_eq!(query_param("https://x.com/s/1?pwd=a=b", "pwd"), None);
    assert_eq!(
        query_param("https://x.com/s/1?pwd=ab%20cd", "pwd"),
        Some("ab cd".to_string())
    );
}

// ── 逐盘第二形态 + 提取码各形态覆盖（对照 Dart/TS 两端） ──

#[test]
fn parse_share_url_alias() {
    let i = parse_share_url("https://share.weiyun.com/kQwErb123").unwrap();
    assert_eq!(i.provider_id, "weiyun");
}

#[test]
fn baidu_hash_short_link_and_no_pwd() {
    let i = parse("https://pan.baidu.com/#/s/1xyz_9Ab?pwd=");
    assert_eq!(i.provider_id, "baidu");
    assert_eq!(i.share_id, "xyz_9Ab");
    // pwd= 空值不作为提取码。
    assert_eq!(i.passcode, None);
}

#[test]
fn aliyun_legacy_domain() {
    let i = parse("https://www.aliyundrive.com/s/pwdId123");
    assert_eq!(i.provider_id, "aliyun");
    assert_eq!(i.share_id, "pwdId123");
    assert_eq!(i.passcode, None);
    let i2 = parse("https://www.alipan.com/s/abc/#/list?pwd=abcd");
    assert_eq!(i2.share_id, "abc");
    assert_eq!(i2.passcode.as_deref(), Some("abcd"));
}

#[test]
fn quark_query_pwd_fallback() {
    // 尾缀提取码优先；无 # 尾缀时回退 ?pwd=。
    let i = parse("https://pan.quark.cn/s/abc123?pwd=qk88");
    assert_eq!(i.passcode.as_deref(), Some("qk88"));
}

#[test]
fn uc_trailing_pwd() {
    let i = parse("https://drive.uc.cn/s/ucXyz#访问码:uc66");
    assert_eq!(i.provider_id, "uc");
    assert_eq!(i.share_id, "ucXyz");
    assert_eq!(i.passcode.as_deref(), Some("uc66"));
}

#[test]
fn ecloud189_plain_t_path() {
    let i = parse("https://cloud.189.cn/t/NJRbUfrQfIZb");
    assert_eq!(i.provider_id, "ecloud189");
    assert_eq!(i.share_id, "NJRbUfrQfIZb");
    assert_eq!(i.passcode, None);
}

#[test]
fn mobile139_with_pwd_param() {
    let i = parse("https://yun.139.com/shareweb/#/w/i/ShArE99?pwd=1390");
    assert_eq!(i.provider_id, "mobile139");
    assert_eq!(i.share_id, "ShArE99");
    assert_eq!(i.passcode.as_deref(), Some("1390"));
}

#[test]
fn thunder_query_and_trailing() {
    let i = parse("https://pan.xunlei.com/s/XYabc123?pwd=xl11");
    // 尾缀缺失 → thunder 无 ?pwd 回退（对齐 Dart/TS：仅 trailingPwd）。
    assert_eq!(i.passcode, None);
    let i2 = parse("https://pan.xunlei.com/s/XYabc123#pwd12");
    assert_eq!(i2.passcode.as_deref(), Some("pwd12"));
}

#[test]
fn pan123_share_domain_without_pwd() {
    let i = parse("https://1823556104.share.123pan.cn/123pan/4xPFjv");
    assert_eq!(i.provider_id, "pan123");
    assert_eq!(i.share_id, "4xPFjv");
}

#[test]
fn pikpak_trailing_pwd_forms() {
    let i = parse("https://mypikpak.com/s/abcXYZ#pwd=pp22");
    assert_eq!(i.provider_id, "pikpak");
    assert_eq!(i.passcode.as_deref(), Some("pp22"));
    let i2 = parse("https://mypikpak.com/s/abcXYZ#pp22");
    assert_eq!(i2.passcode.as_deref(), Some("pp22"));
}

#[test]
fn lanzou_domain_family() {
    // Dart/TS 蓝奏域名族完全一致：lanzou[a-z]?.com +
    // lanz(?:n|vf|pv|ou?i|ou?u|ou?x|ou?e).(com|net|org)。
    // 短形为 lanzoi/lanzou/lanzox/lanzoe（前缀 lanz + oi/ou/ox/oe；
    // 任务描述的 "lani/lanu/lanx/lane" 缺 z，两端均不识别）。
    for host in [
        "lanzn", "lanzvf", "lanzpv", "lanzoui", "lanzoi", "lanzouu", "lanzou", "lanzoux", "lanzox",
        "lanzoue", "lanzoe",
    ] {
        let i = parse(&format!("https://{host}.com/s/abc123"));
        assert_eq!(i.provider_id, "lanzou", "host={host}");
        assert_eq!(i.share_id, "abc123");
    }
    let i = parse("https://lanzpv.net/#/s/xyz789");
    assert_eq!(i.share_id, "xyz789");
    let i = parse("https://lanzn.org/#/s/xyz789");
    assert_eq!(i.provider_id, "lanzou");
    // lanosu 不在两端域名族内（任务所述"桌面认 lanosu"漂移在当前
    // 仓库代码中不存在：TS 与 Dart 逐字符相同）。
    assert!(parse_url_to_provider("https://lanosu.com/s/abc123").is_none());
}

#[test]
fn lanzou_pwd_param() {
    let i = parse("https://lanzoui.com/s/abc123?pwd=lz99");
    assert_eq!(i.passcode.as_deref(), Some("lz99"));
}

#[test]
fn weiyun_second_shape() {
    let i = parse("https://share.weiyun.com/Ab12Cd34?pwd=wv00");
    assert_eq!(i.provider_id, "weiyun");
    assert_eq!(i.share_id, "Ab12Cd34");
    assert_eq!(i.passcode.as_deref(), Some("wv00"));
}

#[test]
fn lanzou_url_family_with_lanosu_fallback() {
    // Core 11 盘域名族命中
    for host in ["lanzoui", "lanzn", "lanzpv"] {
        assert!(
            is_lanzou_url(&format!("https://{host}.com/s/abc123")),
            "host={host}"
        );
    }
    assert!(is_lanzou_url("https://lanzn.org/#/s/xyz789"));
    // 无 /s/ 路径不判为分享
    assert!(!is_lanzou_url("https://lanzoui.com/other"));
    // lanosu 漂移域兜底
    assert!(is_lanzou_url("https://lanosu.com/s/abc123"));
    // 其他盘与空串
    assert!(!is_lanzou_url("https://pan.baidu.com/s/1abc"));
    assert!(!is_lanzou_url(""));
}

#[test]
fn yun139_share_url_family() {
    assert!(is_yun139_share_url(
        "https://yun.139.com/shareweb/#/w/i/abcDEF123"
    ));
    assert!(is_yun139_share_url(
        "https://yun.139.com/shareweb/#/w/i/ShArE99?pwd=1"
    ));
    // /share/{id} 形态（Core 域名族未覆盖，兜底命中）
    assert!(is_yun139_share_url("https://yun.139.com/share/abc123"));
    assert!(!is_yun139_share_url("https://yun.139.com/other"));
    assert!(!is_yun139_share_url("https://pan.baidu.com/share/abc"));
}

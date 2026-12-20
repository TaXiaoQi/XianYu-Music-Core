use super::*;

#[test]
fn timestamp_roundtrip() {
    assert_eq!(parse_timestamp_to_ms("01:02.500"), Some(62_500));
    assert_eq!(parse_timestamp_to_ms("01:02.5"), Some(62_500));
    assert_eq!(parse_timestamp_to_ms("01:02.5678"), Some(62_567)); // 第 4 位截断
    assert_eq!(parse_timestamp_to_ms("01:02"), Some(62_000));
    assert_eq!(parse_timestamp_to_ms("01:60.000"), None); // 秒 ≥60 非法
    assert_eq!(parse_timestamp_to_ms("01:2.000"), None); // 秒须两位
    assert_eq!(ms_to_timestamp(62_500), "01:02.500");
    assert_eq!(ms_to_timestamp(0), "00:00.000");
    assert_eq!(ms_to_timestamp(-5), "00:00.000");
    assert_eq!(ms_to_timestamp(3_723_456), "62:03.456");
}

#[test]
fn lx_relative_word_times() {
    // 相对模式：start=lineStart+a，end=start+b；文本跟在标记之后。
    let out = convert_plugin_lx_lyric("[01:02.500]<0,100>hello");
    assert_eq!(out, "[01:02.500]<01:02.500>hello<01:02.600>");
    // 无逐字标记的纯 LRC 行：TS 原文该分支 push 但不 convertedCount++，
    // 整体 convertedCount==0 → 返回空串（保持一致）。
    let out = convert_plugin_lx_lyric("[00:01.000]纯文本\n无时间行");
    assert_eq!(out, "");
    // 已是增强行原样透传。
    let out = convert_plugin_lx_lyric("[00:01.000]<00:01.000>a<00:01.200>");
    assert_eq!(out, "[00:01.000]<00:01.000>a<00:01.200>");
    // 全部行均不可转换 → 空串（convertedCount==0）。
    assert_eq!(convert_plugin_lx_lyric("随便写写"), "");
}

#[test]
fn kuwo_octal_offsets() {
    // [kuwo: 44] → 八进制 36 → offset=3、offset2=6；
    // kuwo 模式（插件语义，不叠加行起始）：
    // start=|floor((3+9)/6)|=2 → 00:00.002；end=|floor(-6/12)|=floor(-0.5)=-1→abs 1 → 00:00.003。
    let src = "[kuwo: 44]\n[00:10.000]<3,9>ab";
    let out = convert_plugin_lx_lyric(src);
    assert_eq!(out, "[00:10.000]<00:00.002>ab<00:00.003>");
    // lx 主链路语义：叠加行起始 10000 → 10002。
    let out = convert_lx_lyric(src);
    assert_eq!(out, "[00:10.000]<00:10.002>ab<00:10.003>");
    // 无标签时 a<-500 数值探测判为 kuwo（offset 1/1）：
    // start=|floor((-1000+200)/2)|=400；end=|floor(-1200/2)|+400=1000。
    let src = "[00:10.000]<-1000,200>x";
    assert_eq!(
        convert_plugin_lx_lyric(src),
        "[00:10.000]<00:00.400>x<00:01.000>"
    );
}

#[test]
fn lx_skips_separator_lines() {
    // 差异点 2：lx 主链路跳过纯分隔行，插件语义保留。
    let src = "[00:01.000]<0,100>a\n[00:02.000]/——/";
    assert_eq!(convert_lx_lyric(src).lines().count(), 1);
    let src2 = "[00:01.000]<0,100>a";
    assert_eq!(
        convert_plugin_lx_lyric(src2),
        "[00:01.000]<00:01.000>a<00:01.100>"
    );
}

#[test]
fn kugou_krc_absolute_preferred_when_markers_match_line() {
    // 首标记 0 与行起始差 1000ms；relative 同值 → 同分取 absolute。
    let out = convert_kugou_krc("[1000,500](0,100)a(100,200)b");
    assert_eq!(out, "[00:01.000]<00:01.000>a<00:01.100>b<00:01.300>");
    // 非法行 / 无逐字行跳过。
    assert_eq!(convert_kugou_krc("[1000,500]无标记\n垃圾行"), "");
    assert!(!is_kugou_krc_like("[00:01.000]普通 LRC"));
    assert!(is_kugou_krc_like("[1000,500](0,100)a"));
}

#[test]
fn kugou_krc_relative_wins_when_absolute_drifts() {
    // 负首标记 → absolute 起点越行首被重罚，relative（行起始+offset）胜出。
    let out = convert_kugou_krc("[1000,500](-1000,100)a(-900,100)b");
    assert_eq!(out, "[00:01.000]<00:00.000>a<00:00.100>b<00:00.200>");
}

#[test]
fn build_lrc_lines_routing_and_parsing() {
    let krc = "[1000,500](0,100)a(100,200)b";
    let lines = build_lrc_lines(krc, "kugou");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].time_ms, 1000);
    assert_eq!(lines[0].text, "<00:01.000>a<00:01.100>b<00:01.300>");
    // 自动探测：krc 形态无需 hint。
    assert_eq!(build_lrc_lines(krc, ""), lines);
    // lx hint 路由 LX 语义。
    let lines = build_lrc_lines("[00:10.000]<0,50>嗯", "lx");
    assert_eq!(lines[0].time_ms, 10_000);
    assert_eq!(lines[0].text, "<00:10.000>嗯<00:10.050>");
    // 无可转换内容 → 空。
    assert!(build_lrc_lines("乱七八糟", "lx").is_empty());
}

#[test]
fn entry_candidate_scoring() {
    // 无 kuwo 标签时双候选仍同场竞争：负起点令 relative 记 1M 无效分，
    // kuwo(offset 1/1) 胜出——e1 start=|floor(-150/2)|=75 end=|floor(-50/2)|+75=100；
    // e2 start=|floor(15/2)|=7 回退钳前值 75、end=|floor(5/2)|+7=9 归一钳 start=75。
    let out = convert_plugin_lx_lyric("[00:00.000]<-100,-50>a<10,5>b");
    assert_eq!(out, "[00:00.000]<00:00.075>a<00:00.075>b<00:00.075>");
}

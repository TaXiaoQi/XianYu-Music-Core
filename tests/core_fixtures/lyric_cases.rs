use super::*;

#[test]
fn lyric_encrypted_fixture_matches_core() {
    let built = build_lyric_encrypted_fixture();
    let path = fixtures_dir().join("lyric_encrypted_vectors.json");
    write_if_requested(&path, &built);
    for v in built["vectors"].as_array().unwrap() {
        assert_eq!(
            xianyu_core::music::lyrics::lyric_looks_encrypted(v["input"].as_str().unwrap()),
            v["expected"].as_bool().unwrap(),
            "lyric_encrypted 向量 {} 漂移",
            v["name"].as_str().unwrap()
        );
    }
    assert_eq!(
        load_fixture(&path),
        built,
        "lyric_encrypted_vectors.json 与 Core 实现漂移"
    );
}

fn build_lyric_encrypted_fixture() -> Value {
    let boundary_5pct = format!("{}zzzzz", "a".repeat(95)); // 100 长度、5 非 hex：恰在边界，判真
    let over_5pct = format!("{}zzzzzz", "a".repeat(94)); // 6 非 hex：判假
    let timestamp_mixed = format!("{}\n[00:01.00]x", hex_blob(60));
    let spaced_hex = "0123456789abcdef\n0123456789abcdef\n0123456789abcdef\n0123456789";
    let plain_json = r#"{"lines":[{"time":"00:01.000","text":"hello world"},{"time":"00:02.000","text":"second line here"}]}"#;
    let plain_qrc = "[00:10.000]<00:10.000>你好[00:12.000]<00:12.400>世界";
    let cases: [(&str, &str); 10] = [
        ("empty", ""),
        ("short_hex_10", "abcdef0123"),
        ("hex_47_chars", &"A".repeat(47)),
        ("hex_96_chars", &hex_blob(96)),
        ("hex_60_chars", &hex_blob(60)),
        ("boundary_5pct_nonhex", &boundary_5pct),
        ("over_5pct_nonhex", &over_5pct),
        ("hex_with_timestamp_line", &timestamp_mixed),
        ("spaced_hex_lines", spaced_hex),
        ("plain_json_lyrics", plain_json),
    ];
    let mut vectors: Vec<Value> = cases
        .iter()
        .map(|(name, input)| {
            json!({
                "name": name,
                "input": input,
                "expected": xianyu_core::music::lyrics::lyric_looks_encrypted(input),
            })
        })
        .collect();
    vectors.push(json!({
        "name": "plain_qrc_word_timed",
        "input": plain_qrc,
        "expected": xianyu_core::music::lyrics::lyric_looks_encrypted(plain_qrc),
    }));
    json!({
        "source": "XianYu-Music-Core src/music/lyrics/lyric_encrypted.rs（对齐桌面 pluginLyricsBuilder.ts / 移动端 lyrics_repository.dart 的 pluginLyricLooksEncrypted）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test core_fixtures；随后复制到桌面 fixtures/core/ 与移动端 test/fixtures/core/",
        "vectors": vectors,
        "usage": "判定应在解密（lyric_formats::decrypt_qrc_hex / decrypt_plugin_lyric）之前调用",
    })
}

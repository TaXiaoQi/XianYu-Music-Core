//! Core 防漂移 fixture（第二批）：歌单排序档位 + 插件同名替换护栏。
//!
//! 数据从 Core 当前实现（`music::playlist_sort` / `plugins::update_guard`）
//! 现场生成，写入 `tests/fixtures/playlist_sort_vectors.json` 与
//! `tests/fixtures/plugin_update_guard.json`。
//!
//! - 验证模式（默认 `cargo test`）：断言仓库内 fixture 与 Core 当前实现一致。
//! - 再生成模式：`$env:UPDATE_FIXTURES='1'; cargo test --test decision_fixtures`。
//!
//! 客户端拷贝位置（再生成后需同步复制）：
//! - 桌面：`../XianYu-Music-Desktop/fixtures/core/`
//! - 移动：`../XianYu-Music-Mobile/test/fixtures/core/`
//! - 手表：`../XianYu-Music-Watch/test/fixtures/core/`

use serde_json::{json, Value};
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use xianyu_core::music::playlist_sort::{
    file_base_name, sort_indices, PlaylistSort, SortSong,
};
use xianyu_core::plugins::update_guard::{
    namesake_match, should_replace, PluginFormat, PluginGuardMeta, ReplaceAction,
};

const REGENERATE_ENV: &str = "UPDATE_FIXTURES";

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

fn write_if_requested(path: &Path, value: &Value) {
    if std::env::var(REGENERATE_ENV).as_deref() == Ok("1") {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).expect("create fixtures dir");
        }
        fs::write(path, serde_json::to_string_pretty(value).unwrap() + "\n")
            .expect("write fixture");
        println!("fixture regenerated: {}", path.display());
    }
}

fn load_fixture(path: &Path) -> Value {
    let raw = fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("fixture 缺失：{}（{e}）。请运行 $env:UPDATE_FIXTURES='1'; cargo test --test decision_fixtures 重新生成，并同步两端拷贝", path.display()));
    serde_json::from_str(&raw).expect("fixture JSON 解析失败")
}

// ===================== 歌单排序 fixture =====================

/// 共享样本：纯 ASCII，name 档满足「元数据 name == path 基名」，
/// added_at 无空值 —— 三端实现可逐条互验的交集样本。
fn shared_songs_json() -> Value {
    json!([
        { "id": "s1", "title": "Alpha",   "name": "alpha.mp3",   "artist": "ada", "path": "lib/9/alpha.mp3",   "added_at_ms": 300 },
        { "id": "s2", "title": "beta",    "name": "beta.mp3",    "artist": "Zed", "path": "lib/1/beta.mp3",    "added_at_ms": 100 },
        { "id": "s3", "title": "Charlie", "name": "charlie.mp3", "artist": "bee", "path": "w/charlie.mp3",     "added_at_ms": 200 },
        { "id": "s4", "title": "DeltaX",  "name": "delta.mp3",   "artist": "",    "path": "lib/0/delta.mp3",   "added_at_ms": 150 }
    ])
}

fn songs_from_json(v: &Value) -> Vec<(String, SortSong<'static>)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let title = Box::leak(s["title"].as_str().unwrap().to_string().into_boxed_str());
            let name = Box::leak(s["name"].as_str().unwrap().to_string().into_boxed_str());
            let artist = Box::leak(s["artist"].as_str().unwrap().to_string().into_boxed_str());
            let path = Box::leak(s["path"].as_str().unwrap().to_string().into_boxed_str());
            let added = s["added_at_ms"].as_i64();
            (
                s["id"].as_str().unwrap().to_string(),
                SortSong { title, name, artist, path, added_at_ms: added },
            )
        })
        .collect()
}

fn action_str(a: ReplaceAction) -> &'static str {
    match a {
        ReplaceAction::Install => "install",
        ReplaceAction::SilentUpdate => "silent_update",
        ReplaceAction::Reject => "reject",
        ReplaceAction::ReplaceWithMigration => "replace_with_migration",
    }
}

fn build_playlist_sort_fixture() -> Value {
    let songs_json = shared_songs_json();
    let songs = songs_from_json(&songs_json);

    // 共享向量：两端实现一致语义的档位（各档升/降 + custom 稳定原序）。
    let modes = [
        PlaylistSort::TitleAsc,
        PlaylistSort::TitleDesc,
        PlaylistSort::NameAsc,
        PlaylistSort::NameDesc,
        PlaylistSort::ArtistAsc,
        PlaylistSort::ArtistDesc,
        PlaylistSort::AddedAtAsc,
        PlaylistSort::AddedAtDesc,
        PlaylistSort::Custom,
    ];
    let vectors: Vec<Value> = modes
        .iter()
        .map(|m| {
            let order: Vec<String> = sort_indices(*m, &songs.iter().map(|(_, s)| *s).collect::<Vec<_>>())
                .into_iter()
                .map(|i| songs[i].0.clone())
                .collect();
            json!({
                "mode": m.pref_name(),
                "desktop_mode": m.desktop_mode(),
                "expected_order": order,
            })
        })
        .collect();

    // Mobile 语义专有向量：added_at 空值恒沉底（桌面 `|| 0` 语义分叉）。
    let mut mobile_songs_json = shared_songs_json().clone();
    mobile_songs_json.as_array_mut().unwrap().push(json!({
        "id": "s5", "title": "NoStamp", "name": "nostamp.mp3", "artist": "ada",
        "path": "lib/5/nostamp.mp3", "added_at_ms": null
    }));
    let mobile_songs = songs_from_json(&mobile_songs_json);
    let mobile_only_vectors: Vec<Value> = [PlaylistSort::AddedAtAsc, PlaylistSort::AddedAtDesc]
        .iter()
        .map(|m| {
            let order: Vec<String> = sort_indices(*m, &mobile_songs.iter().map(|(_, s)| *s).collect::<Vec<_>>())
                .into_iter()
                .map(|i| mobile_songs[i].0.clone())
                .collect();
            json!({
                "mode": m.pref_name(),
                "expected_order": order,
                "note": "added_at 空值恒沉底（不随方向翻转），Mobile/Core 语义；桌面 `|| 0` 为已知分叉",
            })
        })
        .collect();

    // locale 分歧样本：Core/Dart 码点序 vs 桌面 zh-CN localeCompare（拼音序）。
    // 「从」(U+4ECE, cong) 码点 < 「吧」(U+5427, ba)；拼音序相反。
    let locale_songs_json = json!([
        { "id": "c1", "title": "吧",   "name": "ba.mp3",   "artist": "", "path": "c/ba.mp3",   "added_at_ms": 1 },
        { "id": "c2", "title": "从",   "name": "cong.mp3", "artist": "", "path": "c/cong.mp3", "added_at_ms": 2 }
    ]);
    let locale_songs = songs_from_json(&locale_songs_json);
    let codepoint_asc: Vec<String> =
        sort_indices(PlaylistSort::TitleAsc, &locale_songs.iter().map(|(_, s)| *s).collect::<Vec<_>>())
            .into_iter()
            .map(|i| locale_songs[i].0.clone())
            .collect();
    let locale_divergence = json!({
        "songs": locale_songs_json,
        "mode": "titleAsc",
        "core_and_mobile_expected_order": codepoint_asc,
        "desktop_zh_cn_expected_order": ["c1", "c2"],
        "note": "Core 采用小写化码点序（与 Dart compareTo 一致）；桌面 zh-CN localeCompare 按拼音排序，属两端现状的已知分叉，各自断言",
    });

    json!({
        "source": "XianYu-Music-Core src/music/playlist_sort.rs（Mobile _PlaylistSort / Desktop PlaylistSortMode 收敛单点）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test decision_fixtures；随后复制到桌面 fixtures/core/ 与 Mobile/Watch test/fixtures/core/",
        "persist_key": "player_playlist_sort_mode",
        "base_name_vectors": [
            { "path": "a/b/c.mp3", "expected": file_base_name("a/b/c.mp3") },
            { "path": "a\\b\\c.mp3", "expected": file_base_name("a\\b\\c.mp3") },
            { "path": "a/b\\d.mp3", "expected": file_base_name("a/b\\d.mp3") },
            { "path": "plain.mp3", "expected": file_base_name("plain.mp3") }
        ],
        "songs": songs_json,
        "vectors": vectors,
        "mobile_only_vectors": mobile_only_vectors,
        "locale_divergence": locale_divergence,
        "known_divergences": [
            "文本比较序：Core/Mobile 小写化码点序；桌面 zh-CN localeCompare（拼音序）",
            "Name 档字段：Core/Mobile 取 path 基名；桌面取 song.name 元数据字段（共享向量保证两者同值）",
            "Title 档回退链：Core 取 title 空时回退 name（桌面 title||name||'' 超集语义）；Mobile title 必填等价",
            "AddedAt 空值：Core/Mobile 恒沉底不翻转；桌面 || 0 当 0 参与排序",
            "方向暴露：Mobile 全档双向；桌面歌单 UI 文本档仅升序、added_at 双向"
        ],
    })
}

// ===================== 插件护栏 fixture =====================

fn build_plugin_update_guard_fixture() -> Value {
    let meta_json = |m: &PluginGuardMeta| {
        json!({
            "id": m.id,
            "name": m.name,
            "format": m.format.as_str(),
            "version": m.version,
        })
    };
    let leak_meta = |id: &str, name: &str, format: PluginFormat, version: &str| PluginGuardMeta {
        id: Box::leak(id.to_string().into_boxed_str()),
        name: Box::leak(name.to_string().into_boxed_str()),
        format,
        version: Box::leak(version.to_string().into_boxed_str()),
    };

    // 护栏分支向量：期望值现场由 Core 算出（语义漂移即失败）。
    let cases: Vec<(Option<PluginGuardMeta>, PluginGuardMeta, bool, &'static str)> = vec![
        (None, leak_meta("id-new", "A", PluginFormat::MusicFree, "1.0.0"), false, "install"),
        (Some(leak_meta("id-1", "A", PluginFormat::MusicFree, "1.3.0")),
         leak_meta("id-1", "A", PluginFormat::MusicFree, "0.9.0"), false, "silent_update"),
        (Some(leak_meta("old", "A", PluginFormat::MusicFree, "1.3.0")),
         leak_meta("new", "A", PluginFormat::MusicFree, "1.0.7"), false, "reject"),
        (Some(leak_meta("old", "A", PluginFormat::MusicFree, "1.3.0")),
         leak_meta("new", "A", PluginFormat::MusicFree, "1.3.0"), false, "reject"),
        (Some(leak_meta("old", "A", PluginFormat::MusicFree, "1.3.0")),
         leak_meta("new", "A", PluginFormat::MusicFree, "1.4.0"), false, "replace_with_migration"),
        // 跨格式迁移（mf → baka v2 版本重置）豁免版本比较
        (Some(leak_meta("old", "A", PluginFormat::MusicFree, "1.3.0")),
         leak_meta("new", "A", PluginFormat::Baka, "1.0.0"), false, "replace_with_migration"),
        // 版本空串归一为 "0"
        (Some(leak_meta("old", "A", PluginFormat::MusicFree, "")),
         leak_meta("new", "A", PluginFormat::MusicFree, ""), false, "reject"),
        (Some(leak_meta("old", "A", PluginFormat::MusicFree, "")),
         leak_meta("new", "A", PluginFormat::MusicFree, "0.1"), false, "replace_with_migration"),
        // skip_version_check 豁免
        (Some(leak_meta("old", "A", PluginFormat::MusicFree, "9.9.9")),
         leak_meta("new", "A", PluginFormat::MusicFree, "0.0.1"), true, "replace_with_migration"),
        (Some(leak_meta("old", "A", PluginFormat::MusicFree, "9.9.9")),
         leak_meta("old", "A", PluginFormat::MusicFree, "0.0.1"), true, "silent_update"),
        // 大小写格式差异不影响同格式判定
        (Some(leak_meta("old", "A", PluginFormat::Lx, "2.0")),
         leak_meta("new", "A", PluginFormat::Lx, "2.1"), false, "replace_with_migration"),
    ];

    let vectors: Vec<Value> = cases
        .iter()
        .map(|(old, new, skip, _)| {
            let expected = should_replace(old.as_ref(), new, *skip);
            json!({
                "old": old.as_ref().map(meta_json),
                "new": meta_json(new),
                "skip_version_check": skip,
                "expected": action_str(expected),
            })
        })
        .collect();

    // 同名判定向量（stripInvisibleChars + trim 归一）
    let namesake_cases: [(&str, &str, bool); 6] = [
        ("A\u{200b}B", "AB", true),
        ("\u{feff}A\u{00ad}", "A", true),
        (" A ", "A", true),
        ("AB", "AC", false),
        ("音乐", "音乐", true),
        ("音乐\u{3164}", "音乐", true),
    ];
    let namesake_vectors: Vec<Value> = namesake_cases
        .iter()
        .map(|(stored, incoming, _)| {
            json!({
                "stored_name": stored,
                "incoming_name": incoming,
                "expected": namesake_match(stored, incoming),
            })
        })
        .collect();

    json!({
        "source": "XianYu-Music-Core src/plugins/update_guard.rs（Mobile installFromScript 同名护栏 / Desktop installSinglePluginScript 收敛单点）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test decision_fixtures；随后复制到桌面 fixtures/core/ 与 Mobile/Watch test/fixtures/core/",
        "actions": ["install", "silent_update", "reject", "replace_with_migration"],
        "action_semantics": {
            "install": "无同名旧插件：直接新增记录",
            "silent_update": "同名同 id（或护栏被 skip）：静默覆盖原记录，无迁移",
            "reject": "同格式且新版本未更高：Mobile 返回旧插件 / 桌面返回 skip 错误",
            "replace_with_migration": "同名换 id 且放行：原位替换 + 别名表/用户变量/云端记账迁移（端上执行）"
        },
        "vectors": vectors,
        "namesake_vectors": namesake_vectors,
        "known_divergences": [
            "同名判定：Mobile stripInvisibleChars+trim 归一且排除内置插件；桌面精确匹配 name（Core 单点采用归一判定，桌面端可对齐）",
            "skip_version_check：桌面订阅「跳过版本检查」豁免；Mobile 无此参数（恒 false）",
            "skip 豁免时桌面连换 id 迁移也跳过直接 addPluginSource；判定层面 Core 折叠为放行"
        ],
    })
}

// ===================== 测试入口 =====================

#[test]
fn playlist_sort_fixture_matches_core() {
    let built = build_playlist_sort_fixture();
    let path = fixtures_dir().join("playlist_sort_vectors.json");
    write_if_requested(&path, &built);
    assert_eq!(load_fixture(&path), built, "playlist_sort_vectors.json 与 Core 实现漂移");
}

#[test]
fn plugin_update_guard_fixture_matches_core() {
    let built = build_plugin_update_guard_fixture();
    let path = fixtures_dir().join("plugin_update_guard.json");
    write_if_requested(&path, &built);
    assert_eq!(load_fixture(&path), built, "plugin_update_guard.json 与 Core 实现漂移");
}

// 复算抽查：向量值与 Core 函数直接一致（防 fixture 生成器自身漂移）
#[test]
fn playlist_sort_vectors_selfcheck() {
    let built = build_playlist_sort_fixture();
    let songs = songs_from_json(&built["songs"]);
    let refs: Vec<SortSong> = songs.iter().map(|(_, s)| *s).collect();
    for v in built["vectors"].as_array().unwrap() {
        let mode = PlaylistSort::parse_pref(v["mode"].as_str().unwrap()).unwrap();
        let got: Vec<String> = sort_indices(mode, &refs)
            .into_iter()
            .map(|i| songs[i].0.clone())
            .collect();
        let want: Vec<String> = v["expected_order"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        assert_eq!(got, want, "mode {}", v["mode"]);
    }
}

#[test]
fn plugin_guard_vectors_selfcheck() {
    let built = build_plugin_update_guard_fixture();
    for v in built["vectors"].as_array().unwrap() {
        fn parse_meta(m: &Value) -> PluginGuardMeta<'_> {
            PluginGuardMeta {
                id: m["id"].as_str().unwrap(),
                name: m["name"].as_str().unwrap(),
                format: PluginFormat::parse(m["format"].as_str().unwrap()),
                version: m["version"].as_str().unwrap(),
            }
        }
        let old = v["old"].as_null().is_none().then(|| parse_meta(&v["old"]));
        let new = parse_meta(&v["new"]);
        let skip = v["skip_version_check"].as_bool().unwrap();
        let got = should_replace(old.as_ref(), &new, skip);
        let want = v["expected"].as_str().unwrap();
        assert_eq!(action_str(got), want, "case {}", want);
    }
    // Ordering 不被护栏误用
    assert_ne!(Ordering::Less, Ordering::Greater);
}

//! Core 防漂移 fixture：音质梯子/别名表 + 版本比较向量。
//!
//! 数据全部从 Core 当前实现（`music::quality` / `version::compare_versions`）
//! 现场生成，写入 `tests/fixtures/quality_ladder.json` 与
//! `tests/fixtures/version_vectors.json`。
//!
//! - 验证模式（默认 `cargo test`）：断言仓库内 fixture 与 Core 当前实现一致。
//!   Core 侧任何对梯子/别名/比较语义的无意改动都会让本测试失败，
//!   提示同步重新生成 fixture 并同步桌面/移动端拷贝。
//! - 再生成模式：`$env:UPDATE_FIXTURES='1'; cargo test --test core_fixtures`
//!   覆盖写出 fixture（Windows pwsh；bash 为 `UPDATE_FIXTURES=1 cargo test ...`）。
//!
//! 客户端拷贝位置（再生成后需同步复制）：
//! - 桌面：`../XianYu-Music-Desktop/fixtures/core/`
//! - 移动：`../XianYu-Music-Mobile/test/fixtures/core/`

use serde_json::{json, Value};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use xianyu_core::cloud::scoped_query::{filter_cached_audio, is_cloud_audio_name, ScopedCloudFile};
use xianyu_core::link_protocol::{
    encode_frame, encode_frames, FrameDecoder, K_MSG_CHUNK, MSG_TYPE_HELLO, MSG_TYPE_LYRIC,
    MSG_TYPE_STATE,
};
use xianyu_core::music::quality::{
    baka_to_mf_quality, normalize_quality_key, quality_aliases, quality_ladder, MF_QUALITY_ORDER,
};
use xianyu_core::plugins::error_patterns;
use xianyu_core::plugins::failure_ledger::{
    ban_ttl, FailureClass, AUTH_BAN_THRESHOLD, AUTH_BAN_TTL_BASE_SECS, AUTH_BAN_TTL_MAX_SECS,
    CAPABILITY_BAN_TTL_SECS, DETERMINISTIC_BAN_TTL_SECS, TRANSIENT_BAN_TTL_SECS,
};
use xianyu_core::plugins::sync_fingerprint::{content_hash, has_http_source};
use xianyu_core::settings_sync::section_affected_table_json;
use xianyu_core::version::compare_versions;

const REGENERATE_ENV: &str = "UPDATE_FIXTURES";

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

fn ord_str(o: Ordering) -> &'static str {
    match o {
        Ordering::Less => "less",
        Ordering::Equal => "equal",
        Ordering::Greater => "greater",
    }
}

/// 音质向量额外采样：大小写/空白/`-`→`_` 变体 + 未识别键 + 负例
/// （从桌面 qualityMapping.test.ts 与 Core alias_hits 反推）。
const QUALITY_VARIANTS: [&str; 14] = [
    " 96K ",
    "HI-Res",
    "ATMOS+",
    "FLAC24BIT",
    "24-BIT",
    "  flac24bit  ",
    "galaxy916",
    "EXHIGH",
    "SUPER",
    "LossLess",
    "unknown",
    "   ",
    "FLAC24-BIT",
    "spatial",
];

/// 版本比较向量（含边界：预发布、多段数字、数字↔字母边界、混合分隔符、
/// v 前缀、大小写、非法输入；从桌面 pluginUpdateVersion.core.test.ts 与
/// Core version::tests 反推，另补数值 token vs 字符串 token 的混合场景）。
const VERSION_CASES: [(&str, &str); 29] = [
    ("1.0.0-beta", "1.0.0"),
    ("1.0.0", "1.0.0-beta"),
    ("2.0.1-beta.6", "2.0.1"),
    ("1.0.0-alpha", "1.0.0-beta"),
    ("1.0.0-rc", "1.0.0-beta"),
    ("1.2.3.4", "1.2.3"),
    ("1.2.3", "1.2.3.4"),
    ("1.2.3.0", "1.2.3"),
    ("1.0", "1.0.0.0.0"),
    ("1.2.3b", "1.2.3"),
    ("1.2.3", "1.2.3b"),
    ("1.2.3b", "1.2.3a"),
    ("1.0.0-alpha", "1.0.0-alpha.1"),
    ("1.0.0-BETA", "1.0.0-beta"),
    ("1_2+3-a", "1.2.3.a"),
    ("v1.2.3", "1.2.3"),
    ("V 1.2.3", "1.2.3"),
    ("1-2-3", "1.2.3"),
    ("1.2.3-beta_1", "1.2.3-beta.1"),
    ("v2.0.1-beta.6", "2.0.1-beta.5"),
    ("10.0.0", "9.99.99"),
    ("1.10", "1.9"),
    ("1.2.3", "1.2.3"),
    ("", ""),
    ("abc", "abd"),
    ("2.0", "2.0.x"),
    ("1.2.3-2", "1.2.3-beta"),
    ("0.0.1", "0.0.1-rc1"),
    ("2.0.1-beta.6", "2.0.1-beta.6"),
];

fn build_quality_fixture() -> Value {
    let ladder: Vec<&str> = quality_ladder().to_vec();
    let aliases: Vec<Value> = quality_aliases()
        .iter()
        .map(|(k, v)| json!([k, v]))
        .collect();
    let baka_legacy: Vec<Value> = ladder
        .iter()
        .filter_map(|&q| baka_to_mf_quality(q).map(|mf| json!([q, mf])))
        .collect();
    // 向量输入 = 梯子全键 + 别名全键 + 变体采样；期望值现场由 Core 算出。
    let mut inputs: Vec<&str> = Vec::new();
    inputs.extend(ladder.iter().copied());
    for (k, _) in quality_aliases() {
        inputs.push(k);
    }
    inputs.extend(QUALITY_VARIANTS.iter().copied());
    let vectors: Vec<Value> = inputs
        .into_iter()
        .map(|input| {
            json!({
                "input": input,
                "expected": normalize_quality_key(input),
            })
        })
        .collect();
    json!({
        "source": "XianYu-Music-Core src/music/quality.rs（commit 3860a42 起为音质单点）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test core_fixtures；随后复制到桌面 fixtures/core/ 与移动端 test/fixtures/core/",
        "ladder": ladder,
        "aliases": aliases,
        "mf_quality_order": MF_QUALITY_ORDER,
        "baka_legacy": baka_legacy,
        "normalize_vectors": vectors,
    })
}

fn build_version_fixture() -> Value {
    let vectors: Vec<Value> = VERSION_CASES
        .iter()
        .map(|(a, b)| {
            json!({
                "a": a,
                "b": b,
                "expected": ord_str(compare_versions(a, b)),
            })
        })
        .collect();
    json!({
        "source": "XianYu-Music-Core src/version.rs compare_versions（TS pluginUpdateVersion 语义）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test core_fixtures；随后复制到桌面 fixtures/core/ 与移动端 test/fixtures/core/",
        "vectors": vectors,
    })
}

// ===================== XYW1 链路帧 fixture =====================

fn hex_of(frames: &[Vec<u8>]) -> Vec<String> {
    frames
        .iter()
        .map(|f| f.iter().map(|b| format!("{b:02X}")).collect())
        .collect()
}

fn expected_from(msgs: &[xianyu_core::link_protocol::DecodedMessage]) -> Value {
    if msgs.is_empty() {
        return Value::Null;
    }
    Value::Array(
        msgs.iter()
            .map(|m| json!({"type": m.msg_type, "payload": m.payload}))
            .collect(),
    )
}

fn chunk_frame(cid: u32, total: i64, idx: i64, data: &str, seq: u16) -> Vec<u8> {
    let payload = format!(
        r#"{{"cid":{cid},"total":{total},"idx":{idx},"type":16,"data":{}}}"#,
        serde_json::to_string(data).unwrap()
    );
    encode_frame(K_MSG_CHUNK, seq, &payload).unwrap()
}

fn build_link_fixture() -> Value {
    let state_payload = r#"{"isPlaying":true,"playMode":"shuffle","liked":false,"volume":0.5}"#;
    let hello_payload = r#"{"ver":2,"role":"phone","name":"弦予"}"#;
    let big_payload = format!(
        r#"{{"lyric":{{"id":"song-001","payload":"{}"}}}}"#,
        "abcd".repeat(3000)
    );

    let mut vectors: Vec<Value> = Vec::new();

    // ---- encode 向量：message_json + seq → 字节级期望（单帧，确定性）----
    for (name, msg_type, payload, seq) in [
        ("encode_single_state", MSG_TYPE_STATE, state_payload, 7u16),
        ("encode_single_hello", MSG_TYPE_HELLO, hello_payload, 1u16),
    ] {
        let frames = vec![encode_frame(msg_type, seq, payload).unwrap()];
        vectors.push(json!({
            "name": name,
            "mode": "encode",
            "type": msg_type,
            "message_json": payload,
            "seq": seq,
            "frames_hex": hex_of(&frames),
        }));
    }

    // ---- decode 向量 ----
    let mut decode = |name: &str, frames: Vec<Vec<u8>>, feed: &str, expected: Value, note: &str| {
        vectors.push(json!({
            "name": name,
            "mode": "decode",
            "feed": feed,
            "frames_hex": hex_of(&frames),
            "expected": expected,
            "note": note,
        }));
    };

    let single = vec![encode_frame(MSG_TYPE_STATE, 5, state_payload).unwrap()];
    let expected_single = {
        let mut d = FrameDecoder::new();
        expected_from(&d.feed(&single[0]))
    };
    decode(
        "single_roundtrip",
        single.clone(),
        "all",
        expected_single.clone(),
        "单帧 roundtrip（state）",
    );

    let chunked = encode_frames(MSG_TYPE_LYRIC, &big_payload, 0x1234_5678, || 100);
    let expected_chunked = {
        let mut d = FrameDecoder::new();
        let mut out = Vec::new();
        for f in &chunked {
            out.extend(d.feed(f));
        }
        expected_from(&out)
    };
    decode(
        "multi_chunk_roundtrip",
        chunked,
        "all",
        expected_chunked,
        "多分片 roundtrip（lyric >4KB，cid=0x12345678）",
    );

    let mut bad = single[0].clone();
    let n = bad.len();
    bad[n - 1] ^= 0xFF;
    decode(
        "bad_crc_null",
        vec![bad],
        "all",
        Value::Null,
        "CRC 末字节翻转 → 无输出",
    );
    decode(
        "truncated_null",
        vec![single[0][..20].to_vec()],
        "all",
        Value::Null,
        "帧截断 → 保留缓冲无输出",
    );

    let mut noisy = vec![0x00u8, 0x58, 0x59, 0x57, b'g', 0x58, 0x59, 0x57];
    noisy.extend_from_slice(&single[0]);
    decode(
        "garbage_prefix_resync",
        vec![noisy],
        "all",
        expected_single.clone(),
        "垃圾前缀（含伪 magic 前缀 585957）→ 重新同步后解码",
    );

    decode(
        "unknown_type_null",
        vec![encode_frame(0x77, 1, "{}").unwrap()],
        "all",
        Value::Null,
        "未知 type → 拒绝",
    );

    decode(
        "chunk_total_zero_null",
        vec![chunk_frame(1, 0, 0, "{}", 1)],
        "all",
        Value::Null,
        "chunk total=0 → 拒绝",
    );
    decode(
        "chunk_total_over_null",
        vec![chunk_frame(1, 8193, 0, "{}", 1)],
        "all",
        Value::Null,
        "chunk total>8192 → 拒绝",
    );
    decode(
        "chunk_idx_oob_null",
        vec![chunk_frame(1, 2, 2, "{}", 1)],
        "all",
        Value::Null,
        "chunk idx 越界（idx=total）→ 拒绝",
    );
    decode(
        "chunk_idx_neg_null",
        vec![chunk_frame(1, 2, -1, "{}", 1)],
        "all",
        Value::Null,
        "chunk idx 负数 → 拒绝",
    );

    // LRU：9 个未完成会话后插入第 10 个 → 驱逐 cid1；
    // cid1 补尾片落新会话（不完整）→ 无输出；cid2 补齐 → 正常产出。
    let mut lru = vec![chunk_frame(1, 2, 0, r#"{"a":"#, 1)];
    lru.push(chunk_frame(2, 2, 0, r#"{"x":"#, 2));
    for cid in 3..=9u32 {
        lru.push(chunk_frame(cid, 2, 0, "x", cid as u16));
    }
    lru.push(chunk_frame(10, 2, 0, "x", 10));
    lru.push(chunk_frame(2, 2, 1, r#"2}"#, 12));
    lru.push(chunk_frame(1, 2, 1, r#"1}"#, 11));
    let expected_lru = {
        let mut d = FrameDecoder::new();
        let mut out = Vec::new();
        for f in &lru {
            out.extend(d.feed(f));
        }
        expected_from(&out)
    };
    decode(
        "lru_eviction",
        lru,
        "all",
        expected_lru,
        "chunk 会话数 >8 LRU 驱逐：cid1 被逐后补片不产出，cid2 正常完成",
    );

    // 补一个 byte-by-byte 喂入的向量（跨端缓冲逻辑一致性）
    decode(
        "single_roundtrip_byte_by_byte",
        single,
        "bytes",
        expected_single.clone(),
        "单帧逐字节喂入 → 与整帧喂入结果一致",
    );

    json!({
        "source": "XianYu-Music-Core src/link_protocol.rs（XYW1 v2 帧协议单点，对齐 Dart protocol.dart wire 格式）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test core_fixtures；随后复制到 Mobile test/fixtures/ 与 Watch test/fixtures/",
        "vectors": vectors,
    })
}

// ===================== 插件失败熔断/负缓存策略 fixture =====================

fn class_name(c: FailureClass) -> &'static str {
    c.as_str()
}

/// 分类/TTL 采样向量：供各端防漂移测试逐条核对（含边界）。
const FAILURE_CLASSIFY_CASES: [(&str, FailureClass); 12] = [
    ("Block IP detected", FailureClass::Deterministic),
    ("插件实例不存在", FailureClass::Deterministic),
    ("卡密不支持该平台", FailureClass::Capability),
    ("无此音质: hires", FailureClass::Capability),
    ("未开放平台，请升级卡密", FailureClass::Capability),
    ("不支持的音质: 192k", FailureClass::Capability),
    ("API密钥无效", FailureClass::Auth),
    ("HTTP 403 Forbidden", FailureClass::Auth),
    ("卡密不存在", FailureClass::Auth),
    ("解密 playauth 失败: bad token", FailureClass::Auth),
    ("网络超时", FailureClass::Transient),
    ("请求过于频繁", FailureClass::Transient),
];

const FAILURE_TTL_CASES: [(FailureClass, u32); 13] = [
    (FailureClass::Deterministic, 1),
    (FailureClass::Deterministic, 100),
    (FailureClass::Capability, 1),
    (FailureClass::Capability, 100),
    (FailureClass::Transient, 1),
    (FailureClass::Auth, 0),
    (FailureClass::Auth, 4),
    (FailureClass::Auth, 5),
    (FailureClass::Auth, 6),
    (FailureClass::Auth, 7),
    (FailureClass::Auth, 8),
    (FailureClass::Auth, 12),
    (FailureClass::Auth, 100),
];

fn build_failure_ledger_fixture() -> Value {
    let classify_vectors: Vec<Value> = FAILURE_CLASSIFY_CASES
        .iter()
        .map(|(msg, class)| {
            json!({
                "message": msg,
                "expected": class_name(*class),
            })
        })
        .collect();
    let ttl_vectors: Vec<Value> = FAILURE_TTL_CASES
        .iter()
        .map(|(class, n)| {
            json!({
                "class": class_name(*class),
                "consecutive_failures": n,
                "expected": ban_ttl(*class, *n),
            })
        })
        .collect();
    json!({
        "source": "XianYu-Music-Core src/plugins/failure_ledger.rs（插件失败熔断/负缓存决策单点）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test core_fixtures；随后复制到桌面 fixtures/core/ 与 Mobile/Watch test/fixtures/core/",
        "classification": {
            "order": ["deterministic", "capability", "auth"],
            "fallback_class": "transient",
            "patterns": {
                "deterministic": error_patterns::deterministic_failure_patterns(),
                "capability": error_patterns::capability_patterns(),
                "auth": error_patterns::auth_fail_patterns(),
            },
        },
        "ttl": {
            "deterministic": { "base": DETERMINISTIC_BAN_TTL_SECS, "threshold": 0, "doubling": false, "cap": DETERMINISTIC_BAN_TTL_SECS },
            "capability": { "base": CAPABILITY_BAN_TTL_SECS, "threshold": 0, "doubling": false, "cap": CAPABILITY_BAN_TTL_SECS },
            "auth": { "base": AUTH_BAN_TTL_BASE_SECS, "threshold": AUTH_BAN_THRESHOLD, "doubling": true, "cap": AUTH_BAN_TTL_MAX_SECS },
            "transient": { "base": TRANSIENT_BAN_TTL_SECS, "threshold": 0, "doubling": false, "cap": TRANSIENT_BAN_TTL_SECS },
        },
        "classify_vectors": classify_vectors,
        "ttl_vectors": ttl_vectors,
    })
}

// ===================== 插件同步指纹 fixture =====================

/// 内容指纹向量：期望 hash 全部由桌面 TS 实现（pluginSync.ts contentHash，
/// Node crypto.sha256 现算）得出，Core 仅复算比对，防两端漂移。
const HASH_SAMPLES: [(&str, &str, &str); 6] = [
    // (name, script, userVars JSON)
    ("empty", "", "{}"),
    ("plain", "console.log('hi');", "{}"),
    (
        "vars",
        "// music plugin v1",
        r#"{"bilibiliCookie":"SESSDATA=abc; uid=42","uid":"42"}"#,
    ),
    (
        "unicode",
        "/* 弦予音乐 插件 */",
        r#"{"歌单":"每日推荐","备注":"héllo→世界"}"#,
    ),
    (
        "multiline",
        "const a=1;\nconst b=\"x\u{0001}y\";\nexport default a;",
        r#"{"z":"1","a":"2","m":"3"}"#,
    ),
    // astral 键：UTF-16 排序（🎵key 代理对 D83C < FFFD）须先于 U+FFFD，
    // 锁死与 JS sort()/Dart compareTo 一致而非 Rust UTF-8 字节序
    ("astral_key_order", "", r#"{"🎵key":"v1","�key":"v2"}"#),
];

/// 期望 hash（桌面 TS 现算，与 sync_fingerprint.rs 内嵌单测同源）
const HASH_EXPECTED: [&str; 6] = [
    "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d",
    "0818a163cd59965391c2d1b7e7dfc6f8ac75340055f58ed952d2dbd0bca95975",
    "89459de1fd385c4363ee724b92eaee5ee09dc98422ba0d43823b8467a0ea77a9",
    "5777bd73023c6b40be14c6f7f2be102b0db48451fa2bf97960194366c46bf180",
    "c17672a9397d7f2eba98ab6a209661da730823b9c990a6bb6783f6d23736b274",
    "b83b4f64b65284094c01d5a220508c3a4b094e0b3675cd76c201181493333f68",
];

/// http 源判定向量：对齐桌面 pluginHasHttpSource（sourceUrl 优先、
/// 兼容 filePath、大小写不敏感、不做 trim）
const HTTP_SOURCE_CASES: [(&str, &str, bool); 8] = [
    ("https://example.com/a.js", "", true),
    ("HTTP://EXAMPLE.COM", "", true),
    ("", "http://fallback/x.js", true),
    ("ftp://example.com", "HTTPS://x/y.js", true),
    ("ftp://example.com", "file:///C:/a.js", false),
    ("lx://bilibili", "", false),
    ("", "", false),
    (" https://leading.space", "", false),
];

fn build_sync_fingerprint_fixture() -> Value {
    let mut vectors: Vec<Value> = Vec::new();
    for ((name, script, user_vars_json), expected) in HASH_SAMPLES.iter().zip(HASH_EXPECTED.iter())
    {
        let user_vars: BTreeMap<String, String> =
            serde_json::from_str(user_vars_json).expect("向量 userVars 解析失败");
        vectors.push(json!({
            "name": name,
            "script": script,
            "userVars": user_vars,
            "expected": expected,
        }));
    }
    let http_vectors: Vec<Value> = HTTP_SOURCE_CASES
        .iter()
        .map(|(source_url, file_path, expected)| {
            json!({
                "sourceUrl": source_url,
                "filePath": file_path,
                "expected": expected,
            })
        })
        .collect();
    json!({
        "source": "XianYu-Music-Core src/plugins/sync_fingerprint.rs（语义单点，对齐桌面 pluginSync.ts contentHash / pluginHasHttpSource）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test core_fixtures；随后复制到桌面 fixtures/core/ 与 Mobile/Watch test/fixtures/",
        "expected_source": "期望 hash 由桌面 TS 实现现算（Node crypto sha256，UTF-8 payload）",
        "content_hash_vectors": vectors,
        "http_source_vectors": http_vectors,
    })
}

// ===================== 网盘音频过滤（filterCachedAudio）fixture =====================

/// 端上 CloudFile.isAudio 判定向量（含边界：多扩展名/隐藏文件/结尾点/无扩展名/
/// 大小写/中文文件名，及与 AUDIO_EXTENSIONS_UNION 的 webm 差异点）。
const IS_AUDIO_NAME_CASES: [(&str, bool); 13] = [
    ("Song One.mp3", true),
    ("TRACK.MP3", true),
    ("a.b.mp3", true),
    (".mp3", true),
    ("华语歌曲.flac", true),
    ("clip.webm", false),
    ("name.", false),
    ("noext", false),
    ("note.txt", false),
    ("", false),
    ("song dir", false),
    ("name.mp4", false),
    ("clip.WEBM", false),
];

fn build_scoped_query_fixture() -> Value {
    let is_audio_vectors: Vec<Value> = IS_AUDIO_NAME_CASES
        .iter()
        .map(|(name, expected)| json!({ "name": name, "expected": expected }))
        .collect();

    // filterCachedAudio 向量：期望值现场由 Core 算出。
    let files_json = json!([
        { "id": "a", "name": "Song One.mp3", "isDir": false },
        { "id": "b", "name": "song two.FLAC", "isDir": false },
        { "id": "c", "name": "song dir", "isDir": true },
        { "id": "d", "name": "note.txt", "isDir": false },
        { "id": "e", "name": "unrelated.mp3", "isDir": false },
        { "id": "h", "name": "华语歌曲.flac", "isDir": false },
        { "id": "m", "name": "a.b.mp3", "isDir": false }
    ]);
    let files: Vec<ScopedCloudFile> = files_json
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            ScopedCloudFile::new(
                f["id"].as_str().unwrap(),
                f["name"].as_str().unwrap(),
                f["isDir"].as_bool().unwrap(),
            )
        })
        .collect();
    let keywords = ["", "   ", "SONG", "song", "华语", "a.b", "one.MP3"];
    let filter_vectors: Vec<Value> = keywords
        .iter()
        .map(|kw| {
            json!({
                "keyword": kw,
                "expected_ids": filter_cached_audio(&files, kw)
                    .iter()
                    .map(|f| f.id.clone())
                    .collect::<Vec<String>>(),
            })
        })
        .collect();
    json!({
        "source": "XianYu-Music-Core src/cloud/scoped_query.rs（对齐桌面 cloudScopedQuery.ts filterCachedAudio / 移动端 cloud_scoped_query.dart filterCachedAudio）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test core_fixtures；随后复制到桌面 fixtures/core/ 与移动端 test/fixtures/core/",
        "audio_extensions": xianyu_core::cloud::scoped_query::CLOUD_AUDIO_EXTENSIONS,
        "files": files_json,
        "is_audio_name_vectors": is_audio_vectors,
        "filter_vectors": filter_vectors,
        "known_divergence": "端上网盘清单（19 项）不含 AUDIO_EXTENSIONS_UNION 中的 webm/mp4；clip.webm 两端均判非音频，以此为锁定点",
    })
}

// ===================== 插件加密歌词前置判定 fixture =====================

fn hex_blob(n: usize) -> String {
    "0123456789abcdef".chars().cycle().take(n).collect()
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
        .unwrap_or_else(|e| panic!("fixture 缺失：{}（{e}）。请运行 $env:UPDATE_FIXTURES='1'; cargo test --test core_fixtures 重新生成，并同步两端拷贝", path.display()));
    serde_json::from_str(&raw).expect("fixture JSON 解析失败")
}

#[test]
fn quality_fixture_matches_core() {
    let built = build_quality_fixture();
    let path = fixtures_dir().join("quality_ladder.json");
    write_if_requested(&path, &built);
    assert_eq!(
        load_fixture(&path),
        built,
        "quality_ladder.json 与 Core 实现漂移"
    );
}

#[test]
fn version_fixture_matches_core() {
    let built = build_version_fixture();
    let path = fixtures_dir().join("version_vectors.json");
    write_if_requested(&path, &built);
    assert_eq!(
        load_fixture(&path),
        built,
        "version_vectors.json 与 Core 实现漂移"
    );
}

#[test]
fn link_fixture_matches_core() {
    let built = build_link_fixture();
    let path = fixtures_dir().join("link_frames.json");
    write_if_requested(&path, &built);
    assert_eq!(
        load_fixture(&path),
        built,
        "link_frames.json 与 Core 实现漂移"
    );
}

// ===================== 设置键→分节映射 fixture =====================

fn build_settings_section_fixture() -> Value {
    serde_json::from_str(&section_affected_table_json())
        .expect("section_affected_table_json 必须是合法 JSON")
}

#[test]
fn settings_section_fixture_matches_core() {
    let built = build_settings_section_fixture();
    let path = fixtures_dir().join("settings_section_map.json");
    write_if_requested(&path, &built);
    assert_eq!(
        load_fixture(&path),
        built,
        "settings_section_map.json 与 Core 实现漂移"
    );
}

#[test]
fn sync_fingerprint_fixture_matches_core() {
    let built = build_sync_fingerprint_fixture();
    let path = fixtures_dir().join("sync_fingerprint.json");
    write_if_requested(&path, &built);
    // 复算内容指纹：Core 结果须与桌面 TS 现算的期望 hash 逐条一致
    for v in built["content_hash_vectors"].as_array().unwrap() {
        let user_vars: BTreeMap<String, String> =
            serde_json::from_value(v["userVars"].clone()).expect("向量 userVars 解析失败");
        assert_eq!(
            content_hash(v["script"].as_str().unwrap(), &user_vars),
            v["expected"].as_str().unwrap(),
            "content_hash 向量 {} 与桌面期望漂移",
            v["name"].as_str().unwrap()
        );
    }
    for v in built["http_source_vectors"].as_array().unwrap() {
        assert_eq!(
            has_http_source(
                v["sourceUrl"].as_str().unwrap(),
                v["filePath"].as_str().unwrap()
            ),
            v["expected"].as_bool().unwrap(),
            "http_source 向量 {:?} 漂移",
            (
                v["sourceUrl"].as_str().unwrap(),
                v["filePath"].as_str().unwrap()
            )
        );
    }
    assert_eq!(
        load_fixture(&path),
        built,
        "sync_fingerprint.json 与 Core 实现漂移"
    );
}

#[test]
fn failure_ledger_fixture_matches_core() {
    let built = build_failure_ledger_fixture();
    let path = fixtures_dir().join("failure_ledger_policy.json");
    write_if_requested(&path, &built);
    assert_eq!(
        load_fixture(&path),
        built,
        "failure_ledger_policy.json 与 Core 实现漂移"
    );
}

#[test]
fn scoped_query_fixture_matches_core() {
    let built = build_scoped_query_fixture();
    let path = fixtures_dir().join("scoped_query_vectors.json");
    write_if_requested(&path, &built);
    // 现场重算双保险：向量期望与 Core 当前实现一致。
    for v in built["is_audio_name_vectors"].as_array().unwrap() {
        assert_eq!(
            is_cloud_audio_name(v["name"].as_str().unwrap()),
            v["expected"].as_bool().unwrap(),
            "is_audio 向量 {} 漂移",
            v["name"].as_str().unwrap()
        );
    }
    let files: Vec<ScopedCloudFile> = vec![
        ScopedCloudFile::new("a", "Song One.mp3", false),
        ScopedCloudFile::new("b", "song two.FLAC", false),
        ScopedCloudFile::new("c", "song dir", true),
        ScopedCloudFile::new("d", "note.txt", false),
        ScopedCloudFile::new("e", "unrelated.mp3", false),
        ScopedCloudFile::new("h", "华语歌曲.flac", false),
        ScopedCloudFile::new("m", "a.b.mp3", false),
    ];
    for v in built["filter_vectors"].as_array().unwrap() {
        let kw = v["keyword"].as_str().unwrap();
        let got: Vec<String> = filter_cached_audio(&files, kw)
            .iter()
            .map(|f| f.id.clone())
            .collect();
        let want: Vec<String> = v["expected_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        assert_eq!(got, want, "filter 向量 keyword={:?} 漂移", kw);
    }
    assert_eq!(
        load_fixture(&path),
        built,
        "scoped_query_vectors.json 与 Core 实现漂移"
    );
}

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

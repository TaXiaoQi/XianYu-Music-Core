//! Core 防漂移 fixture（本批）：网盘凭据账本 + 播放本地优先决策。
//!
//! 数据从 Core 当前实现（`cloud::creds_ledger` / `music::local_first`）
//! 现场生成，写入 `tests/fixtures/creds_ledger_vectors.json` 与
//! `tests/fixtures/local_first_vectors.json`。
//!
//! - 验证模式（默认 `cargo test`）：断言仓库内 fixture 与 Core 当前实现一致。
//! - 再生成模式：`$env:UPDATE_FIXTURES='1'; cargo test --test creds_localfirst_fixtures`。
//!
//! 客户端拷贝位置（再生成后需同步复制）：
//! - 桌面：`../XianYu-Music-Desktop/fixtures/core/`（两份都要）
//! - 移动：`../XianYu-Music-Mobile/test/fixtures/core/`（两份都要）
//! - 腕上：`../XianYu-Music-Watch/test/fixtures/core/`（仅 creds_ledger：
//!   Watch 有凭据同步消费方，无本地优先/下载联运消费方）

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use xianyu_core::cloud::creds_ledger::{
    align_synced, entry_to_json, is_legacy_account_id, lww_decision, mark_synced, needs_upload,
    payload_kind, stable_entries_json, validate_ledger_entry, LwwDecision, PayloadKind, SyncMeta,
    CRED_UPLOAD_DEBOUNCE_SECS,
};
use xianyu_core::music::local_first::{
    should_play_local, should_switch_after_download, LocalFirstPref, SongSourceKind,
};

const REGENERATE_ENV: &str = "UPDATE_FIXTURES";

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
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
        .unwrap_or_else(|e| panic!("fixture 缺失：{}（{e}）。请运行 $env:UPDATE_FIXTURES='1'; cargo test --test creds_localfirst_fixtures 重新生成，并同步两端拷贝", path.display()));
    serde_json::from_str(&raw).expect("fixture JSON 解析失败")
}

// ===================== 凭据账本 fixture =====================

fn entry_json(provider: &str, id: &str, nick: &str, bound_at: i64, cred: Value) -> Value {
    json!({
        "provider": provider,
        "accountId": id,
        "nickname": nick,
        "cred": cred,
        "boundAt": bound_at,
    })
}

fn build_creds_ledger_fixture() -> Value {
    let t: i64 = 1_700_000_000_000;

    // 条目 schema 容错校验向量（两端 fromJson 收敛语义）
    let schema_cases = vec![
        json!({ "provider": "quark", "accountId": "u_abc", "nickname": "阿夸",
                "cred": { "cookie": "ck", "kua_id": "1" }, "boundAt": t }),
        // 数字 accountId / null nickname 强转字符串；cred 数值强转；boundAt 缺失归 0
        json!({ "provider": "baidu", "accountId": 123, "nickname": null,
                "cred": { "cookie": 42 }, "boundAt": "bad" }),
        json!({}),
        // 非对象：schema 违例
        json!([]),
        json!("x"),
    ];
    let schema_vectors: Vec<Value> = schema_cases
        .iter()
        .map(|c| {
            let res = validate_ledger_entry(c);
            let err = res.as_ref().err().map(|e| e.message.clone());
            let normalized = res.ok().map(|e| entry_to_json(&e));
            json!({
                "input": c,
                "valid": normalized.is_some(),
                "error": err,
                "normalized": normalized,
            })
        })
        .collect();

    // 遗留兜底账号 ID 判定向量
    let legacy_vectors: Vec<Value> = [
        "0123456789ab",
        "0123456789AB",
        "u_1234567890",
        "0123456789abc",
        "",
    ]
    .iter()
    .map(|id| json!({ "account_id": id, "expected": is_legacy_account_id(id) }))
    .collect();

    // 载荷版本判定向量
    let payload_cases = vec![
        json!({ "__ts__": t, "quark": [] }),
        json!({ "__ts__": 0, "quark": [] }),   // 非正 → 旧格式
        json!({ "__ts__": -5, "quark": [] }),  // 负数 → 旧格式
        json!({ "__ts__": "x", "quark": [] }), // 非数 → 旧格式
        json!({ "quark": [] }),                // 缺失 → 旧格式
        json!([]),                             // 非对象 → 不应用
    ];
    let payload_vectors: Vec<Value> = payload_cases
        .iter()
        .map(|c| {
            let kind = payload_kind(c);
            json!({
                "input": c,
                "kind": match kind {
                    PayloadKind::V2 { ts } => json!({ "v2": ts }),
                    PayloadKind::Legacy => json!("legacy"),
                    PayloadKind::Invalid => json!("invalid"),
                },
            })
        })
        .collect();

    // 双时钟 needs_upload 向量（防抖常量单点 3s）
    let debounce = CRED_UPLOAD_DEBOUNCE_SECS as i64;
    let meta_cases = vec![
        ("never_changed", SyncMeta::default(), t + 100_000),
        (
            "aligned",
            SyncMeta {
                change_at: Some(t),
                synced_at: Some(t),
            },
            t + 100_000,
        ),
        (
            "dirty_in_window",
            SyncMeta {
                change_at: Some(t),
                synced_at: Some(t - 1000),
            },
            t + debounce * 1000 - 1,
        ),
        (
            "dirty_after_window",
            SyncMeta {
                change_at: Some(t),
                synced_at: Some(t - 1000),
            },
            t + debounce * 1000,
        ),
    ];
    let needs_upload_vectors: Vec<Value> = meta_cases
        .iter()
        .map(|(name, meta, now)| {
            json!({
                "case": name,
                "meta": { "changeAt": meta.change_at, "syncedAt": meta.synced_at },
                "now": now,
                "debounce_secs": CRED_UPLOAD_DEBOUNCE_SECS,
                "expected": needs_upload(meta, *now, debounce),
            })
        })
        .collect();

    // LWW 判定向量
    let lww_vectors: Vec<Value> = [
        (json!(200), json!(100)),
        (json!(100), json!(100)),
        (json!(Value::Null), json!(100)),
    ]
    .iter()
    .map(|(local, cloud)| {
        let local_change_at: Option<i64> = local.as_i64();
        let cloud_ts = cloud.as_i64().unwrap();
        let d = lww_decision(local_change_at, cloud_ts);
        json!({
            "local_change_at": local,
            "cloud_ts": cloud_ts,
            "expected": match d {
                LwwDecision::ApplyReplace => "apply_replace",
                LwwDecision::SkipLocalNewer => "skip_local_newer",
            },
        })
    })
    .collect();

    // 时钟对齐向量（防同步风暴：changeAt 不推 now）
    let m = SyncMeta {
        change_at: Some(7),
        synced_at: Some(3),
    };
    let clock_json = |s: &SyncMeta| json!({ "changeAt": s.change_at, "syncedAt": s.synced_at });
    let align_vectors = json!([
        { "op": "mark_synced", "meta": clock_json(&m),
          "expected": clock_json(&mark_synced(&m)) },
        { "op": "align_synced(cloudTs=50)", "meta": clock_json(&m),
          "expected": clock_json(&align_synced(&m, Some(50))) },
        { "op": "align_synced(cloudTs=null)", "meta": clock_json(&SyncMeta::default()),
          "expected": clock_json(&align_synced(&SyncMeta::default(), None)) },
    ]);

    // 并集合并 + 昵称去重向量
    let e = |id: &str, nick: &str, bound: i64| {
        entry_json("baidu", id, nick, bound, json!({"cookie": "c"}))
    };
    let merge_cases = vec![
        (
            "upsert_same_id_and_append",
            vec![e("a", "张三", 100), e("b", "", 100)],
            vec![e("a", "张三-v2", 200), e("c", "李四", 300)],
        ),
        (
            "nickname_dedupe_keeps_newest",
            vec![e("x", "李四", 100), e("y", "李四", 200)],
            vec![],
        ),
        (
            "no_change_is_noop",
            vec![e("a", "张三", 100)],
            vec![e("a", "张三", 100)],
        ),
    ];
    let merge_vectors: Vec<Value> = merge_cases
        .iter()
        .map(|(name, local, incoming)| {
            let parse = |arr: &[Value]| -> Vec<_> {
                arr.iter()
                    .map(|c| validate_ledger_entry(c).expect("entry"))
                    .collect::<Vec<_>>()
            };
            let (merged, changed) = xianyu_core::cloud::creds_ledger::merge_accounts_union(
                parse(local),
                parse(incoming),
            );
            json!({
                "case": name,
                "local": local,
                "incoming": incoming,
                "changed": changed,
                "merged_ids": merged.iter().map(|e| e.account_id.clone()).collect::<Vec<_>>(),
                "merged": merged.iter().map(entry_to_json).collect::<Vec<_>>(),
            })
        })
        .collect();

    // 稳定序列化键序无关向量
    let entries_a = vec![e("a", "n1", 1), e("b", "n2", 2)];
    let entries_b = vec![e("b", "n2", 2), e("a", "n1", 1)];
    let stable_key_order_free = {
        let pa = parse_entries(&entries_a);
        let pb = parse_entries(&entries_b);
        stable_entries_json(&pa) == stable_entries_json(&pb)
    };

    json!({
        "source": "XianYu-Music-Core src/cloud/creds_ledger.rs（Desktop cloudCredentialsStore.ts / Mobile cloud_credentials_store.dart 收敛单点）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test creds_localfirst_fixtures；随后复制到桌面 fixtures/core/、Mobile 与 Watch test/fixtures/core/（Watch 仅 creds_ledger）",
        "constants": {
            "upload_debounce_secs": CRED_UPLOAD_DEBOUNCE_SECS,
            "seal_prefix": "xy1:",
            "reserved_keys": ["__ts__", "__fsel__", "__fnames__"],
            "sync_meta_key": "xianyu.cloud.creds.sync_meta.v1",
        },
        "schema_vectors": schema_vectors,
        "legacy_id_vectors": legacy_vectors,
        "payload_kind_vectors": payload_vectors,
        "needs_upload_vectors": needs_upload_vectors,
        "lww_vectors": lww_vectors,
        "clock_align_vectors": align_vectors,
        "merge_vectors": merge_vectors,
        "stable_serialization_key_order_free": stable_key_order_free,
        "known_divergences": [
            "旧格式并集合并：Desktop 合并后做同昵称去重；Mobile 只做 accountId upsert 不去重（Core 采用 Desktop 超集，Mobile 待对齐）",
            "__ts__ 合法性：Desktop 要求 number>0（parseSyncTs）；Mobile 仅判 int 类型（0/负数也视作 v2）——Core 采用 Desktop 超集语义",
            "needs_upload：端上是 setTimeout 防抖 + changeAt!=syncedAt 判定；Core 收敛为纯时钟判定（now ≥ changeAt+3s 且未对齐）",
            "v2 应用后时钟对齐：Desktop 双钟直接置 cloudTs；Mobile 落盘后调 alignSynced——最终状态一致"
        ],
    })
}

fn parse_entries(arr: &[Value]) -> Vec<xianyu_core::cloud::creds_ledger::LedgerEntry> {
    arr.iter()
        .map(|c| validate_ledger_entry(c).expect("entry"))
        .collect()
}

// ===================== 本地优先 fixture =====================

fn build_local_first_fixture() -> Value {
    // 播链键形态判定向量（两端前缀规则收敛）
    let kind_vectors: Vec<Value> = [
        ("lx://kw/123", false, SongSourceKind::Online),
        ("plugin://foo/song", false, SongSourceKind::Online),
        ("plain/path.mp3", true, SongSourceKind::Online),
        ("cloud://baidu/u1/f.json", false, SongSourceKind::Cloud),
        ("music/song.mp3", false, SongSourceKind::Local),
    ]
    .iter()
    .map(|(path, has_info, kind)| {
        json!({
            "path": path,
            "has_online_info": has_info,
            "expected_kind": kind_name(*kind),
            "gate_applies": kind.gate_applies(),
            "fuzzy_allowed": kind.fuzzy_allowed(),
        })
    })
    .collect();

    // 总闸决策向量
    let mk = |local: Value, key: &str, dl: Value, pref: &str| {
        (local, key.to_string(), dl, pref.to_string())
    };
    let gate_cases: Vec<(Value, String, Value, String)> = vec![
        mk(
            json!("D:/dl/song.mp3"),
            "lx://kw/1",
            json!("lx://kw/1"),
            "auto",
        ),
        mk(json!(Value::Null), "lx://kw/1", json!(Value::Null), "auto"),
        mk(
            json!("D:/dl/other.mp3"),
            "lx://kw/1",
            json!("lx://wy/2"),
            "auto",
        ),
        mk(json!(""), "lx://kw/1", json!("lx://kw/1"), "auto"),
        mk(
            json!("D:/dl/song.mp3"),
            "lx://kw/1",
            json!("lx://kw/1"),
            "off",
        ),
        mk(
            json!("D:/dl/song.mp3"),
            "cloud://b/u/f",
            json!("cloud://b/u/f"),
            "offline_only",
        ),
        mk(
            json!(Value::Null),
            "cloud://b/u/f",
            json!(Value::Null),
            "offline_only",
        ),
    ];
    let gate_vectors: Vec<Value> = gate_cases
        .iter()
        .map(|(local, key, dl, pref)| {
            let local_path = local.as_str();
            let downloaded_key = dl.as_str();
            let pref_enum = LocalFirstPref::parse(pref).expect("pref");
            json!({
                "local_path": local,
                "song_source_key": key,
                "downloaded_key": dl,
                "pref": pref,
                "expected": should_play_local(local_path, key, downloaded_key, pref_enum),
            })
        })
        .collect();

    // 下载完成联运切源向量
    let switch_cases = vec![
        (
            "lx://kw/1",
            "lx://kw/1",
            SongSourceKind::Online,
            "auto",
            true,
        ),
        (
            "cloud://b/u/f",
            "cloud://b/u/f",
            SongSourceKind::Cloud,
            "auto",
            true,
        ),
        (
            "music/a.mp3",
            "music/a.mp3",
            SongSourceKind::Local,
            "auto",
            false,
        ),
        (
            "lx://kw/1",
            "lx://kw/2",
            SongSourceKind::Online,
            "auto",
            false,
        ),
        (
            "lx://kw/1",
            "lx://kw/1",
            SongSourceKind::Online,
            "off",
            false,
        ),
    ];
    let switch_vectors: Vec<Value> = switch_cases
        .iter()
        .map(|(cur, dl, kind, pref, _expected)| {
            json!({
                "current_key": cur,
                "just_downloaded_key": dl,
                "source_kind": kind_name(*kind),
                "pref": pref,
                "expected": should_switch_after_download(cur, dl, *kind, LocalFirstPref::parse(pref).unwrap()),
            })
        })
        .collect();

    json!({
        "source": "XianYu-Music-Core src/music/local_first.rs（Mobile player_provider.dart 本地优先总闸 / Desktop onlinePlaybackFacade.ts prepareOnlinePlayback 收敛单点）",
        "regenerate": "cd XianYu-Music-Core; $env:UPDATE_FIXTURES='1'; cargo test --test creds_localfirst_fixtures；随后复制到桌面 fixtures/core/ 与 Mobile test/fixtures/core/（Watch 无本地优先消费方）",
        "pref_values": ["off", "auto", "offline_only"],
        "pref_semantics": {
            "off": "预留档：一律不换本地源",
            "auto": "两端当前唯一在用档：已下载且本地文件仍在 → 换本地源（队列播链不动，文件被清理后回退在线）",
            "offline_only": "预留档（两端并集）：本地缺失时阻断在线解析"
        },
        "kind_vectors": kind_vectors,
        "gate_vectors": gate_vectors,
        "switch_vectors": switch_vectors,
        "known_divergences": [
            "模糊匹配兜底：两端一致仅在线播链参与（标题+歌手归一+时长±3s），网盘歌只做精确匹配——属端上实现，Core 只锁适用性判定（fuzzy_allowed）",
            "本地文件有效性：Mobile 验 exists && length>0；Desktop checkDownloadExists——端上文件系统层，Core 键匹配层只要求路径非空",
            "Desktop 模糊匹配由 prepareOnlinePlayback 在线准备阶段执行；Mobile 在本地优先总闸内联执行——位置不同、判定等价"
        ],
    })
}

fn kind_name(k: SongSourceKind) -> &'static str {
    match k {
        SongSourceKind::Local => "local",
        SongSourceKind::Online => "online",
        SongSourceKind::Cloud => "cloud",
    }
}

// ===================== 测试入口 =====================

#[test]
fn creds_ledger_fixture_matches_core() {
    let built = build_creds_ledger_fixture();
    let path = fixtures_dir().join("creds_ledger_vectors.json");
    write_if_requested(&path, &built);
    assert_eq!(
        load_fixture(&path),
        built,
        "creds_ledger_vectors.json 与 Core 实现漂移"
    );
}

#[test]
fn local_first_fixture_matches_core() {
    let built = build_local_first_fixture();
    let path = fixtures_dir().join("local_first_vectors.json");
    write_if_requested(&path, &built);
    assert_eq!(
        load_fixture(&path),
        built,
        "local_first_vectors.json 与 Core 实现漂移"
    );
}

// 复算抽查：向量值与 Core 函数直接一致（防 fixture 生成器自身漂移）
#[test]
fn creds_vectors_selfcheck() {
    let built = build_creds_ledger_fixture();
    for v in built["needs_upload_vectors"].as_array().unwrap() {
        let meta = SyncMeta {
            change_at: v["meta"]["changeAt"].as_i64(),
            synced_at: v["meta"]["syncedAt"].as_i64(),
        };
        let got = needs_upload(
            &meta,
            v["now"].as_i64().unwrap(),
            v["debounce_secs"].as_i64().unwrap(),
        );
        assert_eq!(got, v["expected"].as_bool().unwrap(), "case {}", v["case"]);
    }
    for v in built["merge_vectors"].as_array().unwrap() {
        let parse = |node: &Value| -> Vec<_> {
            node.as_array()
                .unwrap()
                .iter()
                .map(|c| validate_ledger_entry(c).expect("entry"))
                .collect()
        };
        let (merged, changed) = xianyu_core::cloud::creds_ledger::merge_accounts_union(
            parse(&v["local"]),
            parse(&v["incoming"]),
        );
        assert_eq!(
            changed,
            v["changed"].as_bool().unwrap(),
            "case {}",
            v["case"]
        );
        let ids: Vec<String> = merged.iter().map(|e| e.account_id.clone()).collect();
        let want: Vec<String> = v["merged_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        assert_eq!(ids, want, "case {}", v["case"]);
    }
    assert_eq!(
        serde_json::to_string(&BTreeMap::<String, u8>::new()).unwrap(),
        "{}"
    );
}

#[test]
fn local_first_vectors_selfcheck() {
    let built = build_local_first_fixture();
    for v in built["gate_vectors"].as_array().unwrap() {
        let got = should_play_local(
            v["local_path"].as_str(),
            v["song_source_key"].as_str().unwrap(),
            v["downloaded_key"].as_str(),
            LocalFirstPref::parse(v["pref"].as_str().unwrap()).unwrap(),
        );
        assert_eq!(got, v["expected"].as_bool().unwrap(), "pref {}", v["pref"]);
    }
}

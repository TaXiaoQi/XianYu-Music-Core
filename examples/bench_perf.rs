//! Core 核心链路微基准（纯 std::time::Instant，无额外依赖）。
//! 运行（纯契约 L2 + L1 网络层）：
//!   cargo run --release --no-default-features --example bench_perf
//! 每个用例先预热，再取 11 次批耗时，换算单次操作 ns 的中位数与 p95（线性插值）。

use std::hint::black_box;
use std::time::Instant;

use serde_json::{json, Value};
use xianyu_core::{cloud, music, plugins};

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let pos = p * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64)
    }
}

fn run_bench(name: &str, max_iters: usize, mut f: impl FnMut() -> u64) {
    // 先测 5 次估算单次耗时，再自适应选择每批次数，使每批约 30ms：
    // 既避免慢基线（单次毫秒级）跑几十分钟，又保证快优化后样本计时稳定。
    let t_probe = Instant::now();
    for _ in 0..5 {
        black_box(f());
    }
    let probe_ns = (t_probe.elapsed().as_nanos() as f64 / 5.0).max(1000.0);
    let iters = ((30_000_000.0 / probe_ns).ceil() as usize).clamp(1, max_iters);
    let mut samples_ns = Vec::with_capacity(9);
    for _ in 0..9 {
        let t0 = Instant::now();
        let mut acc = 0u64;
        for _ in 0..iters {
            acc = acc.wrapping_add(black_box(f()));
        }
        let ns = t0.elapsed().as_nanos() as f64 / iters as f64;
        black_box(acc);
        samples_ns.push(ns);
    }
    samples_ns.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = percentile(&samples_ns, 0.5);
    let p95 = percentile(&samples_ns, 0.95);
    println!("BENCH\t{name}\tmedian_ns={median:.1}\tp95_ns={p95:.1}");
}

fn main() {
    let titles = [
        "晴天 (Live)", "Song【特别版】!", "A・B～C", "  Hello, World! ",
        "歌名 (DJ版", "海阔天空（超级至尊 Live 加强版）", "G.E.M. 邓紫棋 - 光年之外",
        "周杰伦/费玉清 - 千里之外 (KTV伴奏)", "Étude Op. 10 No. 3「別れの曲」 (2024 Remaster)",
        "夜曲 [Explicit] ~ 周杰伦", "イントロダクション (Inst.)", "Love Story (Taylor's Version)",
    ];
    run_bench("strong_norm", 1000, || {
        let mut acc = 0usize;
        for t in titles {
            acc += black_box(music::match_norm::strong_norm(black_box(t))).len();
        }
        acc as u64
    });

    run_bench("loose_norm", 2000, || {
        let mut acc = 0usize;
        for t in titles {
            acc += black_box(music::match_norm::loose_norm(black_box(t))).len();
        }
        acc as u64
    });

    run_bench("recommend_exclusion_key", 1000, || {
        let mut acc = 0usize;
        for t in titles {
            acc += black_box(music::recommend::recommend_exclusion_key(
                black_box(t),
                "周杰伦 / 费玉清",
            ))
            .len();
        }
        acc as u64
    });

    let err_samples = [
        "网络连接超时，请稍后重试",
        "插件返回数据为空",
        "歌曲不存在或已被下架，版权限制",
        "HTTP 401 Unauthorized",
    ];
    run_bench("is_song_level_error_default", 100, || {
        let mut acc = 0usize;
        for msg in err_samples {
            if black_box(plugins::error_patterns::is_song_level_error(
                black_box(msg),
                &[],
            )) {
                acc += 1;
            }
        }
        acc as u64
    });

    let custom_patterns: Vec<String> = vec![
        "歌曲已下架".into(),
        r"版权.{0,4}限制".into(),
        r"需要?\s*(VIP|会员)".into(),
        "地区限制".into(),
        "custom permission denied".into(),
        "quota exceeded".into(),
    ];
    run_bench("is_song_level_error_custom", 100, || {
        let mut acc = 0usize;
        for msg in err_samples {
            if black_box(plugins::error_patterns::is_song_level_error(
                black_box(msg),
                black_box(&custom_patterns),
            )) {
                acc += 1;
            }
        }
        acc as u64
    });

    let filler = "function handleRequest(url, options) { const u = new URL(url); return fetch(u, options); }\n".repeat(60);
    let unknown_script = format!("{filler}\nconsole.log('hello world');\nconst value = 42;");
    let mf_script = format!("{filler}\nmodule.exports = {{ platform: 'kw', version: '1.2.3' }};");
    run_bench("detect_format_unknown", 100, || {
        let r = plugins::format_rules::detect_format(black_box(&unknown_script));
        r.len() as u64
    });
    run_bench("detect_format_musicfree", 100, || {
        let r = plugins::format_rules::detect_format(black_box(&mf_script));
        r.len() as u64
    });
    run_bench("is_baka_v2_with_marker", 1000, || {
        let hit = plugins::format_rules::is_baka_v2_script_with_marker(
            black_box(&mf_script),
            r"(?i)//\s*@baka-provider\s+2",
        );
        hit as u64
    });

    let songs: Vec<Value> = (0..200)
        .map(|i| {
            if i % 3 == 0 {
                json!({"path": format!("lx://wy/{i}"), "title": format!("Song {i}"), "artist": "Artist"})
            } else {
                json!({"path": format!("C:/music/file_{i}.flac"), "title": format!("本地歌曲 {i}"), "artist": "歌手", "song_hash": "0123456789abcdef0123456789abcdef"})
            }
        })
        .collect();
    run_bench("song_diff_key_batch200", 30, || {
        let mut acc = 0usize;
        for s in &songs {
            acc += black_box(music::sync_song_hash::song_diff_key(black_box(s))).len();
        }
        acc as u64
    });

    run_bench("cloud_md5_hex", 10000, || {
        let mut acc = 0usize;
        for s in ["abc", "https://example.com/path/to/song.mp3", "中文内容测试字符串", "session-token-0123456789"] {
            acc += black_box(cloud::md5_hex(black_box(s))).len();
        }
        acc as u64
    });

    // 出站 URL 校验（含 DNS 解析 + pinning 缓存）：同一域名重复出站。
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let url = "https://www.baidu.com/img/favicon.ico";
    match rt.block_on(xy_net_guard::ssrf::validate_outbound_url(url)) {
        Ok(_) => {
            run_bench("validate_outbound_url_repeat", 20, || {
                rt.block_on(xy_net_guard::ssrf::validate_outbound_url(black_box(url)))
                    .is_ok() as u64
            });
        }
        Err(e) => {
            println!("BENCH\tvalidate_outbound_url_repeat\tSKIPPED: {e}");
        }
    }
}

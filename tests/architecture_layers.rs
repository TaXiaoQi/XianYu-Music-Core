//! 分层依赖守卫：确保 `src/` 中各顶层模块只向下依赖，且不产生循环依赖。
//!
//! 与 `docs/architecture.md` 保持同步；新增跨模块引用时若方向不合规，本测试失败。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn module_layer(module: &str) -> u8 {
    match module {
        "error" => 0,
        "security" | "validation" | "version" | "build_info" | "filename_meta"
        | "text_encoding" | "host_crypto" | "fallback_verify" | "s2t" | "leaderboard"
        | "link_protocol" | "mf_script" | "rebind_match" | "audio_codec" | "audio_convert"
        | "custom_fonts" | "sync" | "settings_sync" | "control_channel" | "plugin_host"
        | "trial" => 1,
        "http" | "database" | "remote" | "dlna" | "recognize" => 2,
        "cloud" | "settings_store" => 3,
        "music" => 4,
        "player" | "plugins" | "statistics" => 5,
        "toolbox" => 6,
        // 非 lib.rs 顶层模块的辅助文件不参与顶层分层（不会出现在 declared_modules）
        _ => u8::MAX,
    }
}

fn declared_modules(src: &Path) -> BTreeSet<String> {
    let lib = fs::read_to_string(src.join("lib.rs")).expect("read src/lib.rs");
    let mut out = BTreeSet::new();
    for line in lib.lines() {
        let line = line.split("//").next().unwrap_or("").trim();
        if let Some(rest) = line.strip_prefix("pub mod ") {
            if let Some(name) = rest.strip_suffix(';') {
                let name = name.trim();
                if !name.is_empty() {
                    out.insert(name.to_string());
                }
            }
        }
    }
    out
}

fn collect_rs_files(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_file() {
        if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(path.to_path_buf());
        }
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_rs_files(&p, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

/// 去掉行注释/块注释，提取 `crate::<ident>` 引用。
fn extract_crate_refs(source: &str) -> Vec<String> {
    let bytes = source.as_bytes();
    let mut stripped = String::with_capacity(source.len());
    let mut i = 0usize;
    let mut block_depth = 0usize;
    while i < bytes.len() {
        if block_depth > 0 {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_depth += 1;
                i += 2;
            } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            block_depth = 1;
            i += 2;
            continue;
        }
        stripped.push(bytes[i] as char);
        i += 1;
    }

    let mut refs = Vec::new();
    let mut rest = stripped.as_str();
    while let Some(pos) = rest.find("crate::") {
        let after = &rest[pos + "crate::".len()..];
        let ident_len = after
            .char_indices()
            .take_while(|(_, c)| c.is_ascii_alphanumeric() || *c == '_')
            .map(|(idx, c)| idx + c.len_utf8())
            .last()
            .unwrap_or(0);
        if ident_len > 0 {
            let ident = &after[..ident_len];
            if ident
                .chars()
                .next()
                .map(|c| c.is_ascii_alphabetic() || c == '_')
                .unwrap_or(false)
            {
                refs.push(ident.to_string());
            }
        }
        rest = &after[ident_len.min(after.len())..];
    }
    refs
}

fn collect_edges(src: &Path, modules: &BTreeSet<String>) -> BTreeMap<String, BTreeSet<String>> {
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for module in modules {
        edges.entry(module.to_string()).or_default();
        let mut files = Vec::new();
        let file = src.join(format!("{module}.rs"));
        if file.exists() {
            files.push(file);
        }
        let dir = src.join(module);
        if dir.is_dir() {
            collect_rs_files(&dir, &mut files);
        }
        for path in files {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name.ends_with("_tests.rs") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            for target in extract_crate_refs(&text) {
                if target != *module && modules.contains(&target) {
                    edges.entry(module.to_string()).or_default().insert(target);
                }
            }
        }
    }
    edges
}

#[test]
fn modules_respect_declared_layers_and_have_no_cycles() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let modules = declared_modules(&src);
    assert!(modules.contains("cloud") && modules.contains("music") && modules.contains("player"));

    let edges = collect_edges(&src, &modules);

    let mut violations = Vec::new();
    for (from, targets) in &edges {
        let from_layer = module_layer(from);
        if from_layer == u8::MAX {
            continue;
        }
        for target in targets {
            let to_layer = module_layer(target);
            if to_layer == u8::MAX {
                continue;
            }
            if to_layer >= from_layer {
                violations.push(format!(
                    "{from}(L{from_layer}) -> {target}(L{to_layer}) 必须严格指向更低层"
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "分层依赖违例：\n{}",
        violations.join("\n")
    );

    // 独立校验：说明性检查无环（与严格分层互为兜底，防止遗漏模块映射）。
    let mut index = 0usize;
    let mut stack: Vec<String> = Vec::new();
    let mut on_stack: BTreeSet<String> = BTreeSet::new();
    let mut indices: BTreeMap<String, usize> = BTreeMap::new();
    let mut low: BTreeMap<String, usize> = BTreeMap::new();
    let mut cycles: Vec<Vec<String>> = Vec::new();
    fn strong(
        v: &str,
        edges: &BTreeMap<String, BTreeSet<String>>,
        index: &mut usize,
        stack: &mut Vec<String>,
        on_stack: &mut BTreeSet<String>,
        indices: &mut BTreeMap<String, usize>,
        low: &mut BTreeMap<String, usize>,
        cycles: &mut Vec<Vec<String>>,
    ) {
        indices.insert(v.to_string(), *index);
        low.insert(v.to_string(), *index);
        *index += 1;
        stack.push(v.to_string());
        on_stack.insert(v.to_string());
        if let Some(targets) = edges.get(v) {
            for w in targets {
                if !indices.contains_key(w) {
                    strong(w, edges, index, stack, on_stack, indices, low, cycles);
                    let lw = low[w];
                    let lv = low[v];
                    low.insert(v.to_string(), lv.min(lw));
                } else if on_stack.contains(w) {
                    let iw = indices[w];
                    let lv = low[v];
                    low.insert(v.to_string(), lv.min(iw));
                }
            }
        }
        if low[v] == indices[v] {
            let mut comp = Vec::new();
            loop {
                let w = stack.pop().expect("tarjan stack");
                on_stack.remove(&w);
                let done = w == v;
                comp.push(w);
                if done {
                    break;
                }
            }
            if comp.len() > 1 {
                comp.sort();
                cycles.push(comp);
            }
        }
    }
    for module in &modules {
        if !indices.contains_key(module) {
            strong(
                module,
                &edges,
                &mut index,
                &mut stack,
                &mut on_stack,
                &mut indices,
                &mut low,
                &mut cycles,
            );
        }
    }
    assert!(cycles.is_empty(), "检测到循环依赖：{cycles:?}");
}

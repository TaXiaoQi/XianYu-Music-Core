//! Feature 闭包守卫：
//! 1. `src/lib.rs` / `src/music/mod.rs` 中每个 `pub mod` 都显式标注了所属 feature（或无门控）；
//! 2. 模块间 `crate::` 引用必须被 feature 闭包覆盖：若 A 依赖 B，启用 A 的 feature 必须
//!    传递地启用 B 的 feature（防止某预设下出现“模块找不到”的编译错误）；
//! 3. `full` 预设必须覆盖所有能力 feature（新增能力忘记加入预设时失败）。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// 解析 `Cargo.toml` 的 `[features]` 段为 `feature -> 直接依赖项`（`dep:` 项单独返回）。
fn parse_features(toml: &str) -> (BTreeMap<String, Vec<String>>, BTreeSet<String>) {
    let mut in_section = false;
    let mut body = String::new();
    for line in toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_section = trimmed == "[features]";
            continue;
        }
        if in_section && !trimmed.starts_with('#') {
            body.push_str(trimmed);
            body.push('\n');
        }
    }
    let mut features = BTreeMap::new();
    let mut dep_items = BTreeSet::new();
    let mut rest = body.as_str();
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim().to_string();
        let after = &rest[eq + 1..];
        let Some(open) = after.find('[') else { break };
        let Some(close) = after.find(']') else { break };
        let list = &after[open + 1..close];
        let mut deps = Vec::new();
        for quoted in list.split('"').skip(1).step_by(2) {
            let item = quoted.trim();
            if item.is_empty() {
                continue;
            }
            if let Some(dep) = item.strip_prefix("dep:") {
                dep_items.insert(dep.to_string());
            } else {
                deps.push(item.to_string());
            }
        }
        if !name.is_empty() && !name.contains('\n') {
            features.insert(name, deps);
        }
        rest = &after[close + 1..];
    }
    (features, dep_items)
}

fn expand(features: &BTreeMap<String, Vec<String>>, root: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut stack = vec![root.to_string()];
    while let Some(f) = stack.pop() {
        if !out.insert(f.clone()) {
            continue;
        }
        if let Some(deps) = features.get(&f) {
            for d in deps {
                if !out.contains(d) {
                    stack.push(d.clone());
                }
            }
        }
    }
    out
}

/// 解析一个模块声明文件为 `mod 名 -> Option<feature>`；无门控为 `None`。
fn parse_declared_features(path: &Path) -> BTreeMap<String, Option<String>> {
    let src = fs::read_to_string(path).unwrap_or_default();
    let mut out = BTreeMap::new();
    let mut pending: Option<Option<String>> = None;
    for line in src.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("#[cfg(feature = \"") {
            if let Some(feat) = rest.split('"').next() {
                pending = Some(Some(feat.to_string()));
            }
            continue;
        }
        if let Some(after_kw) = t.strip_prefix("pub mod ") {
            let name = after_kw
                .split(';')
                .next()
                .unwrap_or(after_kw)
                .trim()
                .to_string();
            let feat = pending.take().flatten();
            if name != "tests" && !name.starts_with("mod_") {
                out.insert(name, feat);
            }
        } else if !t.starts_with("//") && !t.starts_with("#!") && !t.is_empty() {
            pending = None;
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

/// 去掉行注释 / 块注释与字符串字面量，避免文档链接（如 `[`crate::x`]`）和
/// 字符串中的路径被误判为真实模块引用。
fn strip_comments_and_strings(source: &str) -> String {
    let b = source.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        if in_str {
            if b[i] == b'\\' {
                i += 2;
                continue;
            }
            if b[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b[i] == b'"' {
            in_str = true;
            i += 1;
            continue;
        }
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            out.push(b'\n');
            continue;
        }
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn crate_refs(source: &str) -> BTreeSet<String> {
    let stripped = strip_comments_and_strings(source);
    let mut out = BTreeSet::new();
    let mut rest = stripped.as_str();
    while let Some(pos) = rest.find("crate::") {
        let after = &rest[pos + "crate::".len()..];
        let ident: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        let len = ident.len().min(after.len());
        if !ident.is_empty() {
            out.insert(ident);
        }
        rest = &after[len..];
    }
    out
}

fn music_refs(source: &str) -> BTreeSet<String> {
    let stripped = strip_comments_and_strings(source);
    let mut out = BTreeSet::new();
    let mut rest = stripped.as_str();
    while let Some(pos) = rest.find("crate::music::") {
        let after = &rest[pos + "crate::music::".len()..];
        let ident: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        let len = ident.len().min(after.len());
        if !ident.is_empty() {
            out.insert(ident);
        }
        rest = &after[len..];
    }
    out
}

/// 顶层模块内按文件细分的 feature 归属（cloud / plugins 内部有子能力门控）。
fn file_feature(rel: &str, module_feature: Option<&str>) -> Option<String> {
    let rel = rel.replace('\\', "/");
    if let Some(rest) = rel.strip_prefix("cloud/") {
        if rest == "parser.rs"
            || rest == "types.rs"
            || rest == "providers/mod.rs"
            || rest == "providers/lanzou.rs"
        {
            return None;
        }
        return Some("cloud_drive".to_string());
    }
    if rel.starts_with("plugins/") {
        let name = rel.trim_start_matches("plugins/");
        let gated = [
            "failure_ledger.rs",
            "full.rs",
            "resolve_plan.rs",
            "runtime_rules.rs",
            "sync_fingerprint.rs",
            "update_guard.rs",
        ];
        if gated.contains(&name) {
            return Some("plugin_runtime".to_string());
        }
        return None;
    }
    module_feature.map(|s| s.to_string())
}

/// 跟随 `#[path = "..."]` 收集被包含的文件（如 lx_catalog_playlists.rs）。
fn with_path_includes(base: &Path, mut files: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut i = 0;
    while i < files.len() {
        let text = fs::read_to_string(&files[i]).unwrap_or_default();
        for line in text.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("#[path = \"") {
                if let Some(end) = rest.find('"') {
                    let rel = &rest[..end];
                    let cand = base.join("music").join(rel);
                    if cand.is_file() && !files.contains(&cand) {
                        files.push(cand);
                    }
                }
            }
        }
        i += 1;
    }
    files
}

#[test]
fn feature_closure_covers_all_module_edges() {
    let root = manifest_dir();
    let toml = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let (features, dep_items) = parse_features(&toml);
    assert!(features.contains_key("full"), "缺少 full 预设");
    assert!(features.contains_key("client"), "缺少 client 预设");

    // dep: 项必须是 Cargo.toml 里真实存在的 optional 依赖
    let deps_section = toml
        .split("[dependencies]")
        .nth(1)
        .unwrap_or("")
        .split("\n[")
        .next()
        .unwrap_or("");
    for dep in &dep_items {
        let key = dep.replace('_', "-");
        let found = deps_section.lines().any(|l| {
            let t = l.trim_start();
            let matches_key =
                |k: &str| t.starts_with(&format!("{k} ")) || t.starts_with(&format!("{k}="));
            matches_key(&key) || matches_key(dep)
        });
        // 目标平台依赖（libc / cpal / windows-sys）不在 [dependencies] 段
        let platform_dep = matches!(dep.as_str(), "libc" | "cpal" | "windows-sys");
        assert!(
            found || platform_dep,
            "feature 引用了不存在的可选依赖 dep:{dep}"
        );
    }

    let lib_mods = parse_declared_features(&root.join("src/lib.rs"));
    let music_mods = parse_declared_features(&root.join("src/music/mod.rs"));
    assert!(lib_mods.contains_key("music") && lib_mods.contains_key("player"));
    assert!(music_mods.contains_key("lx_search") && music_mods.contains_key("lyrics"));

    let mut violations: Vec<String> = Vec::new();

    let check_edges = |src_feature: Option<&str>,
                       targets: &BTreeSet<String>,
                       target_feature: &dyn Fn(&str) -> Option<String>,
                       context: &str,
                       violations: &mut Vec<String>| {
        for target in targets {
            let Some(tf) = target_feature(target) else {
                continue; // 目标始终编译
            };
            match src_feature {
                None => violations.push(format!(
                    "{context} 始终编译，却引用了受 `{tf}` 门控的模块 `{target}`"
                )),
                Some(sf) => {
                    let reachable = expand(&features, sf);
                    if !reachable.contains(&tf) {
                        violations.push(format!(
                            "{context}（feature `{sf}`）引用了受 `{tf}` 门控的模块 `{target}`，但 `{sf}` 未传递启用 `{tf}`"
                        ));
                    }
                }
            }
        }
    };

    // 顶层模块
    for (module, feat) in &lib_mods {
        if module == "music" {
            continue;
        }
        let mut files = Vec::new();
        collect_rs_files(&root.join("src").join(format!("{module}.rs")), &mut files);
        collect_rs_files(&root.join("src").join(module), &mut files);
        for path in files {
            if path
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.ends_with("_tests.rs"))
                .unwrap_or(false)
            {
                continue;
            }
            let rel = path
                .strip_prefix(root.join("src"))
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            let effective = file_feature(&rel, feat.as_deref());
            let source = fs::read_to_string(&path).unwrap_or_default();
            let refs = crate_refs(&source);
            let mut module_targets = BTreeSet::new();
            let mut music_targets = BTreeSet::new();
            for r in refs {
                if r == "music" {
                    music_targets.extend(music_refs(&source));
                } else if lib_mods.contains_key(&r) && r != *module {
                    module_targets.insert(r);
                }
            }
            check_edges(
                effective.as_deref(),
                &module_targets,
                &|t| lib_mods.get(t).cloned().flatten(),
                &rel,
                &mut violations,
            );
            check_edges(
                effective.as_deref(),
                &music_targets,
                &|t| music_mods.get(t).cloned().flatten(),
                &rel,
                &mut violations,
            );
        }
    }

    // music 子模块
    let music_base = root.join("src/music");
    for (sub, feat) in &music_mods {
        let mut files = Vec::new();
        collect_rs_files(&music_base.join(format!("{sub}.rs")), &mut files);
        collect_rs_files(&music_base.join(sub), &mut files);
        let files = with_path_includes(&root.join("src"), files);
        for path in files {
            if path
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.ends_with("_tests.rs"))
                .unwrap_or(false)
            {
                continue;
            }
            let rel = path
                .strip_prefix(root.join("src"))
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            let source = fs::read_to_string(&path).unwrap_or_default();
            let mut module_targets = BTreeSet::new();
            let mut music_targets = BTreeSet::new();
            for r in crate_refs(&source) {
                if r == "music" {
                    music_targets.extend(music_refs(&source));
                    music_targets.remove(sub);
                } else if lib_mods.contains_key(&r) {
                    module_targets.insert(r);
                }
            }
            check_edges(
                feat.as_deref(),
                &module_targets,
                &|t| lib_mods.get(t).cloned().flatten(),
                &rel,
                &mut violations,
            );
            check_edges(
                feat.as_deref(),
                &music_targets,
                &|t| music_mods.get(t).cloned().flatten(),
                &rel,
                &mut violations,
            );
        }
    }

    violations.sort();
    violations.dedup();
    assert!(
        violations.is_empty(),
        "feature 闭包违例（{} 条）：\n{}",
        violations.len(),
        violations.join("\n")
    );
}

#[test]
fn full_and_client_presets_cover_every_capability() {
    let root = manifest_dir();
    let toml = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let (features, _) = parse_features(&toml);
    let presets = [
        "default",
        "full",
        "client",
        "watch",
        "store",
        "source_server",
        "contract",
    ];
    let capabilities: Vec<&String> = features
        .keys()
        .filter(|k| !presets.contains(&k.as_str()) && *k != "sqlite")
        .collect();

    let full = expand(&features, "full");
    let client = expand(&features, "client");
    for cap in capabilities {
        assert!(full.contains(cap), "full 预设未覆盖能力 feature `{cap}`");
        // 平台专属能力：桌面远控通道与卷积混响 IR（12 个 WAV 约 6MB）不进 Mobile client
        if cap != "control_channel" && cap != "convolution_ir" {
            assert!(
                client.contains(cap),
                "client 预设未覆盖能力 feature `{cap}`（除 control_channel / convolution_ir 外应覆盖全部）"
            );
        }
    }
}

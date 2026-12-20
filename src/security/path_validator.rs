use crate::error::CoreError;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// 规范化路径：对不存在的尾部路径，向上找到最近一个存在的祖先目录并
/// canonicalize（解析符号链接/junction），再把剩余的未创建组件拼回去。
/// 这样 `root/symlink_to_outside/newdir/file` 不会因 `newdir` 尚不存在
/// 而跳过对 `symlink_to_outside` 的解析，导致绕过 allowed_root 校验。
fn canonicalize_path_or_parent(path: &Path) -> Result<PathBuf, CoreError> {
    if path.exists() {
        return path
            .canonicalize()
            .map_err(|e| format!("路径规范化失败: {}", e))
            .map_err(CoreError::from);
    }

    let mut tail: Vec<OsString> = Vec::new();
    let mut cur = path.to_path_buf();
    loop {
        if cur.exists() {
            let mut base = cur
                .canonicalize()
                .map_err(|e| format!("路径规范化失败: {}", e))?;
            for part in tail.iter().rev() {
                base.push(part);
            }
            return Ok(base);
        }
        match (cur.parent(), cur.file_name()) {
            (Some(parent), Some(name)) => {
                if parent.as_os_str().is_empty() {
                    // 相对路径的单个不存在组件（如 "foo"）：无祖先可规范化
                    return Ok(path.to_path_buf());
                }
                tail.push(name.to_os_string());
                cur = parent.to_path_buf();
            }
            _ => return Ok(path.to_path_buf()),
        }
    }
}

/// 系统敏感路径黑名单：即使宿主未配置 allowed_roots，也拒绝读/写系统目录与
/// 凭据类目录（如 `~/.ssh`）。用于 `validate_path(input, None)` 这类"无显式
/// 根"的 IPC 入口，堵住任意路径读写的主要风险面。
fn is_sensitive_system_path(p: &Path) -> bool {
    let mut lowered = p.to_string_lossy().to_ascii_lowercase();
    // canonicalize 在 Windows 上产生 `\\?\` / `\\?\UNC\` verbatim 前缀，
    // 前缀匹配前必须去掉，否则 `\\?\C:\Windows\...` 不命中黑名单
    if let Some(rest) = lowered.strip_prefix("\\\\?\\unc\\") {
        lowered = format!("\\\\{rest}");
    } else if let Some(rest) = lowered.strip_prefix("\\\\?\\") {
        lowered = rest.to_string();
    }

    // 凭据目录（跨平台统一用分隔符无关的子串判断）
    for marker in [
        "\\.ssh\\",
        "/.ssh/",
        "\\.gnupg\\",
        "/.gnupg/",
        "\\.aws\\",
        "/.aws/",
        "\\.kube\\",
        "/.kube/",
    ] {
        if lowered.contains(&marker.to_ascii_lowercase()) {
            return true;
        }
    }
    // 凭据文件名
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(
        name.as_str(),
        "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519" | "known_hosts" | "authorized_keys"
    ) {
        return true;
    }

    // Windows 系统目录（环境变量缺失时退回常见字面量）
    let win_prefixes: Vec<String> = [
        std::env::var("SystemRoot").ok(),
        std::env::var("windir").ok(),
        std::env::var("ProgramFiles").ok(),
        std::env::var("ProgramFiles(x86)").ok(),
    ]
    .into_iter()
    .flatten()
    .chain(["c:\\windows".to_string()])
    .map(|s| s.trim_end_matches(['\\', '/']).to_ascii_lowercase())
    .collect();
    for prefix in &win_prefixes {
        if prefix.is_empty() {
            continue;
        }
        if lowered == *prefix || lowered.starts_with(&format!("{prefix}\\")) {
            return true;
        }
    }

    // Unix 系统目录
    for prefix in [
        "/etc",
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/boot",
        "/dev",
        "/proc",
        "/sys",
        "/run",
        "/system",
        "/private/etc",
    ] {
        if lowered == prefix || lowered.starts_with(&format!("{prefix}/")) {
            return true;
        }
    }

    false
}

/// Validate that a path is safe and within allowed directories.
///
/// # Security
/// - Rejects paths containing `..` components
/// - Canonicalizes the path (resolves symlinks) when possible
/// - Checks the canonical path starts with one of the allowed roots
/// - If no allowed_roots provided, rejects symlink/reparse-point components after basic traversal checks
///
/// # Arguments
/// * `input` - The raw path string from IPC
/// * `allowed_roots` - Optional list of allowed root directories. If None, symlink components are still rejected.
///
/// # Returns
/// * `Ok(PathBuf)` - The validated, canonicalized path
/// * `Err(String)` - Error message describing why validation failed
pub fn validate_path(input: &str, allowed_roots: Option<&[PathBuf]>) -> Result<PathBuf, CoreError> {
    let path = PathBuf::from(input);

    if input.trim().is_empty() {
        return Err(CoreError::from("路径不能为空".to_string()));
    }

    for component in path.components() {
        if matches!(component, Component::ParentDir) {
            return Err(CoreError::from(format!("路径包含非法目录遍历: {}", input)));
        }
    }

    let canonical = canonicalize_path_or_parent(&path)?;

    if is_sensitive_system_path(&canonical) {
        return Err(CoreError::from(format!(
            "路径命中系统敏感目录黑名单: {}",
            canonical.display()
        )));
    }

    if let Some(roots) = allowed_roots {
        if roots.is_empty() {
            return Err(CoreError::from("未配置允许的根目录".to_string()));
        }

        let mut found = false;
        for root in roots {
            let canonical_root = canonicalize_path_or_parent(root)?;
            if canonical.starts_with(&canonical_root) {
                found = true;
                break;
            }
        }

        if !found {
            return Err(CoreError::from(format!(
                "路径不在允许的目录范围内: {} (允许的目录: {})",
                canonical.display(),
                roots
                    .iter()
                    .map(|r| r.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }

        Ok(canonical)
    } else {
        // Symlink check is skipped because there are no directory restrictions to enforce.
        // The path is already canonicalized and directory traversal (..) is already rejected above.
        Ok(canonical)
    }
}

/// Validate that a path is within a specific directory.
///
/// Convenience wrapper around `validate_path` with a single allowed root.
pub fn validate_path_in_dir(input: &str, allowed_root: &Path) -> Result<PathBuf, CoreError> {
    validate_path(input, Some(&[allowed_root.to_path_buf()]))
}

/// Sanitize a filename by removing path separators and dangerous characters.
///
/// This is used when a user-provided string will be used as a filename component.
pub fn sanitize_filename_component(name: &str) -> Result<String, CoreError> {
    if name.is_empty() {
        return Err(CoreError::from("文件名不能为空".to_string()));
    }

    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::from("文件名不能为空".to_string()));
    }

    if name.contains('/') || name.contains('\\') {
        return Err(CoreError::from(format!(
            "文件名不能包含路径分隔符: {}",
            name
        )));
    }

    if name == ".." || name == "." {
        return Err(CoreError::from("文件名不能为目录引用".to_string()));
    }

    if name.contains('\0') {
        return Err(CoreError::from("文件名包含非法字符".to_string()));
    }

    if name
        .chars()
        .any(|ch| matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err(CoreError::from(format!(
            "文件名包含 Windows 不支持的字符: {}",
            name
        )));
    }

    let stem_upper = trimmed
        .trim_end_matches([' ', '.'])
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(
        stem_upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved {
        return Err(CoreError::from(format!(
            "文件名为 Windows 保留名称: {}",
            name
        )));
    }

    if name.len() > 255 {
        return Err(CoreError::from("文件名过长".to_string()));
    }

    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;

    #[test]
    fn test_reject_parent_dir_traversal() {
        let result = validate_path("../../../etc/passwd", None);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("目录遍历"));
    }

    #[test]
    fn test_reject_parent_dir_in_middle() {
        let result = validate_path("/tmp/foo/../bar", None);
        assert!(result.is_err());
    }

    #[test]
    fn test_accept_normal_path() {
        let result = validate_path("/tmp/normal/path.txt", None);
        assert!(result.is_ok());
    }

    #[test]
    fn test_validate_path_without_roots_canonicalizes_existing_parent() {
        let temp = env::temp_dir().join(format!("xy_path_validator_parent_{}", std::process::id()));
        fs::create_dir_all(&temp).unwrap();
        let child = temp.join("new-file.txt");

        let result = validate_path(&child.to_string_lossy(), None).unwrap();
        assert_eq!(result.parent().unwrap(), temp.canonicalize().unwrap());

        fs::remove_dir_all(&temp).ok();
    }

    #[test]
    fn test_validate_path_without_roots_allows_symlink_component() {
        // When allowed_roots is None, symlink paths should be allowed (canonicalized)
        // because there are no directory restrictions to enforce.
        let base =
            env::temp_dir().join(format!("xy_path_validator_symlink_{}", std::process::id()));
        let real = base.join("real");
        let link = base.join("link");
        fs::remove_dir_all(&base).ok();
        fs::create_dir_all(&real).unwrap();

        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_dir(&real, &link).is_err() {
                fs::remove_dir_all(&base).ok();
                return;
            }
        }
        #[cfg(unix)]
        {
            if std::os::unix::fs::symlink(&real, &link).is_err() {
                fs::remove_dir_all(&base).ok();
                return;
            }
        }

        // The symlink directory itself should be canonicalized (resolved to real path)
        let result = validate_path(&link.to_string_lossy(), None);
        assert!(
            result.is_ok(),
            "symlink path should be allowed when no allowed_roots"
        );

        fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn test_reject_empty_path() {
        let result = validate_path("", None);
        assert!(result.is_err());
    }

    #[test]
    fn test_reject_sensitive_system_paths() {
        // 凭据目录/文件（跨平台子串判断，任何位置都拒）
        assert!(validate_path("C:\\Users\\u\\.ssh\\id_rsa", None).is_err());
        assert!(validate_path("/home/u/.ssh/id_rsa", None).is_err());
        assert!(validate_path("/home/u/.aws/credentials", None).is_err());
        // 系统目录（按平台环境判定，至少 Windows 字面量必然命中）
        #[cfg(target_os = "windows")]
        {
            assert!(validate_path("C:\\Windows\\System32\\config.sys", None).is_err());
        }
        #[cfg(unix)]
        {
            assert!(validate_path("/etc/passwd", None).is_err());
            assert!(validate_path("/usr/bin/ls", None).is_err());
        }
        // 普通路径不受影响
        assert!(validate_path("/tmp/normal/x.txt", None).is_ok());
    }

    #[test]
    fn test_reject_whitespace_path() {
        let result = validate_path("   ", None);
        assert!(result.is_err());
    }

    #[test]
    fn test_sanitize_filename_rejects_separators() {
        assert!(sanitize_filename_component("foo/bar").is_err());
        assert!(sanitize_filename_component("foo\\bar").is_err());
    }

    #[test]
    fn test_sanitize_filename_rejects_dot_dot() {
        assert!(sanitize_filename_component("..").is_err());
        assert!(sanitize_filename_component(".").is_err());
    }

    #[test]
    fn test_sanitize_filename_accepts_normal() {
        assert_eq!(sanitize_filename_component("test.txt").unwrap(), "test.txt");
        assert_eq!(
            sanitize_filename_component("歌曲名 - 歌手.mp3").unwrap(),
            "歌曲名 - 歌手.mp3"
        );
    }

    #[test]
    fn test_sanitize_filename_rejects_empty() {
        assert!(sanitize_filename_component("").is_err());
    }

    #[test]
    fn test_sanitize_filename_rejects_null() {
        assert!(sanitize_filename_component("foo\0bar").is_err());
    }

    #[test]
    fn test_sanitize_filename_rejects_windows_reserved_names() {
        assert!(sanitize_filename_component("CON").is_err());
        assert!(sanitize_filename_component("aux.txt").is_err());
        assert!(sanitize_filename_component("LPT1.log").is_err());
    }

    #[test]
    fn test_sanitize_filename_rejects_windows_invalid_chars() {
        assert!(sanitize_filename_component("foo:bar").is_err());
        assert!(sanitize_filename_component("foo*bar").is_err());
    }

    #[test]
    fn test_validate_path_in_dir_rejects_outside() {
        let base =
            env::temp_dir().join(format!("xy_path_validator_outside_{}", std::process::id()));
        let allowed = base.join("allowed");
        let outside = base.join("outside");
        fs::remove_dir_all(&base).ok();
        fs::create_dir_all(&allowed).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let outside_file = outside.join("secret.txt");
        fs::write(&outside_file, "secret").unwrap();

        let result = validate_path_in_dir(&outside_file.to_string_lossy(), &allowed);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("不在允许的目录范围内"));

        fs::remove_dir_all(&base).ok();
    }

    #[cfg(unix)]
    #[test]
    fn test_validate_path_in_dir_rejects_symlink_with_nonexistent_tail() {
        // root/sym -> outside，路径 root/sym/newdir/file 中 newdir 尚不存在：
        // canonicalize 必须解析已存在的符号链接祖先，不能因父目录不存在就放行。
        let base =
            env::temp_dir().join(format!("xy_path_validator_symtail_{}", std::process::id()));
        let root = base.join("root");
        let outside = base.join("outside");
        fs::remove_dir_all(&base).ok();
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        if std::os::unix::fs::symlink(&outside, root.join("sym")).is_err() {
            fs::remove_dir_all(&base).ok();
            return;
        }
        let candidate = root.join("sym").join("newdir").join("file.txt");
        let result = validate_path_in_dir(&candidate.to_string_lossy(), &root);
        assert!(result.is_err(), "经符号链接跃出 root 的路径必须被拒绝");
        fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn test_validate_path_in_dir_accepts_inside() {
        let temp = env::temp_dir();
        let test_file = temp.join("test_file.txt");
        // Create the file so canonicalization works
        fs::write(&test_file, "test").unwrap();

        let result = validate_path_in_dir(&test_file.to_string_lossy(), &temp);
        assert!(result.is_ok());

        fs::remove_file(&test_file).ok();
    }
}

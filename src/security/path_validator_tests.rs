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
    let base = env::temp_dir().join(format!("xy_path_validator_symlink_{}", std::process::id()));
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
    let base = env::temp_dir().join(format!("xy_path_validator_outside_{}", std::process::id()));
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
    let base = env::temp_dir().join(format!("xy_path_validator_symtail_{}", std::process::id()));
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

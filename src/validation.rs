//! 账号字段校验（单点实现）。
//!
//! 基准：Server `server/src/handlers/helpers.rs:34-93`
//! （`is_valid_email` / `validate_ciyuanxi_id` / `validate_nickname`，含 CJK 区间）。
//!
//! 三端差异矩阵（详见各函数文档）：
//! | 字段 | Server | Desktop useAuthForm.ts | Mobile account_dialogs.profile.dart |
//! |---|---|---|---|
//! | 邮箱 | 结构化校验：1 个 @、local/domain 非空、domain 含 `.` 且不以 `.` 开头 | 正则 `[^\s@]+@[^\s@]+\.[^\s@]+`（更宽松：允许 `a@.com`） | 未独立校验（复用 Server 响应） |
//! | 弦予号 | 6-20 字符，仅 ASCII 字母/数字 | 正则 `^[a-zA-Z0-9]{6,20}$`（等价） | 正则 `^[a-zA-Z0-9]{6,20}$`（等价） |
//! | 昵称 | 长度 min-max（chars 计数），仅字母/数字/汉字（CJK 三区间） | 仅注册时校验：≤20 字符 + 正则 `^[a-zA-Z0-9\u4e00-\u9fff\u3400-\u4dbf\uf900-\ufaff]+$`（等价 CJK 区间） | 未独立校验 |
//!
//! 统一以 Server 版为基准（最严格、结构化），Desktop 的邮箱正则是其宽松子集。

/// 邮箱是否合法（Server 结构化校验）。
///
/// 与 Desktop `EMAIL_RE` 的差异：Desktop 允许形如 `a@.com`（域名以点开头）
/// 与 `a@b..com`（连续点）；Server 版拒绝。此处取 Server（更严格）。
pub fn is_valid_email(email: &str) -> bool {
    let email = email.trim();
    if email.is_empty() || !email.contains('@') || email.contains(' ') {
        return false;
    }
    let mut parts = email.split('@');
    let local = parts.next().unwrap_or("");
    let domain = parts.next().unwrap_or("");
    let rest = parts.next();
    !local.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && rest.is_none()
}

/// 弦予号是否合法：6-20 个字符，仅 ASCII 字母或数字。
pub fn validate_ciyuanxi_id(id: &str) -> Result<(), &'static str> {
    let len = id.chars().count();
    if !(6..=20).contains(&len) {
        return Err("弦予号长度为 6-20 个字符");
    }
    for c in id.chars() {
        if !c.is_ascii_alphanumeric() {
            return Err("弦予号只能包含字母或数字");
        }
    }
    Ok(())
}

fn is_cjk_char(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
        || ('\u{3400}'..='\u{4dbf}').contains(&c)
        || ('\u{f900}'..='\u{faff}').contains(&c)
}

/// 昵称是否合法：长度（chars 计数）在 [min, max]，仅字母、数字、汉字。
///
/// CJK 区间与 Desktop 正则一致：`\u4e00-\u9fff`、`\u3400-\u4dbf`、`\uf900-\ufaff`。
/// Desktop 默认 max=20；min 由调用方给（Server 注册链路传 1）。
pub fn validate_nickname(nickname: &str, min: usize, max: usize) -> Result<(), &'static str> {
    let len = nickname.chars().count();
    if len < min || len > max {
        return Err("昵称长度不符合要求");
    }
    for c in nickname.chars() {
        if !c.is_ascii_alphanumeric() && !is_cjk_char(c) {
            return Err("昵称仅支持字母、数字、汉字");
        }
    }
    Ok(())
}

/// 注册昵称便捷校验（对齐 Desktop：可选，填了才校验，max=20）。
pub fn validate_nickname_register(nickname: &str) -> Result<(), &'static str> {
    let n = nickname.trim();
    if n.is_empty() {
        return Ok(()); // Desktop：昵称可空
    }
    validate_nickname(n, 1, 20)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_cases() {
        assert!(is_valid_email("a@b.com"));
        assert!(is_valid_email(" a@b.cn "));
        assert!(is_valid_email("a.b+c@d.e.f"));
        assert!(!is_valid_email(""));
        assert!(!is_valid_email("a@b"));
        assert!(!is_valid_email("a@.com")); // Desktop 放行、Server/本实现拒绝
        assert!(!is_valid_email("@b.com"));
        assert!(!is_valid_email("a b@c.com"));
        assert!(!is_valid_email("a@b@c.com"));
        assert!(is_valid_email("a@b.")); // Server 基准同样放行（仅要求含 .），保持一致
    }

    #[test]
    fn ciyuanxi_id_cases() {
        assert!(validate_ciyuanxi_id("abc123").is_ok());
        assert!(validate_ciyuanxi_id("12345678901234567890").is_ok()); // 20
        assert!(validate_ciyuanxi_id("abc12").is_err()); // 5
        assert!(validate_ciyuanxi_id("123456789012345678901").is_err()); // 21
        assert!(validate_ciyuanxi_id("abc 123").is_err());
        assert!(validate_ciyuanxi_id("弦予000001").is_err());
    }

    #[test]
    fn nickname_cases() {
        assert!(validate_nickname("小明", 1, 20).is_ok());
        assert!(validate_nickname("User123", 1, 20).is_ok());
        assert!(validate_nickname("𡈽", 1, 20).is_err()); // 扩展 B 区不在三区间
        assert!(validate_nickname("龿龻", 1, 20).is_ok()); // \uf900-\ufaff
        assert!(validate_nickname("a!", 1, 20).is_err());
        assert!(validate_nickname("", 1, 20).is_err());
        assert!(validate_nickname("字", 2, 20).is_err());
    }

    #[test]
    fn register_nickname_optional() {
        assert!(validate_nickname_register("").is_ok());
        assert!(validate_nickname_register("  ").is_ok());
        assert!(validate_nickname_register("abc!").is_err());
        assert!(validate_nickname_register("弦予用户").is_ok());
    }
}

//! 设置统一后端存储（kv 形态，SQLite 单库与统计/曲库同路径）。
//!
//! 设计目标（统一三端持久化，对齐「同步也在后端」的架构）：
//! - 键 = Dart 侧 `AppSettings` 字段名（与设置同步 payload / 分节账本同键空间，
//!   存储、同步、整机恢复一源三用，杜绝各端自造键名）；
//! - 值 = JSON 编码的原始值（bool/int/double/String/List），host 侧编解码；
//! - 批量 upsert 单事务（persist 一次写盘 = 一次 fsync 量级的提交，替代
//!   逐键 set 的 N 次写）；
//! - 读取全量返回 JSON 对象，host 侧与默认值合并后构建 `AppSettings`。
//!
//! 漂移防护：host 侧不再维护「两张清单」，写集来自变更 diff、读集来自
//! 全量 kv —— 结构上不存在「读而不写」键（存量迁移由 host 一次性导入）。

use crate::error::CoreError;
use rusqlite::Connection;
use serde_json::{Map, Value};

/// 确保设置 kv 表存在（复用统计库连接，幂等）。
pub fn ensure_settings_kv_schema(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS settings_kv (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at INTEGER NOT NULL DEFAULT 0
        );",
    )
    .map_err(|e| e.to_string())
    .map_err(CoreError::from)
}

/// 全量读取：返回 `{ "字段名": 原始JSON值, ... }` 对象 JSON 串。
/// 值列本身即 JSON 文本：合法 JSON 直接按原样嵌入（不重新解析/重排键序），
/// 非法文本按 JSON 字符串转义兜底。
pub fn get_all_settings_json(conn: &Connection) -> Result<String, CoreError> {
    ensure_settings_kv_schema(conn)?;
    let mut stmt = conn
        .prepare("SELECT key, value FROM settings_kv")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut out = String::from("{");
    let mut first = true;
    for row in rows {
        let (k, raw) = row.map_err(|e| e.to_string())?;
        let trimmed = raw.trim();
        let encoded_value = if !trimmed.is_empty() && serde_json::from_str::<Value>(trimmed).is_ok()
        {
            trimmed.to_string()
        } else {
            serde_json::to_string(&raw).map_err(|e| e.to_string())?
        };
        let encoded_key = serde_json::to_string(&k).map_err(|e| e.to_string())?;
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(&encoded_key);
        out.push(':');
        out.push_str(&encoded_value);
    }
    out.push('}');
    Ok(out)
}

/// 批量 upsert：`entries_json` 为 `{ "字段名": 原始JSON值, ... }`，单事务提交。
/// 传 `{}` 视为 no-op（不做无谓写放大）。
pub fn set_settings_json(conn: &mut Connection, entries_json: &str) -> Result<(), CoreError> {
    let entries: Map<String, Value> = match serde_json::from_str(entries_json) {
        Ok(Value::Object(m)) => m,
        Ok(_) => {
            return Err(CoreError::from(
                "settings entries 必须是 JSON 对象".to_string(),
            ))
        }
        Err(e) => return Err(CoreError::from(format!("settings entries 解析失败: {e}"))),
    };
    if entries.is_empty() {
        return Ok(());
    }
    ensure_settings_kv_schema(conn)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO settings_kv (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value,
                 updated_at = excluded.updated_at",
            )
            .map_err(|e| e.to_string())?;
        for (k, v) in &entries {
            stmt.execute(rusqlite::params![k, v.to_string(), now])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit()
        .map_err(|e| e.to_string())
        .map_err(CoreError::from)
}

/// 批量删除（键名 JSON 数组），返回删除行数。供设置重置/分区清理使用。
pub fn delete_settings_keys(conn: &mut Connection, keys_json: &str) -> Result<usize, CoreError> {
    let keys: Vec<String> = match serde_json::from_str(keys_json) {
        Ok(Value::Array(a)) => a
            .into_iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect(),
        _ => {
            return Err(CoreError::from(
                "settings keys 必须是 JSON 字符串数组".to_string(),
            ))
        }
    };
    if keys.is_empty() {
        return Ok(0);
    }
    ensure_settings_kv_schema(conn)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut deleted = 0usize;
    {
        let mut stmt = tx
            .prepare("DELETE FROM settings_kv WHERE key = ?1")
            .map_err(|e| e.to_string())?;
        for k in &keys {
            let n = stmt
                .execute(rusqlite::params![k])
                .map_err(|e| e.to_string())?;
            deleted += n;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mem() -> Connection {
        Connection::open_in_memory().unwrap()
    }

    #[test]
    fn set_then_get_roundtrip() {
        let mut conn = mem();
        set_settings_json(
            &mut conn,
            r#"{"lyricBlur":false,"volume":0.75,"scanFormats":["mp3","flac"],"name":"弦予"}"#,
        )
        .unwrap();
        let out = get_all_settings_json(&conn).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["lyricBlur"], json!(false));
        assert_eq!(v["volume"], json!(0.75));
        assert_eq!(v["scanFormats"], json!(["mp3", "flac"]));
        assert_eq!(v["name"], json!("弦予"));
    }

    #[test]
    fn upsert_overwrites() {
        let mut conn = mem();
        set_settings_json(&mut conn, r#"{"volume":1.0}"#).unwrap();
        set_settings_json(&mut conn, r#"{"volume":0.5,"lastTab":2}"#).unwrap();
        let v: Value = serde_json::from_str(&get_all_settings_json(&conn).unwrap()).unwrap();
        assert_eq!(v["volume"], json!(0.5));
        assert_eq!(v["lastTab"], json!(2));
        assert_eq!(v.as_object().unwrap().len(), 2);
    }

    #[test]
    fn empty_entries_is_noop() {
        let mut conn = mem();
        set_settings_json(&mut conn, "{}").unwrap();
        let v: Value = serde_json::from_str(&get_all_settings_json(&conn).unwrap()).unwrap();
        assert!(v.as_object().unwrap().is_empty());
    }

    #[test]
    fn delete_keys() {
        let mut conn = mem();
        set_settings_json(&mut conn, r#"{"a":1,"b":2,"c":3}"#).unwrap();
        let n = delete_settings_keys(&mut conn, r#"["a","c","ghost"]"#).unwrap();
        assert_eq!(n, 2);
        let v: Value = serde_json::from_str(&get_all_settings_json(&conn).unwrap()).unwrap();
        assert_eq!(v.as_object().unwrap().len(), 1);
        assert!(v.get("b").is_some());
    }

    #[test]
    fn invalid_payload_rejected() {
        let mut conn = mem();
        assert!(set_settings_json(&mut conn, "not-json").is_err());
        assert!(set_settings_json(&mut conn, "[1,2]").is_err());
        assert!(delete_settings_keys(&mut conn, r#"{"a":1}"#).is_err());
    }
}

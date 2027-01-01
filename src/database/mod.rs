use crate::error::CoreError;
pub mod migrations;
pub mod repair;
pub mod reset;
pub mod schema;
pub mod state;

pub use state::DbState;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// 打开 SQLite 连接并确保 schema/迁移就绪（统计库与扫描曲库共用同一初始化流程）。
pub fn open_conn(db_path: &str) -> Result<rusqlite::Connection, CoreError> {
    let conn = rusqlite::Connection::open(db_path).map_err(|e| e.to_string())?;
    schema::configure_connection(&conn)?;
    schema::ensure_base_schema(&conn)?;
    migrations::run_migrations(&conn)?;
    Ok(conn)
}

/// 进程内按 db_path 复用的共享连接。
///
/// 封面热路径、曲库 bundle 等高频入口禁止每次 `open_conn`（重复建连 + 跑
/// schema / 迁移检查）；首开跑一次初始化，之后全局复用同一把连接互斥锁。
pub fn shared_conn(db_path: &str) -> Result<Arc<Mutex<rusqlite::Connection>>, CoreError> {
    static POOL: OnceLock<Mutex<HashMap<String, Arc<Mutex<rusqlite::Connection>>>>> =
        OnceLock::new();
    let pool = POOL.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = pool.lock().map_err(|_| "数据库连接池锁异常".to_string())?;
    if let Some(existing) = guard.get(db_path) {
        return Ok(existing.clone());
    }
    let conn = open_conn(db_path)?;
    let shared = Arc::new(Mutex::new(conn));
    guard.insert(db_path.to_owned(), shared.clone());
    Ok(shared)
}

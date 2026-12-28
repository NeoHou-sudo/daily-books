//! Daily Books v3 存储层。
//!
//! 职责：
//! - SQLite 连接与初始化（WAL、外键、`busy_timeout=15s`）；
//! - `secrets` 表加密读写（密钥文件 `secret.key`，AES-256-GCM）；
//! - `settings` / `door_state` 键值读写；
//! - 大模型 provider、邮箱账号、下载记录；
//! - 书架、阅读进度、阅读会话与统计（C.5）；
//! - 书源表与章节缓存；
//! - 备份记录表；
//! - 导出/迁移（`daily-books-bundle-v1` + v3 书架/书源）。
//!
//! 所有函数都由调用方传入 `&rusqlite::Connection`，方便测试与多端复用。
//! 错误统一为 [`StoreError`]，并实现了 `From<StoreError> for String`，
//! 上层 service 可以直接 `?` 转成 JSON 错误文案。

use rusqlite::Connection;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub mod backups;
pub mod bookshelf;
pub mod bundle;
pub mod crypto;
pub mod door_state;
pub mod douban_content;
pub mod owned;
pub mod providers;
pub mod search_history;
pub mod secrets;
pub mod settings;
pub mod sources;
pub mod zlib_content;

pub use backups::*;
pub use bookshelf::*;
pub use bundle::*;
pub use crypto::{decrypt, encrypt, mask, mask_secret};
pub use door_state::{get_state, set_state};
pub use douban_content::*;
pub use owned::*;
pub use providers::*;
pub use search_history::*;
pub use secrets::{
    delete_secret, get_secret, get_secret_with_key, has_secret, list_secret_names, set_secret,
    set_secret_with_key,
};
pub use settings::{get_raw, load_settings, save_settings, set_raw};
pub use sources::*;
pub use zlib_content::*;

/// 存储层统一错误。
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("数据库错误：{0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("文件读写错误：{0}")]
    Io(#[from] std::io::Error),
    #[error("数据格式错误：{0}")]
    Json(#[from] serde_json::Error),
    #[error("加密错误：{0}")]
    Crypto(String),
    #[error("参数不合法：{0}")]
    Invalid(String),
    #[error("没有找到：{0}")]
    NotFound(String),
}

pub type StoreResult<T> = Result<T, StoreError>;

impl From<StoreError> for String {
    fn from(err: StoreError) -> String {
        err.to_string()
    }
}

/// 当前时间：Unix 秒（f64，与表里的 `*_at` REAL 列一致）。
pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 本地日期字符串 `YYYY-MM-DD`。
pub fn today_local() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// 给一个已打开的连接设置运行参数：WAL、NORMAL、外键、15 秒忙等待。
pub fn configure_conn(conn: &Connection) -> StoreResult<()> {
    conn.busy_timeout(Duration::from_secs(15))?;
    // WAL 对内存库会返回 "memory"，不会报错；NORMAL 在 WAL 下安全且写入更快。
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; \
         PRAGMA synchronous=NORMAL; \
         PRAGMA foreign_keys=ON;",
    )?;
    Ok(())
}

/// 对现有连接执行幂等建表 / 增量迁移。
pub fn init_conn(conn: &Connection) -> StoreResult<()> {
    dailybooks_core::schema::init(conn)?;
    Ok(())
}

/// 打开指定路径的数据库：设置 WAL / 外键 / busy_timeout，并幂等初始化表结构。
pub fn open(path: impl AsRef<Path>) -> StoreResult<Connection> {
    let path = path.as_ref();
    let conn = Connection::open(path)?;
    configure_conn(&conn)?;
    dailybooks_core::schema::init(&conn)?;
    dailybooks_core::config::harden(path);
    Ok(conn)
}

/// 打开默认数据库（`config::db_path()`）：确保父目录存在、建表、设置运行参数。
pub fn default_conn() -> StoreResult<Connection> {
    let path = dailybooks_core::config::db_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    open(path)
}

/// 测试用内存数据库（已初始化表结构）。
pub fn in_memory() -> StoreResult<Connection> {
    let conn = Connection::open_in_memory()?;
    configure_conn(&conn)?;
    dailybooks_core::schema::init(&conn)?;
    Ok(conn)
}

/// 用 SQLite SAVEPOINT 包一段操作，可安全嵌套在外层事务里。
pub(crate) fn with_savepoint<T>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> StoreResult<T>,
) -> StoreResult<T> {
    conn.execute_batch("SAVEPOINT dailybooks_sp")?;
    match f(conn) {
        Ok(value) => {
            conn.execute_batch("RELEASE SAVEPOINT dailybooks_sp")?;
            Ok(value)
        }
        Err(err) => {
            let _ = conn.execute_batch(
                "ROLLBACK TO SAVEPOINT dailybooks_sp; RELEASE SAVEPOINT dailybooks_sp;",
            );
            Err(err)
        }
    }
}

/// 把 JSON 对象里的布尔值读出来：兼容 `true/false` 与 `1/0`。
pub(crate) fn json_bool(value: &serde_json::Value) -> Option<bool> {
    match value {
        serde_json::Value::Bool(b) => Some(*b),
        serde_json::Value::Number(n) => n.as_i64().map(|v| v != 0),
        serde_json::Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::{Mutex, MutexGuard};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// 临时数据目录（自动设置/恢复 `DAILY_BOOKS_HOME`，并在测试期间独占环境变量）。
    pub struct TempHome {
        pub dir: tempfile::TempDir,
        prev: Option<String>,
        _guard: MutexGuard<'static, ()>,
    }

    impl TempHome {
        pub fn path(&self) -> &std::path::Path {
            self.dir.path()
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            match &self.prev {
                Some(v) => std::env::set_var("DAILY_BOOKS_HOME", v),
                None => std::env::remove_var("DAILY_BOOKS_HOME"),
            }
        }
    }

    pub fn temp_home() -> TempHome {
        let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var("DAILY_BOOKS_HOME").ok();
        let dir = tempfile::tempdir().expect("创建临时目录失败");
        std::env::set_var("DAILY_BOOKS_HOME", dir.path());
        TempHome {
            dir,
            prev,
            _guard: guard,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_has_v3_tables_and_foreign_keys() {
        let conn = in_memory().unwrap();
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1, "外键必须打开");
        for table in [
            "settings",
            "secrets",
            "llm_providers",
            "mail_accounts",
            "downloads",
            "bookshelf",
            "reading_progress",
            "reading_sessions",
            "book_sources",
            "chapter_cache",
            "backups",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "缺少表 {table}");
        }
    }

    #[test]
    fn v32_columns_and_achievements_table_exist_after_migration() {
        let conn = in_memory().unwrap();
        // 用「旧库」建表：只跑 v3 原始 SCHEMA（不含 v3.2 新列），再走一遍迁移。
        conn.execute_batch(dailybooks_core::schema::SCHEMA).unwrap();
        // 迁移是幂等的：跑两遍不报错、不丢列。
        dailybooks_core::schema::migrate(&conn).unwrap();
        dailybooks_core::schema::migrate(&conn).unwrap();
        dailybooks_core::schema::init(&conn).unwrap();

        for (table, column) in [
            ("bookshelf", "word_count"),
            ("bookshelf", "price"),
            ("bookshelf", "price_source"),
            ("reading_sessions", "words"),
            ("reading_sessions", "percent_start"),
            ("reading_sessions", "percent_end"),
        ] {
            let n: i64 = conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = ?1"),
                    [column],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "{table} 应补上新列 {column}");
        }

        // 成就表存在，且能写入。
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='achievements'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "应建 achievements 表");
        conn.execute(
            "INSERT INTO achievements(id, unlocked_at) VALUES('books_1', 100.0)",
            [],
        )
        .unwrap();
        let unlocked_at: f64 = conn
            .query_row(
                "SELECT unlocked_at FROM achievements WHERE id = ?1",
                ["books_1"],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unlocked_at, 100.0, "成就应能读写");
    }

    #[test]
    fn default_conn_creates_data_home_and_db() {
        let home = test_support::temp_home();
        let path = home.path().join("nested").join("daily-books.db");
        // 用 open 明确指定嵌套路径，验证父目录由调用方负责；default_conn 走 config::db_path
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let conn = open(&path).unwrap();
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal.to_ascii_lowercase(), "wal", "文件库应启用 WAL");
        let timeout: i64 = conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(timeout, 15_000, "busy_timeout 应为 15 秒");
        drop(conn);

        let conn = default_conn().unwrap();
        let version: String = conn
            .query_row(
                "SELECT value FROM schema_meta WHERE key='version'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(version, dailybooks_core::schema::SCHEMA_VERSION);
        assert!(dailybooks_core::config::db_path().exists());
        // 父目录不存在时 default_conn 也会创建
        drop(conn);
        let fresh = home.path().join("fresh-home");
        std::env::set_var("DAILY_BOOKS_HOME", &fresh);
        let _conn = default_conn().unwrap();
        assert!(fresh.join("daily-books.db").exists());
    }
}

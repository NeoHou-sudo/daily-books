//! `door_state` 表：Z-Library 入口发现缓存、采集快照等临时状态。

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use crate::{StoreError, StoreResult};

fn check_key(key: &str) -> StoreResult<&str> {
    let key = key.trim();
    if key.is_empty() {
        return Err(StoreError::Invalid("状态键不能为空".to_string()));
    }
    Ok(key)
}

/// 读一个状态值；不存在或内容不是合法 JSON 时返回 `None`。
pub fn get_state(conn: &Connection, key: &str) -> StoreResult<Option<Value>> {
    let key = check_key(key)?;
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM door_state WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(match raw {
        Some(text) => serde_json::from_str::<Value>(&text).ok(),
        None => None,
    })
}

/// 写一个状态值（不存在则插入，存在则覆盖）。
pub fn set_state(conn: &Connection, key: &str, value: &Value) -> StoreResult<()> {
    let key = check_key(key)?;
    let text = serde_json::to_string(value)?;
    conn.execute(
        "INSERT INTO door_state(key, value) VALUES(?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, text],
    )?;
    Ok(())
}

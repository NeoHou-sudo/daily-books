//! `settings` 表读写：`key='app'` 的 JSON 设置，以及任意键的原始读写。

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::{StoreError, StoreResult};

fn check_key(key: &str) -> StoreResult<&str> {
    let key = key.trim();
    if key.is_empty() {
        return Err(StoreError::Invalid("设置键不能为空".to_string()));
    }
    Ok(key)
}

/// 读任意键的原始 JSON 值；不存在或内容不是合法 JSON 时返回 `None`（对齐 Python v2）。
pub fn get_raw(conn: &Connection, key: &str) -> StoreResult<Option<Value>> {
    let key = check_key(key)?;
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(match raw {
        Some(text) => serde_json::from_str::<Value>(&text).ok(),
        None => None,
    })
}

/// 写任意键的 JSON 值（不存在则插入，存在则覆盖）。
pub fn set_raw(conn: &Connection, key: &str, value: &Value) -> StoreResult<()> {
    let key = check_key(key)?;
    let text = serde_json::to_string(value)?;
    conn.execute(
        "INSERT INTO settings(key, value) VALUES(?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, text],
    )?;
    Ok(())
}

/// 读取用户设置：`settings` 表 `key='app'` 的行，经 `config::sanitize_settings`
/// 补默认值并去掉机密键。没有存过时返回默认设置。
pub fn load_settings(conn: &Connection) -> StoreResult<Value> {
    let stored = get_raw(conn, "app")?.unwrap_or_else(|| json!({}));
    Ok(dailybooks_core::config::sanitize_settings(&stored))
}

/// 合并写入设置：先读当前设置，经 `config::merge_settings` 校验/合并白名单键，
/// 写回 `key='app'`，返回写入后的完整设置。未知键与机密键会被忽略。
pub fn save_settings(conn: &Connection, patch: &Value) -> StoreResult<Value> {
    let current = load_settings(conn)?;
    let merged = dailybooks_core::config::merge_settings(&current, patch);
    set_raw(conn, "app", &merged)?;
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::door_state::{get_state, set_state};
    use serde_json::json;

    #[test]
    fn load_defaults_then_merge_and_persist() {
        let conn = crate::in_memory().unwrap();
        let defaults = dailybooks_core::config::default_settings();
        assert_eq!(load_settings(&conn).unwrap(), defaults);

        let saved = save_settings(
            &conn,
            &json!({
                "book_count": 99,
                "explore_ratio": 5,
                "theme": "dark",
                "evil": 1,
                "admin_password_hash": "hash",
                "session_secret": "sess"
            }),
        )
        .unwrap();
        assert_eq!(saved["book_count"], 50);
        assert_eq!(saved["explore_ratio"], 0.5);
        assert_eq!(saved["theme"], "dark");
        assert!(saved.get("evil").is_none());
        assert!(saved.get("admin_password_hash").is_none());
        assert!(saved.get("session_secret").is_none());

        // 回读确认真的落库了
        let again = load_settings(&conn).unwrap();
        assert_eq!(again["book_count"], 50);
        assert_eq!(again["theme"], "dark");

        // 第二次只改一项，其余保持
        let patched = save_settings(&conn, &json!({"book_count": 7})).unwrap();
        assert_eq!(patched["book_count"], 7);
        assert_eq!(patched["theme"], "dark");
        assert_eq!(load_settings(&conn).unwrap()["book_count"], 7);
    }

    #[test]
    fn load_drops_stored_secret_keys() {
        let conn = crate::in_memory().unwrap();
        set_raw(
            &conn,
            "app",
            &json!({"book_count": 9, "admin_password_hash": "abc", "session_secret": "s"}),
        )
        .unwrap();
        let loaded = load_settings(&conn).unwrap();
        assert_eq!(loaded["book_count"], 9);
        assert!(loaded.get("admin_password_hash").is_none());
        assert!(loaded.get("session_secret").is_none());
    }

    #[test]
    fn raw_values_and_invalid_json() {
        let conn = crate::in_memory().unwrap();
        assert_eq!(get_raw(&conn, "door").unwrap(), None);
        set_raw(&conn, "door", &json!({"address": "https://example.com", "n": 3})).unwrap();
        assert_eq!(
            get_raw(&conn, "door").unwrap().unwrap()["address"],
            "https://example.com"
        );
        // 非 JSON 内容按 None 处理，不抛错
        conn.execute(
            "INSERT INTO settings(key, value) VALUES('broken', 'not-json')",
            [],
        )
        .unwrap();
        assert_eq!(get_raw(&conn, "broken").unwrap(), None);
        assert!(get_raw(&conn, " ").is_err());
        assert!(set_raw(&conn, "", &json!(1)).is_err());
    }

    #[test]
    fn door_state_roundtrip() {
        let conn = crate::in_memory().unwrap();
        assert_eq!(get_state(&conn, "zlib_door").unwrap(), None);
        let state = json!({"address": "https://z.example", "checked_at": 123.5});
        set_state(&conn, "zlib_door", &state).unwrap();
        assert_eq!(get_state(&conn, "zlib_door").unwrap().unwrap(), state);
        set_state(&conn, "zlib_door", &json!({"address": "https://new.example"})).unwrap();
        assert_eq!(
            get_state(&conn, "zlib_door").unwrap().unwrap()["address"],
            "https://new.example"
        );
        assert!(set_state(&conn, " ", &json!(1)).is_err());
    }
}

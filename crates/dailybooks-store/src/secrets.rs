//! `secrets` 表：Z-Library 密码、WebDAV 密码等敏感值的加密存取。
//!
//! 密文按 base64 字节存进 `value_enc` BLOB 列；密钥来自 `config::key_path()`。

use rusqlite::{params, Connection, OptionalExtension};

use crate::crypto;
use crate::{now_secs, StoreError, StoreResult};

fn check_name(name: &str) -> StoreResult<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(StoreError::Invalid("机密名称不能为空".to_string()));
    }
    Ok(name.to_string())
}

/// 写入（或覆盖）一个机密。
pub fn set_secret(conn: &Connection, name: &str, plaintext: &str) -> StoreResult<()> {
    let blob = crypto::encrypt(plaintext)?;
    set_secret_blob(conn, name, blob)
}

/// 同 [`set_secret`]，但用指定路径的密钥文件（不依赖进程环境变量 `DAILY_BOOKS_HOME`）。
pub fn set_secret_with_key(
    conn: &Connection,
    key_path: &std::path::Path,
    name: &str,
    plaintext: &str,
) -> StoreResult<()> {
    let blob = crypto::encrypt_with_key_path(plaintext, key_path)?;
    set_secret_blob(conn, name, blob)
}

fn set_secret_blob(conn: &Connection, name: &str, blob: Vec<u8>) -> StoreResult<()> {
    let name = check_name(name)?;
    conn.execute(
        "INSERT INTO secrets(name, value_enc, updated_at) VALUES(?1, ?2, ?3) \
         ON CONFLICT(name) DO UPDATE SET value_enc = excluded.value_enc, \
         updated_at = excluded.updated_at",
        params![name, blob, now_secs()],
    )?;
    Ok(())
}

/// 读取并解密一个机密；不存在返回 `Ok(None)`，密文被篡改/密钥不对返回错误。
pub fn get_secret(conn: &Connection, name: &str) -> StoreResult<Option<String>> {
    let name = check_name(name)?;
    let blob: Option<Vec<u8>> = conn
        .query_row(
            "SELECT value_enc FROM secrets WHERE name = ?1",
            [&name],
            |row| row.get(0),
        )
        .optional()?;
    match blob {
        None => Ok(None),
        Some(bytes) if bytes.is_empty() => Ok(None),
        Some(bytes) => crypto::decrypt(&bytes).map(Some),
    }
}

/// 同 [`get_secret`]，但用指定路径的密钥文件。
pub fn get_secret_with_key(
    conn: &Connection,
    key_path: &std::path::Path,
    name: &str,
) -> StoreResult<Option<String>> {
    let name = check_name(name)?;
    let blob: Option<Vec<u8>> = conn
        .query_row(
            "SELECT value_enc FROM secrets WHERE name = ?1",
            [&name],
            |row| row.get(0),
        )
        .optional()?;
    match blob {
        None => Ok(None),
        Some(bytes) if bytes.is_empty() => Ok(None),
        Some(bytes) => crypto::decrypt_with_key_path(&bytes, key_path).map(Some),
    }
}

/// 是否存有该机密。
pub fn has_secret(conn: &Connection, name: &str) -> StoreResult<bool> {
    let name = check_name(name)?;
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM secrets WHERE name = ?1 AND length(value_enc) > 0",
            [&name],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

/// 删除一个机密；返回是否删掉了已有行。
pub fn delete_secret(conn: &Connection, name: &str) -> StoreResult<bool> {
    let name = check_name(name)?;
    let affected = conn.execute("DELETE FROM secrets WHERE name = ?1", [&name])?;
    Ok(affected > 0)
}

/// 全部机密名称（按名称排序），不读密文。
pub fn list_secret_names(conn: &Connection) -> StoreResult<Vec<String>> {
    let mut stmt = conn.prepare("SELECT name FROM secrets ORDER BY name")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_home;

    #[test]
    fn secret_roundtrip_and_tamper() {
        let _home = temp_home();
        let conn = crate::in_memory().unwrap();

        assert_eq!(get_secret(&conn, "zlib_password").unwrap(), None);
        assert!(!has_secret(&conn, "zlib_password").unwrap());

        set_secret(&conn, "zlib_password", "超长密码·with symbols !@#$%").unwrap();
        assert!(has_secret(&conn, "zlib_password").unwrap());
        assert_eq!(
            get_secret(&conn, "zlib_password").unwrap().as_deref(),
            Some("超长密码·with symbols !@#$%")
        );

        // 密文里不能出现明文
        let blob: Vec<u8> = conn
            .query_row(
                "SELECT value_enc FROM secrets WHERE name = 'zlib_password'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let plain = "超长密码·with symbols !@#$%";
        assert!(!blob.windows(plain.len()).any(|w| w == plain.as_bytes()));

        // 覆盖写入
        set_secret(&conn, "zlib_password", "new-pass").unwrap();
        assert_eq!(
            get_secret(&conn, "zlib_password").unwrap().as_deref(),
            Some("new-pass")
        );

        set_secret(&conn, "webdav_password", "webdav").unwrap();
        assert_eq!(
            list_secret_names(&conn).unwrap(),
            vec!["webdav_password", "zlib_password"]
        );

        // 篡改密文必须报错
        conn.execute(
            "UPDATE secrets SET value_enc = X'DEADBEEF' WHERE name = 'zlib_password'",
            [],
        )
        .unwrap();
        assert!(get_secret(&conn, "zlib_password").is_err());

        assert!(delete_secret(&conn, "zlib_password").unwrap());
        assert!(!delete_secret(&conn, "zlib_password").unwrap());
        assert_eq!(get_secret(&conn, "zlib_password").unwrap(), None);
        assert_eq!(list_secret_names(&conn).unwrap(), vec!["webdav_password"]);
    }

    #[test]
    fn empty_name_rejected() {
        let _home = temp_home();
        let conn = crate::in_memory().unwrap();
        assert!(set_secret(&conn, "  ", "x").is_err());
        assert!(get_secret(&conn, "").is_err());
        assert!(has_secret(&conn, "").is_err());
    }

    #[test]
    fn missing_key_file_does_not_regenerate_on_decrypt() {
        let home = temp_home();
        let conn = crate::in_memory().unwrap();
        set_secret(&conn, "zlib_password", "pw").unwrap();
        let key_path = dailybooks_core::config::key_path();
        assert!(key_path.exists());
        std::fs::remove_file(&key_path).unwrap();
        assert!(get_secret(&conn, "zlib_password").is_err(), "密钥丢了必须报错");
        assert!(!key_path.exists(), "解密失败不应悄悄生成新密钥");
        let _ = home;
    }
}

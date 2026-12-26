//! `backups` 表：本地 / WebDAV 备份记录。

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::{now_secs, StoreResult};

/// 写入一条备份记录所需的字段。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewBackup {
    /// local | webdav；空串默认 `local`
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub remote_path: String,
    #[serde(default)]
    pub size: i64,
    /// Unix 秒；为 0 时自动填当前时间
    #[serde(default)]
    pub created_at: f64,
}

/// `backups` 表的一行。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BackupRecord {
    pub id: i64,
    pub kind: String,
    pub path: String,
    pub remote_path: String,
    pub size: i64,
    pub created_at: f64,
}

fn map_backup(row: &rusqlite::Row<'_>) -> rusqlite::Result<BackupRecord> {
    Ok(BackupRecord {
        id: row.get(0)?,
        kind: row.get(1)?,
        path: row.get(2)?,
        remote_path: row.get(3)?,
        size: row.get(4)?,
        created_at: row.get(5)?,
    })
}

/// 插入一条备份记录，返回自增 id。
pub fn insert_backup(conn: &Connection, backup: &NewBackup) -> StoreResult<i64> {
    let kind = {
        let k = backup.kind.trim();
        if k.is_empty() {
            "local"
        } else {
            k
        }
    };
    let created_at = if backup.created_at > 0.0 {
        backup.created_at
    } else {
        now_secs()
    };
    conn.execute(
        "INSERT INTO backups(kind, path, remote_path, size, created_at) VALUES(?1, ?2, ?3, ?4, ?5)",
        params![
            kind,
            backup.path.trim(),
            backup.remote_path.trim(),
            backup.size.max(0),
            created_at
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 全部备份记录（新的在前）。
pub fn list_backups(conn: &Connection) -> StoreResult<Vec<BackupRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, kind, path, remote_path, size, created_at FROM backups \
         ORDER BY created_at DESC, id DESC",
    )?;
    let rows = stmt.query_map([], map_backup)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 删除一条备份记录；返回是否删掉了已有行。
pub fn delete_backup(conn: &Connection, id: i64) -> StoreResult<bool> {
    let affected = conn.execute("DELETE FROM backups WHERE id = ?1", [id])?;
    Ok(affected > 0)
}

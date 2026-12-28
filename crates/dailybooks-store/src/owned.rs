//! 「已经拥有的书」：书架 + 下载成功的记录 + Z-Library 书库。
//!
//! 推荐流用它把已经下载过 / 已经在书架上 / 已经放进书库的书从公开推荐里剔除
//! （对齐 v2.1.1：已下载的书不再推荐）。键用 `taxonomy::core_key(title)`。
//!
//! v3.5 AC1：书库也并进「已拥有」——书库里已有的书不该再被推一遍
//! （「书库」栏目仍然会显示它）。

use rusqlite::Connection;
use std::collections::HashSet;

use crate::StoreResult;

/// 返回所有已拥有书名的归一化键。
pub fn owned_title_keys(conn: &Connection) -> StoreResult<HashSet<String>> {
    let mut out = HashSet::new();
    {
        let mut stmt = conn.prepare("SELECT title FROM bookshelf")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            let key = dailybooks_core::taxonomy::core_key(&row?);
            if !key.is_empty() {
                out.insert(key);
            }
        }
    }
    {
        let mut stmt = conn.prepare("SELECT title FROM downloads WHERE ok = 1")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            let key = dailybooks_core::taxonomy::core_key(&row?);
            if !key.is_empty() {
                out.insert(key);
            }
        }
    }
    {
        // Z-Library 书库（同步落库的那份）
        let mut stmt =
            conn.prepare("SELECT title FROM catalog_books WHERE origin = 'library'")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            let key = dailybooks_core::taxonomy::core_key(&row?);
            if !key.is_empty() {
                out.insert(key);
            }
        }
    }
    Ok(out)
}

/// v3.10 AC5：书库里**明确打过分**的书 → 归一化键 → 0–5 整数星。
///
/// 只收 `rating_set = 1` 的行：从未打过分的不进这份表，推荐侧按「未评分」处理
/// （不加权也不降权）。下载记录里的书没有评分列，不参与。
pub fn user_ratings(conn: &Connection) -> StoreResult<std::collections::HashMap<String, f64>> {
    let mut out = std::collections::HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT title, user_rating FROM bookshelf WHERE rating_set = 1",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
    })?;
    for row in rows {
        let (title, rating) = row?;
        let key = dailybooks_core::taxonomy::core_key(&title);
        if !key.is_empty() {
            out.insert(key, rating);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open;

    #[test]
    fn collects_bookshelf_and_successful_downloads() {
        let dir =
            std::env::temp_dir().join(format!("dailybooks-owned-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{:?}.db", std::thread::current().id()));
        let _ = std::fs::remove_file(&path);
        let conn = open(&path).unwrap();
        conn.execute(
            "INSERT INTO bookshelf(book_key, title, author) VALUES('k1', '三体', '刘慈欣')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO downloads(job_id, title, ok, file, ext, rating, size, error, created_at) \
             VALUES('j1', '凡人修仙传', 1, '', 'epub', 0, 0, '', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO downloads(job_id, title, ok, file, ext, rating, size, error, created_at) \
             VALUES('j1', '失败的书', 0, '', 'epub', 0, 0, 'x', 0)",
            [],
        )
        .unwrap();
        let keys = owned_title_keys(&conn).unwrap();
        assert!(keys.contains(&dailybooks_core::taxonomy::core_key("三体")));
        assert!(keys.contains(&dailybooks_core::taxonomy::core_key("凡人修仙传")));
        assert!(!keys.contains(&dailybooks_core::taxonomy::core_key("失败的书")));
    }

    #[test]
    fn library_books_count_as_owned() {
        // v3.5 AC1：书库里已有的书也算「已拥有」，公开推荐不再推一遍。
        let dir =
            std::env::temp_dir().join(format!("dailybooks-owned-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{:?}-lib.db", std::thread::current().id()));
        let _ = std::fs::remove_file(&path);
        let conn = open(&path).unwrap();
        conn.execute(
            "INSERT INTO catalog_books(title, author, origin) VALUES('神墓', '辰东', 'library')",
            [],
        )
        .unwrap();
        let keys = owned_title_keys(&conn).unwrap();
        assert!(keys.contains(&dailybooks_core::taxonomy::core_key("神墓")));
    }
}

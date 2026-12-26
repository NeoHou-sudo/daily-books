//! 搜索关键词记录（`search_history` 表）。
//!
//! 只在用户打开「记录搜索关键词」时由 `zlib.search` 写入；最多保留 100 条，
//! 超出删最旧的。按关键词去重，重复搜索只更新时间。

use rusqlite::{params, Connection};

use crate::{now_secs, StoreResult};

/// 最多保留多少条。
pub const MAX_SEARCH_HISTORY: i64 = 100;

/// 记一条搜索词（空串忽略；已存在则更新时间）。
pub fn add_search_history(conn: &Connection, keyword: &str) -> StoreResult<()> {
    let keyword = keyword.trim();
    if keyword.is_empty() {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO search_history(keyword, ts) VALUES(?1, ?2) \
         ON CONFLICT(keyword) DO UPDATE SET ts = excluded.ts",
        params![keyword, now_secs()],
    )?;
    // 只留最新的 MAX_SEARCH_HISTORY 条。
    conn.execute(
        "DELETE FROM search_history WHERE keyword NOT IN (\
            SELECT keyword FROM search_history ORDER BY ts DESC LIMIT ?1\
         )",
        params![MAX_SEARCH_HISTORY],
    )?;
    Ok(())
}

/// 最近搜索的词（新的在前）。
pub fn list_search_history(conn: &Connection, limit: usize) -> StoreResult<Vec<String>> {
    let mut stmt = conn.prepare("SELECT keyword FROM search_history ORDER BY ts DESC LIMIT ?1")?;
    let rows = stmt.query_map(params![limit as i64], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 清空搜索记录，返回删除条数。
pub fn clear_search_history(conn: &Connection) -> StoreResult<usize> {
    let n = conn.execute("DELETE FROM search_history", [])?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open;
    use rusqlite::Connection;

    fn memory() -> Connection {
        let dir = std::env::temp_dir().join(format!(
            "dailybooks-search-history-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{:?}.db", std::thread::current().id()));
        let _ = std::fs::remove_file(&path);
        let conn = open(&path).unwrap();
        conn
    }

    #[test]
    fn add_list_dedupe_and_clear() {
        let conn = memory();
        add_search_history(&conn, "三体").unwrap();
        add_search_history(&conn, "  凡人修仙传  ").unwrap();
        add_search_history(&conn, "三体").unwrap();
        add_search_history(&conn, "   ").unwrap();
        let list = list_search_history(&conn, 10).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], "三体");
        assert_eq!(list[1], "凡人修仙传");
        assert_eq!(clear_search_history(&conn).unwrap(), 2);
        assert!(list_search_history(&conn, 10).unwrap().is_empty());
    }

    #[test]
    fn keeps_only_latest_100() {
        let conn = memory();
        for i in 0..(MAX_SEARCH_HISTORY + 5) {
            add_search_history(&conn, &format!("词{i}")).unwrap();
        }
        let list = list_search_history(&conn, 500).unwrap();
        assert_eq!(list.len() as i64, MAX_SEARCH_HISTORY);
        assert_eq!(list[0], format!("词{}", MAX_SEARCH_HISTORY + 4));
        assert!(!list.iter().any(|k| k == "词0"));
    }
}

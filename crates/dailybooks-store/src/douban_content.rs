//! 豆瓣简介 / 短评缓存（`douban_content` 表）。
//!
//! 键是 `taxonomy::core_key(title)`；30 天内不重复联网抓。

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use crate::{now_secs, StoreResult};

/// 缓存有效期（秒）。
pub const DOUBAN_CONTENT_TTL: f64 = 30.0 * 24.0 * 3600.0;

/// 一条缓存内容。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DoubanContent {
    pub title_key: String,
    pub url: String,
    pub summary: String,
    pub reviews: Value,
    /// 豆瓣 10 分制评分（0 表示没有）。
    pub rating: f64,
    /// 评分人数（0 表示没有）。
    pub votes: i64,
    pub fetched_at: f64,
}

impl DoubanContent {
    /// 是否还在有效期内。
    pub fn is_fresh(&self) -> bool {
        self.fetched_at > 0.0 && now_secs() - self.fetched_at < DOUBAN_CONTENT_TTL
    }
}

/// 读缓存；没有返回 `None`。
pub fn get_douban_content(
    conn: &Connection,
    title_key: &str,
) -> StoreResult<Option<DoubanContent>> {
    let row = conn
        .query_row(
            "SELECT title_key, url, summary, reviews, rating, votes, fetched_at FROM douban_content WHERE title_key = ?1",
            params![title_key],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, f64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, f64>(6)?,
                ))
            },
        )
        .optional()?;
    Ok(row.map(
        |(title_key, url, summary, reviews, rating, votes, fetched_at)| DoubanContent {
            title_key,
            url,
            summary,
            reviews: serde_json::from_str(&reviews).unwrap_or_else(|_| Value::Array(Vec::new())),
            rating,
            votes,
            fetched_at,
        },
    ))
}

/// v3.8 AC4：书名 + 作者的缓存键（作者为空时退化为旧的「仅书名」键）。
pub fn content_key(title: &str, author: &str) -> String {
    let base = dailybooks_core::taxonomy::core_key(title);
    if base.is_empty() {
        return String::new();
    }
    let a = dailybooks_core::taxonomy::author_key(author);
    if a.is_empty() {
        base
    } else {
        format!("{base}|{a}")
    }
}

/// 读缓存：按「书名 + 作者」键找（作者为空时就是旧的「仅书名」键）。
///
/// 作者非空时**不**退回旧的「仅书名」键：同名不同作者的书不能互相串内容（v3.8 AC4）。
pub fn get_douban_content_for(
    conn: &Connection,
    title: &str,
    author: &str,
) -> StoreResult<Option<DoubanContent>> {
    let key = content_key(title, author);
    if key.is_empty() {
        return Ok(None);
    }
    get_douban_content(conn, &key)
}

/// 这本书（不管按哪种键）有没有带评分的豆瓣缓存。
pub fn has_douban_rating(conn: &Connection, title: &str) -> StoreResult<bool> {
    let base = dailybooks_core::taxonomy::core_key(title);
    if base.is_empty() {
        return Ok(false);
    }
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM douban_content WHERE (title_key = ?1 OR title_key LIKE ?1 || '|%') AND rating > 0 LIMIT 1",
            params![base],
            |r| r.get(0),
        )
        .optional()?;
    Ok(exists.is_some())
}

/// 写缓存（已存在则覆盖）。
#[allow(clippy::too_many_arguments)]
pub fn save_douban_content(
    conn: &Connection,
    title_key: &str,
    url: &str,
    summary: &str,
    reviews: &Value,
    rating: f64,
    votes: i64,
) -> StoreResult<()> {
    let reviews_text = serde_json::to_string(reviews).unwrap_or_else(|_| "[]".to_string());
    conn.execute(
        "INSERT INTO douban_content(title_key, url, summary, reviews, rating, votes, fetched_at) \
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7) \
         ON CONFLICT(title_key) DO UPDATE SET url = excluded.url, summary = excluded.summary, \
         reviews = excluded.reviews, rating = excluded.rating, votes = excluded.votes, \
         fetched_at = excluded.fetched_at",
        params![title_key, url, summary, reviews_text, rating, votes, now_secs()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open;
    use serde_json::json;

    #[test]
    fn content_key_and_lookup_fall_back_to_title_only() {
        let dir = std::env::temp_dir().join(format!(
            "dailybooks-douban-content-key-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = open(dir.join("t.db")).unwrap();
        let key = content_key("三体", "刘慈欣");
        assert_eq!(key, "三体|刘慈欣");
        // 旧键（只有书名）不会被带作者的读取命中：同名不同作者不能串内容。
        save_douban_content(&conn, "三体", "u", "简介", &json!([]), 9.0, 10).unwrap();
        assert!(get_douban_content_for(&conn, "三体", "刘慈欣").unwrap().is_none());
        assert!(get_douban_content_for(&conn, "三体", "").unwrap().is_some());
        // 新键（书名|作者）按作者区分。
        save_douban_content(&conn, &key, "u", "简介2", &json!([]), 9.1, 11).unwrap();
        assert_eq!(
            get_douban_content_for(&conn, "三体", "刘慈欣").unwrap().unwrap().rating,
            9.1
        );
        assert!(get_douban_content_for(&conn, "三体", "别人").unwrap().is_none());
        // has_douban_rating 两种键都认。
        assert!(has_douban_rating(&conn, "三体").unwrap());
        assert!(!has_douban_rating(&conn, "没有的书").unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_get_and_freshness() {
        let dir = std::env::temp_dir().join(format!(
            "dailybooks-douban-content-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{:?}.db", std::thread::current().id()));
        let _ = std::fs::remove_file(&path);
        let conn = open(&path).unwrap();
        assert!(get_douban_content(&conn, "三体").unwrap().is_none());
        let reviews = json!([{"author": "读者", "rating": 5, "votes": 3, "date": "2024-01-01", "url": "", "text": "好看"}]);
        save_douban_content(
            &conn,
            "三体",
            "https://book.douban.com/subject/2567698/",
            "简介",
            &reviews,
            9.3,
            500_000,
        )
        .unwrap();
        let got = get_douban_content(&conn, "三体").unwrap().unwrap();
        assert_eq!(got.summary, "简介");
        assert_eq!(got.reviews, reviews);
        assert_eq!(got.rating, 9.3);
        assert_eq!(got.votes, 500_000);
        assert!(got.is_fresh());
        // 覆盖写
        save_douban_content(&conn, "三体", "", "新简介", &json!([]), 0.0, 0).unwrap();
        let got = get_douban_content(&conn, "三体").unwrap().unwrap();
        assert_eq!(got.summary, "新简介");
        assert_eq!(got.rating, 0.0);
        assert_eq!(got.votes, 0);
    }
}

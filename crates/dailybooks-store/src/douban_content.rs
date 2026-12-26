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
            "SELECT title_key, url, summary, reviews, fetched_at FROM douban_content WHERE title_key = ?1",
            params![title_key],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, f64>(4)?,
                ))
            },
        )
        .optional()?;
    Ok(row.map(
        |(title_key, url, summary, reviews, fetched_at)| DoubanContent {
            title_key,
            url,
            summary,
            reviews: serde_json::from_str(&reviews).unwrap_or_else(|_| Value::Array(Vec::new())),
            fetched_at,
        },
    ))
}

/// 写缓存（已存在则覆盖）。
pub fn save_douban_content(
    conn: &Connection,
    title_key: &str,
    url: &str,
    summary: &str,
    reviews: &Value,
) -> StoreResult<()> {
    let reviews_text = serde_json::to_string(reviews).unwrap_or_else(|_| "[]".to_string());
    conn.execute(
        "INSERT INTO douban_content(title_key, url, summary, reviews, fetched_at) \
         VALUES(?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(title_key) DO UPDATE SET url = excluded.url, summary = excluded.summary, \
         reviews = excluded.reviews, fetched_at = excluded.fetched_at",
        params![title_key, url, summary, reviews_text, now_secs()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open;
    use serde_json::json;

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
        )
        .unwrap();
        let got = get_douban_content(&conn, "三体").unwrap().unwrap();
        assert_eq!(got.summary, "简介");
        assert_eq!(got.reviews, reviews);
        assert!(got.is_fresh());
        // 覆盖写
        save_douban_content(&conn, "三体", "", "新简介", &json!([])).unwrap();
        assert_eq!(
            get_douban_content(&conn, "三体").unwrap().unwrap().summary,
            "新简介"
        );
    }
}

//! Z-Library 兜底内容缓存（`zlib_content` 表，v3.10 AC2）。
//!
//! 豆瓣没有简介 / 短评的书，用 Z-Library 的书页简介与评论接口兜底。
//! 键与豆瓣同口径：`core_key(title) + '|' + author_key(author)`，
//! 同名不同作者（《茶馆》老舍 vs 王笛）不能互相串内容。

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use crate::{now_secs, StoreResult};

/// 缓存有效期（秒）：30 天。
pub const ZLIB_CONTENT_TTL: f64 = 30.0 * 24.0 * 3600.0;

/// 一条 Z-Library 兜底内容。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ZlibContent {
    pub book_key: String,
    /// Z-Library 的书 id（书页 `data-book_id`）。
    pub book_id: String,
    /// 书页简介（`#bookDescriptionBox`）；缺失时为空串。
    pub description: String,
    /// 评论（`{user, date, text}` 数组，最多 20 条）。
    pub comments: Value,
    pub fetched_at: f64,
}

impl ZlibContent {
    /// 是否还在有效期内。
    pub fn is_fresh(&self) -> bool {
        self.fetched_at > 0.0 && now_secs() - self.fetched_at < ZLIB_CONTENT_TTL
    }
}

/// 读缓存；没有返回 `None`。
pub fn get_zlib_content(conn: &Connection, book_key: &str) -> StoreResult<Option<ZlibContent>> {
    let row = conn
        .query_row(
            "SELECT book_key, book_id, description, comments, fetched_at \
             FROM zlib_content WHERE book_key = ?1",
            params![book_key],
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
        |(book_key, book_id, description, comments, fetched_at)| ZlibContent {
            book_key,
            book_id,
            description,
            comments: serde_json::from_str(&comments)
                .unwrap_or_else(|_| Value::Array(Vec::new())),
            fetched_at,
        },
    ))
}

/// 按「书名 + 作者」读（作者为空时就是仅书名的键）。
pub fn get_zlib_content_for(
    conn: &Connection,
    title: &str,
    author: &str,
) -> StoreResult<Option<ZlibContent>> {
    let key = crate::douban_content::content_key(title, author);
    if key.is_empty() {
        return Ok(None);
    }
    get_zlib_content(conn, &key)
}

/// 写缓存（已存在则覆盖）。
pub fn save_zlib_content(
    conn: &Connection,
    book_key: &str,
    book_id: &str,
    description: &str,
    comments: &Value,
) -> StoreResult<()> {
    let comments_text =
        serde_json::to_string(comments).unwrap_or_else(|_| "[]".to_string());
    conn.execute(
        "INSERT INTO zlib_content(book_key, book_id, description, comments, fetched_at) \
         VALUES(?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(book_key) DO UPDATE SET book_id = excluded.book_id, \
         description = excluded.description, comments = excluded.comments, \
         fetched_at = excluded.fetched_at",
        params![book_key, book_id, description, comments_text, now_secs()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open;

    #[test]
    fn zlib_content_roundtrip_and_key_by_author() {
        let dir = std::env::temp_dir().join(format!(
            "dailybooks-zlib-content-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{:?}.db", std::thread::current().id()));
        let _ = std::fs::remove_file(&path);
        let conn = open(&path).unwrap();

        let comments = serde_json::json!(
            [{"user": "读者", "date": "2024-05-05", "text": "好看"}]
        );
        let key = crate::douban_content::content_key("茶馆", "老舍");
        save_zlib_content(&conn, &key, "5241664", "三幕话剧", &comments).unwrap();

        let got = get_zlib_content_for(&conn, "茶馆", "老舍").unwrap().unwrap();
        assert_eq!(got.book_id, "5241664");
        assert_eq!(got.description, "三幕话剧");
        assert_eq!(got.comments, comments);
        assert!(got.is_fresh());

        // 同名不同作者不能串：王笛的《茶馆》拿不到老舍的缓存。
        assert!(get_zlib_content_for(&conn, "茶馆", "王笛").unwrap().is_none());

        // 覆盖写。
        save_zlib_content(&conn, &key, "5241664", "", &serde_json::json!([]))
            .unwrap();
        let got = get_zlib_content_for(&conn, "茶馆", "老舍").unwrap().unwrap();
        assert_eq!(got.description, "");
        assert!(got.comments.as_array().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

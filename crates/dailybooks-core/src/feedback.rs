//! 用户口味反馈：喜欢 / 不感兴趣。
//!
//! 对应 Python `backend/app/services/feedback.py`：
//! - `dislike`：这本书永远不再出现，并给它所属 family 降权
//! - `like`：给它所属 family 加权，同作者的书也会被优先
//! - family 偏置是乘数，范围 [0.5, 1.8]，不会因为几条反馈就把某个方向彻底打死

use crate::model::FeedbackRow;
use crate::taxonomy::core_key;
use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

/// 合法反馈值（与 Python `VALID_VERDICTS` 一致）。
pub const VALID_VERDICTS: &[&str] = &["like", "dislike"];
/// family 偏置下界。
pub const BIAS_MIN: f64 = 0.5;
/// family 偏置上界。
pub const BIAS_MAX: f64 = 1.8;

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn row_from_sql(row: &rusqlite::Row<'_>) -> rusqlite::Result<FeedbackRow> {
    Ok(FeedbackRow {
        title_key: row.get(0)?,
        title: row.get(1)?,
        verdict: row.get(2)?,
        family: row.get(3)?,
        created_at: row.get(4)?,
    })
}

/// 记录/更新一条反馈（同一本书只保留一条）。
///
/// `verdict` 只能是 `like` / `dislike`；`title_key` 为空时用 `core_key(title)`。
/// 同一 `title_key` 重复提交时覆盖 `verdict` / `family` / `created_at`（保留首次标题），
/// 与 Python UPSERT 行为一致。返回实际落库后的那一行。
pub fn set_feedback(
    conn: &Connection,
    title: &str,
    verdict: &str,
    family: &str,
    title_key: &str,
) -> Result<FeedbackRow, String> {
    if !VALID_VERDICTS.contains(&verdict) {
        return Err(format!(
            "verdict 只能是 like 或 dislike（收到 {verdict:?}）"
        ));
    }
    let key = if title_key.is_empty() {
        core_key(title)
    } else {
        title_key.to_string()
    };
    if key.is_empty() {
        return Err("书名不能为空".to_string());
    }
    let created_at = now_secs();
    conn.execute(
        "INSERT INTO feedback(title_key, title, verdict, family, created_at) \
         VALUES(?1, ?2, ?3, ?4, ?5) ON CONFLICT(title_key) DO UPDATE SET \
         verdict = excluded.verdict, family = excluded.family, \
         created_at = excluded.created_at",
        params![key, title, verdict, family, created_at],
    )
    .map_err(|e| format!("写入反馈失败：{e}"))?;

    // 回读实际落库的内容（冲突覆盖时 title 保留旧值、created_at 是本次写入的值）。
    conn.query_row(
        "SELECT title_key, title, verdict, family, created_at \
         FROM feedback WHERE title_key = ?1",
        [&key],
        row_from_sql,
    )
    .map_err(|e| format!("读取反馈失败：{e}"))
}

/// 删除一条反馈；不存在时也返回 Ok。
pub fn remove_feedback(conn: &Connection, title_key: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM feedback WHERE title_key = ?1", [title_key])?;
    Ok(())
}

/// 全部反馈，按 `created_at` 降序。
pub fn list_feedback(conn: &Connection) -> rusqlite::Result<Vec<FeedbackRow>> {
    let mut stmt = conn.prepare(
        "SELECT title_key, title, verdict, family, created_at \
         FROM feedback ORDER BY created_at DESC",
    )?;
    let rows = stmt.query_map([], row_from_sql)?;
    rows.collect()
}

/// 永远不该再被推荐的书（点过 `dislike` 的 `title_key` 集合）。
pub fn disliked_keys(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT title_key FROM feedback WHERE verdict = 'dislike'")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// 按反馈计算每个 family 的权重乘数。
///
/// 每多一条 like 乘 1.15，每多一条 dislike 乘 0.8，最后夹在 [0.5, 1.8]。
/// 没有任何反馈（或 family 为空）的 family 不出现在结果里。
pub fn family_bias(conn: &Connection) -> rusqlite::Result<HashMap<String, f64>> {
    let mut stmt = conn.prepare(
        "SELECT family, verdict, COUNT(*) AS n FROM feedback \
         WHERE family != '' GROUP BY family, verdict",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    let mut bias: HashMap<String, f64> = HashMap::new();
    for row in rows {
        let (family, verdict, n) = row?;
        let factor = if verdict == "like" {
            1.15_f64.powf(n as f64)
        } else {
            0.8_f64.powf(n as f64)
        };
        *bias.entry(family).or_insert(1.0) *= factor;
    }
    Ok(bias
        .into_iter()
        .map(|(family, value)| (family, value.clamp(BIAS_MIN, BIAS_MAX)))
        .collect())
}

/// 点过喜欢的书的作者集合（按 `feedback.title` 关联 `catalog_books.title`）。
pub fn liked_authors(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT c.author FROM feedback f \
         JOIN catalog_books c ON c.title = f.title \
         WHERE f.verdict = 'like' AND f.title != '' AND c.author != ''",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// 各 family 的反馈条数（只统计 `family` 非空的记录，like + dislike 合计）。
pub fn family_counts(conn: &Connection) -> rusqlite::Result<HashMap<String, i64>> {
    let mut stmt = conn.prepare(
        "SELECT family, COUNT(*) FROM feedback WHERE family != '' GROUP BY family",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema;
    use rusqlite::Connection;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        conn
    }

    #[test]
    fn record_like_and_dislike() {
        let conn = db();
        let like = set_feedback(&conn, "三体", "like", "scifi", "").unwrap();
        assert_eq!(like.verdict, "like");
        assert_eq!(like.family, "scifi");
        assert_eq!(like.title_key, core_key("三体"));
        let dislike = set_feedback(&conn, "红楼梦", "dislike", "literature", "").unwrap();
        assert_eq!(dislike.title_key, core_key("红楼梦"));

        let items = list_feedback(&conn).unwrap();
        assert_eq!(items.len(), 2);
        let verdicts: HashSet<String> = items.iter().map(|i| i.verdict.clone()).collect();
        assert!(verdicts.contains("like"));
        assert!(verdicts.contains("dislike"));
    }

    #[test]
    fn same_book_updates_not_duplicates() {
        let conn = db();
        set_feedback(&conn, "三体", "like", "scifi", "").unwrap();
        let updated = set_feedback(&conn, "三体", "dislike", "literature", "").unwrap();
        let items = list_feedback(&conn).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].verdict, "dislike");
        assert_eq!(items[0].family, "literature");
        assert_eq!(updated.verdict, "dislike");
        assert_eq!(updated.family, "literature");
    }

    #[test]
    fn editions_share_one_feedback_key() {
        let conn = db();
        set_feedback(&conn, "斗破苍穹", "like", "", "").unwrap();
        set_feedback(&conn, "斗破苍穹（典藏版）", "dislike", "", "").unwrap();
        let items = list_feedback(&conn).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].verdict, "dislike");
        // 与 Python 一致：冲突覆盖不改 title。
        assert_eq!(items[0].title, "斗破苍穹");
    }

    #[test]
    fn explicit_title_key_takes_precedence() {
        let conn = db();
        let row = set_feedback(&conn, "任意标题", "like", "scifi", "custom-key").unwrap();
        assert_eq!(row.title_key, "custom-key");
        assert_eq!(row.title, "任意标题");
        let rows = list_feedback(&conn).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title_key, "custom-key");
    }

    #[test]
    fn empty_key_is_rejected() {
        let conn = db();
        let err = set_feedback(&conn, "", "like", "", "").unwrap_err();
        assert!(err.contains("书名不能为空"));
        assert!(list_feedback(&conn).unwrap().is_empty());
    }

    #[test]
    fn invalid_verdict_is_rejected() {
        let conn = db();
        let err = set_feedback(&conn, "x", "maybe", "", "").unwrap_err();
        assert!(err.contains("verdict"));
        // 拒绝时不能留下脏数据。
        assert!(list_feedback(&conn).unwrap().is_empty());
    }

    #[test]
    fn dislike_keys_are_collected() {
        let conn = db();
        set_feedback(&conn, "红楼梦", "dislike", "literature", "").unwrap();
        set_feedback(&conn, "三体", "like", "scifi", "").unwrap();
        let disliked = disliked_keys(&conn).unwrap();
        assert_eq!(disliked.len(), 1);
        assert!(disliked.contains(&core_key("红楼梦")));
        assert!(!disliked.contains(&core_key("三体")));
    }

    #[test]
    fn delete_feedback() {
        let conn = db();
        let row = set_feedback(&conn, "三体", "like", "", "").unwrap();
        remove_feedback(&conn, &row.title_key).unwrap();
        assert!(list_feedback(&conn).unwrap().is_empty());
        // 删不存在的 key 不报错。
        remove_feedback(&conn, "not-exist").unwrap();
    }

    #[test]
    fn list_ordered_by_created_at_desc() {
        let conn = db();
        // 直接控制时间戳，避免快速写入导致同值。
        conn.execute(
            "INSERT INTO feedback(title_key, title, verdict, family, created_at) VALUES(?,?,?,?,?)",
            params!["a", "书A", "like", "", 100.0],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO feedback(title_key, title, verdict, family, created_at) VALUES(?,?,?,?,?)",
            params!["b", "书B", "like", "", 300.0],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO feedback(title_key, title, verdict, family, created_at) VALUES(?,?,?,?,?)",
            params!["c", "书C", "dislike", "", 200.0],
        )
        .unwrap();
        let items = list_feedback(&conn).unwrap();
        let keys: Vec<&str> = items.iter().map(|i| i.title_key.as_str()).collect();
        assert_eq!(keys, vec!["b", "c", "a"]);
    }

    #[test]
    fn family_bias_direction() {
        let conn = db();
        for i in 0..3 {
            set_feedback(&conn, &format!("文学书{i}"), "dislike", "literature", "").unwrap();
        }
        let bias = family_bias(&conn).unwrap();
        assert!(bias["literature"] < 1.0);
        assert!((bias["literature"] - 0.8_f64.powi(3)).abs() < 1e-12);
    }

    #[test]
    fn family_bias_likes_and_missing_families() {
        let conn = db();
        set_feedback(&conn, "书A", "like", "scifi", "").unwrap();
        set_feedback(&conn, "书B", "like", "scifi", "").unwrap();
        // 无 family 的反馈不产生 family_bias 项。
        set_feedback(&conn, "书C", "like", "", "").unwrap();
        let bias = family_bias(&conn).unwrap();
        assert_eq!(bias.len(), 1);
        assert!((bias["scifi"] - 1.15_f64.powi(2)).abs() < 1e-12);
        assert!(!bias.contains_key(""));
    }

    #[test]
    fn family_bias_mixed_and_clamped() {
        let conn = db();
        // 30 条 dislike -> 0.8^30 极小，应被夹到下界 0.5。
        for i in 0..30 {
            set_feedback(&conn, &format!("书{i}"), "dislike", "literature", "").unwrap();
        }
        // 20 条 like -> 1.15^20 很大，应被夹到上界 1.8。
        for i in 0..20 {
            set_feedback(&conn, &format!("好{i}"), "like", "scifi", "").unwrap();
        }
        // 混合：5 like + 1 dislike = 1.15^5 * 0.8
        for i in 0..5 {
            set_feedback(&conn, &format!("历史好{i}"), "like", "history", "").unwrap();
        }
        set_feedback(&conn, "历史坏", "dislike", "history", "").unwrap();

        let bias = family_bias(&conn).unwrap();
        assert_eq!(bias["literature"], BIAS_MIN);
        assert_eq!(bias["scifi"], BIAS_MAX);
        let expected = 1.15_f64.powf(5.0) * 0.8;
        assert!((bias["history"] - expected).abs() < 1e-12);
    }

    #[test]
    fn family_bias_empty_when_no_feedback() {
        let conn = db();
        assert!(family_bias(&conn).unwrap().is_empty());
    }

    #[test]
    fn liked_authors_joins_catalog_books() {
        let conn = db();
        conn.execute(
            "INSERT INTO catalog_books(title, author) VALUES(?1, ?2)",
            params!["三体", "刘慈欣"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO catalog_books(title, author) VALUES(?1, ?2)",
            params!["三体", "刘慈欣"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO catalog_books(title, author) VALUES(?1, ?2)",
            params!["红楼梦", "曹雪芹"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO catalog_books(title, author) VALUES(?1, ?2)",
            params!["无名书", ""],
        )
        .unwrap();

        set_feedback(&conn, "三体", "like", "scifi", "").unwrap();
        set_feedback(&conn, "红楼梦", "dislike", "literature", "").unwrap();
        set_feedback(&conn, "无名书", "like", "other", "").unwrap();
        set_feedback(&conn, "不在目录里的书", "like", "other", "").unwrap();

        let authors = liked_authors(&conn).unwrap();
        assert_eq!(authors.len(), 1);
        assert!(authors.contains("刘慈欣"));
        assert!(!authors.contains("曹雪芹"));
        assert!(!authors.contains(""));
    }

    #[test]
    fn liked_authors_empty_when_no_likes() {
        let conn = db();
        conn.execute(
            "INSERT INTO catalog_books(title, author) VALUES(?1, ?2)",
            params!["红楼梦", "曹雪芹"],
        )
        .unwrap();
        set_feedback(&conn, "红楼梦", "dislike", "literature", "").unwrap();
        assert!(liked_authors(&conn).unwrap().is_empty());
    }

    #[test]
    fn family_counts_groups_nonempty_families() {
        let conn = db();
        set_feedback(&conn, "书1", "like", "scifi", "").unwrap();
        set_feedback(&conn, "书2", "dislike", "scifi", "").unwrap();
        set_feedback(&conn, "书3", "like", "history", "").unwrap();
        set_feedback(&conn, "书4", "like", "", "").unwrap();

        let counts = family_counts(&conn).unwrap();
        assert_eq!(counts.len(), 2);
        assert_eq!(counts["scifi"], 2);
        assert_eq!(counts["history"], 1);
        assert!(!counts.contains_key(""));
    }
}

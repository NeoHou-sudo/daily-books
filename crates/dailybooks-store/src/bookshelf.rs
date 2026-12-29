//! 书架、阅读进度、阅读会话与统计（阶段 C.5）。

use chrono::{Duration as ChronoDuration, Local, TimeZone};
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::HashSet;

use crate::{now_secs, with_savepoint, StoreError, StoreResult};

/// 默认分组名。
pub const DEFAULT_GROUP: &str = "默认";
/// 合法阅读状态（与 schema 注释一致）。
pub const VALID_STATUSES: &[&str] = &["want", "reading", "finished", "dropped"];
/// 进度达到这个比例自动标为「读完」。
pub const AUTO_FINISH_PERCENT: f64 = 0.995;

/// 书架里没查到价格的书，算「已节约金额」时按这个价计（v3.8 AC6）。
pub const DEFAULT_BOOK_PRICE: f64 = 30.0;

const BOOK_COLUMNS: &str = "b.id, b.book_key, b.title, b.author, b.cover, b.category, b.family, \
     b.format, b.file_path, b.source_id, b.source_url, b.group_name, b.status, b.starred, \
     b.rating, b.user_rating, b.rating_set, b.tags, b.total_chapters, \
     b.current_chapter, b.progress, b.added_at, b.updated_at, b.finished_at, \
     b.word_count, b.price, b.price_source";

fn default_deserialize_bool<'de, D>(d: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    let v = Value::deserialize(d)?;
    match &v {
        Value::Null => Ok(false),
        other => crate::json_bool(other)
            .ok_or_else(|| serde::de::Error::custom("需要布尔值（true/false 或 1/0）")),
    }
}

fn default_deserialize_opt_bool<'de, D>(d: D) -> Result<Option<bool>, D::Error>
where
    D: Deserializer<'de>,
{
    let v = Value::deserialize(d)?;
    Ok(crate::json_bool(&v))
}

fn validate_status(status: &str) -> StoreResult<String> {
    let s = status.trim();
    if s.is_empty() {
        return Err(StoreError::Invalid(
            "阅读状态不能为空（允许 want/reading/finished/dropped）".to_string(),
        ));
    }
    if !VALID_STATUSES.contains(&s) {
        return Err(StoreError::Invalid(format!(
            "无效的阅读状态：{status}（允许 want/reading/finished/dropped）"
        )));
    }
    Ok(s.to_string())
}

/// 把 tags 入参规范化成 JSON 数组字符串。
///
/// 接受：`null`、字符串数组、数字/布尔数组、JSON 数组字符串、普通单标签字符串。
/// 空值统一成 `"[]"`。
pub fn normalize_tags(value: &Value) -> StoreResult<String> {
    fn clean_array(items: &[Value]) -> Vec<String> {
        items
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        None
                    } else {
                        Some(t.to_string())
                    }
                }
                Value::Number(n) => Some(n.to_string()),
                Value::Bool(b) => Some(b.to_string()),
                _ => None,
            })
            .collect()
    }

    let items = match value {
        Value::Null => Vec::new(),
        Value::Array(arr) => clean_array(arr),
        Value::String(s) => {
            let text = s.trim();
            if text.is_empty() {
                Vec::new()
            } else {
                match serde_json::from_str::<Value>(text) {
                    Ok(Value::Array(arr)) => clean_array(&arr),
                    Ok(Value::String(inner)) => clean_array(&[Value::String(inner)]),
                    _ => clean_array(&[Value::String(text.to_string())]),
                }
            }
        }
        _ => {
            return Err(StoreError::Invalid(
                "tags 只能是数组或 JSON 数组字符串".to_string(),
            ))
        }
    };
    Ok(serde_json::to_string(&items)?)
}

/// 书架条目，字段与 `bookshelf` 表列一一对应；`tags` 是 JSON 数组字符串。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BookshelfEntry {
    pub id: i64,
    pub book_key: String,
    pub title: String,
    pub author: String,
    pub cover: String,
    pub category: String,
    pub family: String,
    pub format: String,
    pub file_path: String,
    pub source_id: String,
    pub source_url: String,
    pub group_name: String,
    pub status: String,
    pub starred: bool,
    pub rating: f64,
    /// v3.10 AC5：用户自评分（0–5 星）。只有 [`rating_set`] 为真时才有意义。
    pub user_rating: f64,
    /// v3.10 AC5：是否明确打过分。
    ///
    /// 这是关键开关：`false` = 从未打过；`true` 且 `user_rating == 0` = 明确的「我打了零分」。
    /// 两者必须区分，否则推荐无法把「讨厌」和「还没看」分开。
    pub rating_set: bool,
    pub tags: String,
    pub total_chapters: i64,
    pub current_chapter: i64,
    pub progress: f64,
    pub added_at: f64,
    pub updated_at: f64,
    pub finished_at: f64,
    /// 全书字数（TXT / EPUB 统计；PDF 记 0）。
    pub word_count: i64,
    /// 书价（元）；0 表示取不到。
    pub price: f64,
    /// 书价来源：`douban` / `dangdang` / 空。
    pub price_source: String,
}

/// 加入书架的入参。`book_key` 为空时用 `title` 兜底；`group_name`/`status` 为空用默认值。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewBookshelfBook {
    #[serde(default, alias = "key")]
    pub book_key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub cover: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub source_id: String,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub group_name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default, deserialize_with = "default_deserialize_bool")]
    pub starred: bool,
    #[serde(default)]
    pub rating: f64,
    #[serde(default)]
    pub tags: Value,
    #[serde(default)]
    pub total_chapters: i64,
    #[serde(default)]
    pub word_count: i64,
    #[serde(default)]
    pub price: f64,
    /// 书价来源：`douban` / `dangdang` / 空；只在 `price > 0` 时保存。
    #[serde(default)]
    pub price_source: String,
}

/// 书架查询过滤 / 排序条件。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BookshelfFilter {
    #[serde(default, alias = "group_name")]
    pub group: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default, deserialize_with = "default_deserialize_opt_bool")]
    pub starred: Option<bool>,
    #[serde(default)]
    pub q: Option<String>,
    /// updated | added | title | author | progress | last_read
    #[serde(default)]
    pub sort: Option<String>,
    /// asc | desc
    #[serde(default)]
    pub order: Option<String>,
}

/// 书架条目部分更新；字段为 `None` 表示不改。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BookshelfPatch {
    #[serde(default, alias = "group")]
    pub group_name: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default, deserialize_with = "default_deserialize_opt_bool")]
    pub starred: Option<bool>,
    #[serde(default)]
    pub rating: Option<f64>,
    /// v3.10 AC5：用户自评分（0–5 整数星）。`None` = 不改。
    #[serde(default)]
    pub user_rating: Option<f64>,
    /// v3.10 AC5：是否已明确打过分（`true` 且 `user_rating == 0` = 明确的零分）。
    #[serde(default, deserialize_with = "default_deserialize_opt_bool")]
    pub rating_set: Option<bool>,
    #[serde(default)]
    pub tags: Option<Value>,
    #[serde(default)]
    pub total_chapters: Option<i64>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    /// 换源：新的书源 id（`bookshelf.update` 用）。
    #[serde(default)]
    pub source_id: Option<String>,
    /// 换源：新书源里的书页地址。
    #[serde(default)]
    pub source_url: Option<String>,
}

/// 某个分组里的书数量。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GroupCount {
    pub name: String,
    pub count: i64,
}

/// 书架统计（与 API `bookshelf.stats` 对齐）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct BookshelfStats {
    pub total: i64,
    pub want: i64,
    pub reading: i64,
    pub finished: i64,
    pub dropped: i64,
    pub total_seconds: i64,
    pub today_seconds: i64,
}

/// 细粒度阅读进度（`reading_progress` 行）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Progress {
    pub book_id: i64,
    pub chapter_index: i64,
    pub chapter_title: String,
    pub page_index: i64,
    pub total_pages: i64,
    pub percent: f64,
    pub locator: String,
    pub updated_at: f64,
}

/// 保存进度的入参；字段为 `None` 表示沿用原值（新建时用 0 / 空串）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProgressInput {
    #[serde(default)]
    pub chapter_index: Option<i64>,
    #[serde(default)]
    pub chapter_title: Option<String>,
    #[serde(default)]
    pub page_index: Option<i64>,
    #[serde(default)]
    pub total_pages: Option<i64>,
    #[serde(default)]
    pub percent: Option<f64>,
    #[serde(default)]
    pub locator: Option<String>,
}

/// 阅读统计（`reading_stats` 返回）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ReadingStats {
    pub total_seconds: i64,
    pub today_seconds: i64,
    pub finished_books: i64,
    /// 连续阅读天数（按本地日期；今天或昨天有记录才算连续）。
    pub streak_days: i64,
}

fn map_book(row: &rusqlite::Row<'_>) -> rusqlite::Result<BookshelfEntry> {
    Ok(BookshelfEntry {
        id: row.get(0)?,
        book_key: row.get(1)?,
        title: row.get(2)?,
        author: row.get(3)?,
        cover: row.get(4)?,
        category: row.get(5)?,
        family: row.get(6)?,
        format: row.get(7)?,
        file_path: row.get(8)?,
        source_id: row.get(9)?,
        source_url: row.get(10)?,
        group_name: row.get(11)?,
        status: row.get(12)?,
        starred: row.get::<_, i64>(13)? != 0,
        rating: row.get(14)?,
        user_rating: row.get(15)?,
        rating_set: row.get::<_, i64>(16)? != 0,
        tags: row.get(17)?,
        total_chapters: row.get(18)?,
        current_chapter: row.get(19)?,
        progress: row.get(20)?,
        added_at: row.get(21)?,
        updated_at: row.get(22)?,
        finished_at: row.get(23)?,
        word_count: row.get(24)?,
        price: row.get(25)?,
        price_source: row.get(26)?,
    })
}

fn pick_str(new_value: &str, old_value: &str) -> String {
    let trimmed = new_value.trim();
    if trimmed.is_empty() {
        old_value.to_string()
    } else {
        trimmed.to_string()
    }
}

/// 写入全书字数（只补 0 的老书，已有字数不覆盖）。
pub fn set_word_count(conn: &Connection, book_id: i64, word_count: i64) -> StoreResult<()> {
    conn.execute(
        "UPDATE bookshelf SET word_count = ?1 WHERE id = ?2 AND word_count <= 0",
        params![word_count.max(0), book_id],
    )?;
    Ok(())
}

/// v3.10 AC5：给用户自评分写库。
///
/// `rating` 是 0–5 的整数星；`clear` 为真时把状态回到「从未打过」
/// （`rating_set = 0`），而不是把 0 当成一个真实评分 —— 这样才能区分
/// 「明确的零分」和「没打过」。
pub fn set_user_rating(
    conn: &Connection,
    book_id: i64,
    rating: f64,
    clear: bool,
) -> StoreResult<()> {
    let now = crate::now_secs();
    let (user_rating, rating_set) = if clear {
        (0.0, 0)
    } else {
        (rating, 1)
    };
    let changed: usize = conn.execute(
        "UPDATE bookshelf SET user_rating = ?1, rating_set = ?2, updated_at = ?3 WHERE id = ?4",
        params![user_rating, rating_set, now, book_id],
    )?;
    if changed == 0 {
        return Err(StoreError::NotFound(format!("书架里没有 id={book_id} 的书")));
    }
    Ok(())
}

/// v3.10 AC5：按 `book_key` 给用户自评分写库（书架页 / 详情页只有 key 时用）。
pub fn set_user_rating_by_key(
    conn: &Connection,
    book_key: &str,
    rating: f64,
    clear: bool,
) -> StoreResult<()> {
    let id: i64 = conn
        .query_row(
            "SELECT id FROM bookshelf WHERE book_key = ?1",
            params![book_key],
            |r| r.get(0),
        )
        .map_err(|_| StoreError::NotFound(format!("书架里没有《{book_key}》")))?;
    set_user_rating(conn, id, rating, clear)
}

/// 按 `book_key` 把书加入书架（已存在则合并元数据，不重置分组/状态/进度）。
///
/// 默认：`group_name="默认"`、`status="want"`、`tags="[]"`；`added_at`/`updated_at`
/// 用当前 Unix 秒；同时创建一条空的 `reading_progress` 行。
pub fn add_book(conn: &Connection, input: &NewBookshelfBook) -> StoreResult<BookshelfEntry> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err(StoreError::Invalid("书名不能为空".to_string()));
    }
    let book_key = {
        let key = input.book_key.trim();
        if key.is_empty() {
            title.to_string()
        } else {
            key.to_string()
        }
    };
    let group_input = input.group_name.trim();
    let status_input = input.status.trim();
    let status = if status_input.is_empty() {
        "want".to_string()
    } else {
        validate_status(status_input)?
    };
    let tags = normalize_tags(&input.tags)?;
    let now = now_secs();
    let word_count = input.word_count.max(0);
    // 书价只在正数时落库，来源同步保存；取不到价格的按 0 / 空处理。
    let (price, price_source) = if input.price.is_finite() && input.price > 0.0 {
        let source = input.price_source.trim().to_string();
        (input.price, source)
    } else {
        (0.0, String::new())
    };

    with_savepoint(conn, |conn| {
        let existing_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM bookshelf WHERE book_key = ?1",
                [&book_key],
                |r| r.get(0),
            )
            .optional()?;
        let id = match existing_id {
            None => {
                let group = if group_input.is_empty() {
                    DEFAULT_GROUP
                } else {
                    group_input
                };
                let finished_at = if status == "finished" { now } else { 0.0 };
                conn.execute(
                    "INSERT INTO bookshelf(book_key, title, author, cover, category, family, \
                     format, file_path, source_id, source_url, group_name, status, starred, \
                     rating, tags, total_chapters, added_at, updated_at, finished_at, \
                     word_count, price, price_source) \
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, \
                     ?17, ?18, ?19, ?20, ?21, ?22)",
                    params![
                        book_key,
                        title,
                        input.author.trim(),
                        input.cover.trim(),
                        input.category.trim(),
                        input.family.trim(),
                        input.format.trim(),
                        input.file_path.trim(),
                        input.source_id.trim(),
                        input.source_url.trim(),
                        group,
                        status,
                        if input.starred { 1 } else { 0 },
                        input.rating,
                        tags,
                        input.total_chapters.max(0),
                        now,
                        now,
                        finished_at,
                        word_count,
                        price,
                        price_source,
                    ],
                )?;
                conn.last_insert_rowid()
            }
            Some(id) => {
                let old = get_book(conn, id)?
                    .ok_or_else(|| StoreError::NotFound(format!("书架条目不存在（id={id}）")))?;
                let merged_group = if group_input.is_empty() {
                    old.group_name.clone()
                } else {
                    group_input.to_string()
                };
                let merged_status = if status_input.is_empty() {
                    old.status.clone()
                } else {
                    status.clone()
                };
                let merged_starred = if input.starred { true } else { old.starred };
                let merged_rating = if input.rating > 0.0 {
                    input.rating
                } else {
                    old.rating
                };
                let merged_tags = if tags == "[]" {
                    old.tags.clone()
                } else {
                    tags
                };
                let merged_chapters = if input.total_chapters > 0 {
                    input.total_chapters
                } else {
                    old.total_chapters
                };
                let merged_finished_at = if merged_status == "finished" {
                    if old.status == "finished" && old.finished_at > 0.0 {
                        old.finished_at
                    } else {
                        now
                    }
                } else {
                    0.0
                };
                // 重读时补字数 / 书价：传了正数才覆盖，否则沿用旧值（取不到不猜）。
                let merged_word_count = if word_count > 0 { word_count } else { old.word_count };
                let merged_price = if price > 0.0 { price } else { old.price };
                let merged_price_source = if price > 0.0 {
                    price_source.clone()
                } else {
                    old.price_source.clone()
                };
                conn.execute(
                    "UPDATE bookshelf SET title = ?1, author = ?2, cover = ?3, category = ?4, \
                     family = ?5, format = ?6, file_path = ?7, source_id = ?8, source_url = ?9, \
                     group_name = ?10, status = ?11, starred = ?12, rating = ?13, tags = ?14, \
                     total_chapters = ?15, updated_at = ?16, finished_at = ?17, \
                     word_count = ?18, price = ?19, price_source = ?20 WHERE id = ?21",
                    params![
                        pick_str(title, &old.title),
                        pick_str(&input.author, &old.author),
                        pick_str(&input.cover, &old.cover),
                        pick_str(&input.category, &old.category),
                        pick_str(&input.family, &old.family),
                        pick_str(&input.format, &old.format),
                        pick_str(&input.file_path, &old.file_path),
                        pick_str(&input.source_id, &old.source_id),
                        pick_str(&input.source_url, &old.source_url),
                        merged_group,
                        merged_status,
                        if merged_starred { 1 } else { 0 },
                        merged_rating,
                        merged_tags,
                        merged_chapters,
                        now,
                        merged_finished_at,
                        merged_word_count,
                        merged_price,
                        merged_price_source,
                        id,
                    ],
                )?;
                id
            }
        };
        // 同时创建空的进度行（已有则不动）。
        conn.execute(
            "INSERT OR IGNORE INTO reading_progress(book_id) VALUES(?1)",
            [id],
        )?;
        get_book(conn, id)?.ok_or_else(|| StoreError::NotFound("书架条目写入后读不到".to_string()))
    })
}

fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// 按条件列出书架。
///
/// - `group` / `status` 为空（status 还可为 `all`）表示不过滤；
/// - `starred=true/false` 精确过滤星标；
/// - `q` 同时匹配标题与作者；
/// - `sort`: updated（默认）| added | title | author | progress | last_read；
/// - `order`: desc（默认）| asc。
pub fn list_bookshelf(
    conn: &Connection,
    filter: &BookshelfFilter,
) -> StoreResult<Vec<BookshelfEntry>> {
    let mut sql = format!(
        "SELECT {BOOK_COLUMNS} FROM bookshelf b \
         LEFT JOIN reading_progress rp ON rp.book_id = b.id"
    );
    let mut clauses: Vec<String> = Vec::new();
    let mut values: Vec<SqlValue> = Vec::new();

    if let Some(group) = filter.group.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("b.group_name = ?".to_string());
        values.push(SqlValue::Text(group.to_string()));
    }
    if let Some(status) = filter.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !status.eq_ignore_ascii_case("all") {
            clauses.push("b.status = ?".to_string());
            values.push(SqlValue::Text(status.to_string()));
        }
    }
    if let Some(starred) = filter.starred {
        clauses.push("b.starred = ?".to_string());
        values.push(SqlValue::Integer(if starred { 1 } else { 0 }));
    }
    if let Some(q) = filter.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let pattern = format!("%{}%", escape_like(q));
        clauses.push("(b.title LIKE ? ESCAPE '\\' OR b.author LIKE ? ESCAPE '\\')".to_string());
        values.push(SqlValue::Text(pattern.clone()));
        values.push(SqlValue::Text(pattern));
    }
    if !clauses.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&clauses.join(" AND "));
    }

    let sort_expr = match filter
        .sort
        .as_deref()
        .unwrap_or("updated")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "added" => "b.added_at",
        "title" => "b.title COLLATE NOCASE",
        "author" => "b.author COLLATE NOCASE",
        "progress" => "b.progress",
        "last_read" => "COALESCE(rp.updated_at, 0)",
        _ => "b.updated_at",
    };
    let order = match filter.order.as_deref().unwrap_or("desc").trim().to_ascii_lowercase().as_str() {
        "asc" => "ASC",
        _ => "DESC",
    };
    sql.push_str(&format!(" ORDER BY {sort_expr} {order}, b.id DESC"));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values.iter()), map_book)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 分组名 + 数量；「默认」分组排最前，其余按名称排序。
pub fn groups(conn: &Connection) -> StoreResult<Vec<GroupCount>> {
    let mut stmt = conn.prepare(
        "SELECT group_name, COUNT(*) AS n FROM bookshelf \
         GROUP BY group_name \
         ORDER BY CASE WHEN group_name = ?1 THEN 0 ELSE 1 END, group_name",
    )?;
    let rows = stmt.query_map([DEFAULT_GROUP], |row| {
        Ok(GroupCount {
            name: row.get(0)?,
            count: row.get(1)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 单本书架条目。
pub fn get_book(conn: &Connection, id: i64) -> StoreResult<Option<BookshelfEntry>> {
    let sql = format!("SELECT {BOOK_COLUMNS} FROM bookshelf b WHERE b.id = ?1");
    Ok(conn.query_row(&sql, [id], map_book).optional()?)
}

/// 按 `book_key` 查书架条目。
pub fn get_by_key(conn: &Connection, book_key: &str) -> StoreResult<Option<BookshelfEntry>> {
    let sql = format!("SELECT {BOOK_COLUMNS} FROM bookshelf b WHERE b.book_key = ?1");
    Ok(conn.query_row(&sql, [book_key], map_book).optional()?)
}

/// 部分更新书架条目；`status` 变为 `finished` 时写 `finished_at`，
/// 离开 `finished` 时清空 `finished_at`。返回更新后的完整条目。
pub fn update_book(
    conn: &Connection,
    id: i64,
    patch: &BookshelfPatch,
) -> StoreResult<BookshelfEntry> {
    let old = get_book(conn, id)?
        .ok_or_else(|| StoreError::NotFound(format!("书架条目不存在（id={id}）")))?;

    let any_field = patch.group_name.is_some()
        || patch.status.is_some()
        || patch.starred.is_some()
        || patch.rating.is_some()
        || patch.user_rating.is_some()
        || patch.rating_set.is_some()
        || patch.tags.is_some()
        || patch.total_chapters.is_some()
        || patch.title.is_some()
        || patch.author.is_some()
        || patch.cover.is_some()
        || patch.file_path.is_some()
        || patch.format.is_some()
        || patch.source_id.is_some()
        || patch.source_url.is_some();
    if !any_field {
        return Ok(old);
    }

    let new_title = match patch.title.as_deref() {
        Some(t) => {
            let t = t.trim();
            if t.is_empty() {
                return Err(StoreError::Invalid("书名不能为空".to_string()));
            }
            t.to_string()
        }
        None => old.title.clone(),
    };
    let new_group = match patch.group_name.as_deref() {
        Some(g) => {
            let g = g.trim();
            if g.is_empty() {
                DEFAULT_GROUP.to_string()
            } else {
                g.to_string()
            }
        }
        None => old.group_name.clone(),
    };
    let new_status = match patch.status.as_deref() {
        Some(s) => validate_status(s)?,
        None => old.status.clone(),
    };
    let new_starred = patch.starred.unwrap_or(old.starred);
    let new_rating = patch.rating.unwrap_or(old.rating);
    // v3.10 AC5：自评分不参与「大于 0 才覆盖」的合并 —— 0 星也是真实评分，
    // 必须原样写进去；`rating_set` 为 `Some(false)` 表示清除（回到未评分）。
    let new_user_rating = patch.user_rating.unwrap_or(old.user_rating);
    let new_rating_set = patch.rating_set.unwrap_or(old.rating_set);
    let new_tags = match &patch.tags {
        Some(v) => normalize_tags(v)?,
        None => old.tags.clone(),
    };
    let new_chapters = patch
        .total_chapters
        .map(|n| n.max(0))
        .unwrap_or(old.total_chapters);
    let new_author = patch
        .author
        .as_deref()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| old.author.clone());
    let new_cover = patch
        .cover
        .as_deref()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| old.cover.clone());
    let new_file_path = patch
        .file_path
        .as_deref()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| old.file_path.clone());
    let new_format = patch
        .format
        .as_deref()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| old.format.clone());
    let new_source_id = patch
        .source_id
        .as_deref()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| old.source_id.clone());
    let new_source_url = patch
        .source_url
        .as_deref()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| old.source_url.clone());

    let now = now_secs();
    let new_finished_at = if new_status == "finished" {
        if old.status == "finished" && old.finished_at > 0.0 {
            old.finished_at
        } else {
            now
        }
    } else {
        0.0
    };

    conn.execute(
        "UPDATE bookshelf SET title = ?1, author = ?2, cover = ?3, file_path = ?4, format = ?5, \
         group_name = ?6, status = ?7, starred = ?8, rating = ?9, tags = ?10, total_chapters = ?11, \
         updated_at = ?12, finished_at = ?13, source_id = ?15, source_url = ?16, \
         user_rating = ?17, rating_set = ?18 WHERE id = ?14",
        params![
            new_title,
            new_author,
            new_cover,
            new_file_path,
            new_format,
            new_group,
            new_status,
            if new_starred { 1 } else { 0 },
            new_rating,
            new_tags,
            new_chapters,
            now,
            new_finished_at,
            id,
            new_source_id,
            new_source_url,
            new_user_rating,
            if new_rating_set { 1 } else { 0 },
        ],
    )?;
    get_book(conn, id)?.ok_or_else(|| StoreError::NotFound(format!("书架条目不存在（id={id}）")))
}

/// 从书架删除一本书（连同其 `reading_progress` 行；阅读会话保留用于历史统计）。
/// 返回是否删掉了已有行。
pub fn remove_book(conn: &Connection, id: i64) -> StoreResult<bool> {
    with_savepoint(conn, |conn| {
        conn.execute("DELETE FROM reading_progress WHERE book_id = ?1", [id])?;
        let affected = conn.execute("DELETE FROM bookshelf WHERE id = ?1", [id])?;
        Ok(affected > 0)
    })
}

/// 批量更新；不存在的 id 跳过。返回实际更新的条数。
pub fn batch_update(
    conn: &Connection,
    ids: &[i64],
    patch: &BookshelfPatch,
) -> StoreResult<usize> {
    with_savepoint(conn, |conn| {
        let mut affected = 0usize;
        for id in ids {
            match update_book(conn, *id, patch) {
                Ok(_) => affected += 1,
                Err(StoreError::NotFound(_)) => {}
                Err(err) => return Err(err),
            }
        }
        Ok(affected)
    })
}

/// 批量删除；不存在的 id 跳过。返回实际删除的条数。
pub fn batch_delete(conn: &Connection, ids: &[i64]) -> StoreResult<usize> {
    with_savepoint(conn, |conn| {
        let mut affected = 0usize;
        for id in ids {
            if remove_book(conn, *id)? {
                affected += 1;
            }
        }
        Ok(affected)
    })
}

// ------------------------------------------------------------------ 进度

fn map_progress(row: &rusqlite::Row<'_>) -> rusqlite::Result<Progress> {
    Ok(Progress {
        book_id: row.get(0)?,
        chapter_index: row.get(1)?,
        chapter_title: row.get(2)?,
        page_index: row.get(3)?,
        total_pages: row.get(4)?,
        percent: row.get(5)?,
        locator: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

/// 读取一本书的细粒度进度；没有这一行返回 `None`。
pub fn get_progress(conn: &Connection, book_id: i64) -> StoreResult<Option<Progress>> {
    Ok(conn
        .query_row(
            "SELECT book_id, chapter_index, chapter_title, page_index, total_pages, percent, \
             locator, updated_at FROM reading_progress WHERE book_id = ?1",
            [book_id],
            map_progress,
        )
        .optional()?)
}

/// 保存阅读进度（UPSERT `reading_progress`），同步 `bookshelf` 的
/// `current_chapter` / `progress` / `updated_at`；`percent >= 0.995` 自动标 `finished`。
///
/// 入参中 `None` 的字段沿用原值（第一次保存时按 0 / 空串）。
pub fn save_progress(
    conn: &Connection,
    book_id: i64,
    input: &ProgressInput,
) -> StoreResult<Progress> {
    let book = get_book(conn, book_id)?
        .ok_or_else(|| StoreError::NotFound(format!("书架里没有这本书（id={book_id}）")))?;
    let existing = get_progress(conn, book_id)?.unwrap_or(Progress {
        book_id,
        chapter_index: 0,
        chapter_title: String::new(),
        page_index: 0,
        total_pages: 0,
        percent: 0.0,
        locator: String::new(),
        updated_at: 0.0,
    });

    let chapter_index = input
        .chapter_index
        .unwrap_or(existing.chapter_index)
        .max(0);
    let chapter_title = input
        .chapter_title
        .clone()
        .unwrap_or(existing.chapter_title);
    let page_index = input.page_index.unwrap_or(existing.page_index).max(0);
    let total_pages = input.total_pages.unwrap_or(existing.total_pages).max(0);
    let raw_percent = input.percent.unwrap_or(existing.percent);
    let percent = if raw_percent.is_finite() {
        raw_percent.clamp(0.0, 1.0)
    } else {
        existing.percent
    };
    let locator = input.locator.clone().unwrap_or(existing.locator);
    let now = now_secs();

    with_savepoint(conn, |conn| {
        conn.execute(
            "INSERT INTO reading_progress(book_id, chapter_index, chapter_title, page_index, \
             total_pages, percent, locator, updated_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT(book_id) DO UPDATE SET chapter_index = excluded.chapter_index, \
             chapter_title = excluded.chapter_title, page_index = excluded.page_index, \
             total_pages = excluded.total_pages, percent = excluded.percent, \
             locator = excluded.locator, updated_at = excluded.updated_at",
            params![
                book_id,
                chapter_index,
                chapter_title,
                page_index,
                total_pages,
                percent,
                locator,
                now
            ],
        )?;

        let auto_finish = percent >= AUTO_FINISH_PERCENT;
        let new_status = if auto_finish && book.status != "finished" {
            "finished".to_string()
        } else {
            book.status.clone()
        };
        let new_finished_at = if new_status == "finished" {
            if book.status == "finished" && book.finished_at > 0.0 {
                book.finished_at
            } else {
                now
            }
        } else {
            0.0
        };
        conn.execute(
            "UPDATE bookshelf SET current_chapter = ?1, progress = ?2, updated_at = ?3, \
             status = ?4, finished_at = ?5 WHERE id = ?6",
            params![
                chapter_index,
                percent,
                now,
                new_status,
                new_finished_at,
                book_id
            ],
        )?;

        get_progress(conn, book_id)?
            .ok_or_else(|| StoreError::NotFound("进度写入后读不到".to_string()))
    })
}

// ------------------------------------------------------------------ 阅读会话与统计

/// 开始一次阅读会话，返回会话 id。
///
/// 同时把当前进度写进 `percent_start`，供结束时折算本次已读字数。
pub fn start_session(conn: &Connection, book_id: i64, chapter: i64) -> StoreResult<i64> {
    let exists: Option<i64> = conn
        .query_row("SELECT 1 FROM bookshelf WHERE id = ?1", [book_id], |r| r.get(0))
        .optional()?;
    if exists.is_none() {
        return Err(StoreError::NotFound(format!(
            "书架里没有这本书（id={book_id}）"
        )));
    }
    let chapter = chapter.max(0);
    let now = now_secs();
    let percent_start = get_progress(conn, book_id)?
        .map(|p| p.percent)
        .unwrap_or(0.0);
    conn.execute(
        "INSERT INTO reading_sessions(book_id, started_at, ended_at, seconds, chapter_start, \
         chapter_end, percent_start, percent_end, words) \
         VALUES(?1, ?2, 0, 0, ?3, ?3, ?4, 0, 0)",
        params![book_id, now, chapter, percent_start],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 结束一次阅读会话。`seconds <= 0` 时按当前时间与 `started_at` 的差值自动结算；
/// `chapter <= 0` 时沿用 `chapter_start`。
///
/// 结束时把当前进度写进 `percent_end`，并按
/// `words = max(0, round((percent_end - percent_start) * word_count))` 折算本次字数；
/// 进度回退（读到更前）按 0 计，不扣分。
pub fn end_session(
    conn: &Connection,
    session_id: i64,
    chapter: i64,
    seconds: i64,
) -> StoreResult<()> {
    let row: Option<(f64, i64, f64)> = conn
        .query_row(
            "SELECT started_at, chapter_start, percent_start FROM reading_sessions WHERE id = ?1",
            [session_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((started_at, chapter_start, percent_start)) = row else {
        return Err(StoreError::NotFound(format!(
            "阅读会话不存在（id={session_id}）"
        )));
    };
    let now = now_secs();
    let secs = if seconds > 0 {
        seconds
    } else {
        ((now - started_at).max(0.0)).round() as i64
    };
    let end_chapter = if chapter <= 0 { chapter_start } else { chapter };

    // 会话所属书的当前进度与全书字数（缺行按 0 处理，不猜）。
    let (percent_end, word_count): (f64, i64) = conn
        .query_row(
            "SELECT rp.percent, b.word_count FROM reading_sessions s \
             JOIN bookshelf b ON b.id = s.book_id \
             LEFT JOIN reading_progress rp ON rp.book_id = b.id WHERE s.id = ?1",
            [session_id],
            |r| Ok((r.get::<_, f64>(0)?, r.get(1)?)),
        )
        .unwrap_or((0.0, 0));
    let words = session_words(percent_start, percent_end, word_count);
    conn.execute(
        "UPDATE reading_sessions SET ended_at = ?1, seconds = ?2, chapter_end = ?3, \
         percent_end = ?4, words = ?5 WHERE id = ?6",
        params![now, secs, end_chapter, percent_end, words, session_id],
    )?;
    Ok(())
}

/// 按「进度差 × 全书字数」折算本次会话的字数；进度回退按 0 计。
fn session_words(percent_start: f64, percent_end: f64, word_count: i64) -> i64 {
    if word_count <= 0 {
        return 0;
    }
    let start = if percent_start.is_finite() {
        percent_start
    } else {
        0.0
    };
    let end = if percent_end.is_finite() { percent_end } else { 0.0 };
    ((end - start).max(0.0) * word_count as f64).round() as i64
}

/// 把开源阅读（Legado）某个书的累计阅读时长增量并入 `reading_sessions`（v3.13）。
///
/// `book_key` = 开源阅读的书名 + `\0` + 作者（Legado 的 `readRecord` 主键口径，删书架行再重导也不重复计）。
/// `read_time_ms` 是 Legado 侧的累计毫秒（单调只增）。规则：
/// - 第一次同步（无基线）：把历史累计全算进来——历史部分记到一条「很久以前」的会话（只进总时长，
///   不算今天/连续），今天读的那部分记到今天（`started_at >= 今天零点`）。
/// - 之后每次同步：只加 `read_time_ms - baseline_ms` 的增量，按「今天 / 今天之前」拆成至多两条会话。
/// - `read_time_ms < baseline_ms`（Legado 库被重建/升级归零）：基线重置为当前值，不产生负增量。
/// - 同步后基线恒等于本次 `read_time_ms`，因此 `privacy.clear_history` 删掉会话后旧时长不会复活。
pub fn sync_legado_read(
    conn: &Connection,
    book_key: &str,
    book_id: i64,
    read_time_ms: i64,
    last_read_ms: i64,
) -> StoreResult<i64> {
    if book_key.trim().is_empty() {
        return Err(StoreError::Invalid("缺少开源阅读的书标识".to_string()));
    }
    let read_time_ms = read_time_ms.max(0);
    let now = now_secs();
    let today_start = local_day_start_secs();
    let since_midnight_ms = ((now - today_start).max(0.0) * 1000.0).round() as i64;

    let baseline: Option<i64> = conn
        .query_row(
            "SELECT baseline_ms FROM legado_reading WHERE book_key = ?1",
            [book_key],
            |r| r.get(0),
        )
        .optional()?;
    let base = baseline.unwrap_or(0);
    let contribution_ms = (read_time_ms - base).max(0);

    let mut added_secs: i64 = 0;
    if contribution_ms > 0 {
        let today_ms = contribution_ms.min(since_midnight_ms);
        let past_ms = contribution_ms - today_ms;
        let book_id = if book_id > 0 { book_id } else { 0 };
        // 「很久以前」的固定时间：只计入总时长，不影响今天 / 连续天数。
        const LONG_AGO: f64 = 946_684_800.0; // 2000-01-01
        if past_ms > 0 {
            let secs = ((past_ms as f64) / 1000.0).round() as i64;
            if secs > 0 {
                conn.execute(
                    "INSERT INTO reading_sessions(book_id, started_at, ended_at, seconds, chapter_start, \
                     chapter_end, percent_start, percent_end, words) VALUES(?1, ?2, ?3, ?4, 0, 0, 0, 0, 0)",
                    params![book_id, LONG_AGO, LONG_AGO + 1.0, secs],
                )?;
                added_secs += secs;
            }
        }
        if today_ms > 0 {
            let secs = ((today_ms as f64) / 1000.0).round() as i64;
            if secs > 0 {
                let started_at = (now - secs as f64).max(today_start);
                conn.execute(
                    "INSERT INTO reading_sessions(book_id, started_at, ended_at, seconds, chapter_start, \
                     chapter_end, percent_start, percent_end, words) VALUES(?1, ?2, ?3, ?4, 0, 0, 0, 0, 0)",
                    params![book_id, started_at, now, secs],
                )?;
                added_secs += secs;
            }
        }
    }
    conn.execute(
        "INSERT INTO legado_reading(book_key, baseline_ms, last_read_ms, updated_at) \
         VALUES(?1, ?2, ?3, ?4) \
         ON CONFLICT(book_key) DO UPDATE SET baseline_ms = excluded.baseline_ms, \
         last_read_ms = excluded.last_read_ms, updated_at = excluded.updated_at",
        params![book_key, read_time_ms, last_read_ms.max(0), now],
    )?;
    Ok(added_secs)
}

fn local_day_start_secs() -> f64 {
    let today = Local::now().date_naive();
    let naive = today.and_hms_opt(0, 0, 0).expect("零点合法");
    Local
        .from_local_datetime(&naive)
        .single()
        .map(|dt| dt.timestamp() as f64)
        .unwrap_or(0.0)
}

fn unix_to_local_date(secs: f64) -> Option<chrono::NaiveDate> {
    if !secs.is_finite() {
        return None;
    }
    let secs = secs as i64;
    Local
        .timestamp_opt(secs, 0)
        .single()
        .map(|dt| dt.date_naive())
}

/// 阅读统计：总阅读秒数、今日阅读秒数、读完本数、连续阅读天数。
pub fn reading_stats(conn: &Connection) -> StoreResult<ReadingStats> {
    let total_seconds: i64 = conn.query_row(
        "SELECT COALESCE(SUM(seconds), 0) FROM reading_sessions",
        [],
        |r| r.get(0),
    )?;
    let today_start = local_day_start_secs();
    let today_seconds: i64 = conn.query_row(
        "SELECT COALESCE(SUM(seconds), 0) FROM reading_sessions WHERE started_at >= ?1",
        [today_start],
        |r| r.get(0),
    )?;
    let finished_books: i64 = conn.query_row(
        "SELECT COUNT(*) FROM bookshelf WHERE status = 'finished'",
        [],
        |r| r.get(0),
    )?;

    // 连续天数：取有阅读秒数的会话所在本地日期，从今天（或昨天）往前数。
    let mut stmt = conn.prepare(
        "SELECT DISTINCT started_at FROM reading_sessions WHERE seconds > 0 ORDER BY started_at",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, f64>(0))?;
    let mut days: HashSet<chrono::NaiveDate> = HashSet::new();
    for row in rows {
        if let Some(day) = unix_to_local_date(row?) {
            days.insert(day);
        }
    }
    let today = Local::now().date_naive();
    let yesterday = today - ChronoDuration::days(1);
    let mut cursor = if days.contains(&today) {
        Some(today)
    } else if days.contains(&yesterday) {
        Some(yesterday)
    } else {
        None
    };
    let mut streak_days = 0i64;
    while let Some(day) = cursor {
        if !days.contains(&day) {
            break;
        }
        streak_days += 1;
        cursor = Some(day - ChronoDuration::days(1));
    }

    Ok(ReadingStats {
        total_seconds,
        today_seconds,
        finished_books,
        streak_days,
    })
}

/// 书架总览统计：总数 / 各状态数量 / 总阅读秒数 / 今日阅读秒数。
pub fn stats(conn: &Connection) -> StoreResult<BookshelfStats> {
    let (total, want, reading, finished, dropped): (i64, i64, i64, i64, i64) = conn.query_row(
        "SELECT COUNT(*), \
         COALESCE(SUM(CASE WHEN status = 'want' THEN 1 ELSE 0 END), 0), \
         COALESCE(SUM(CASE WHEN status = 'reading' THEN 1 ELSE 0 END), 0), \
         COALESCE(SUM(CASE WHEN status = 'finished' THEN 1 ELSE 0 END), 0), \
         COALESCE(SUM(CASE WHEN status = 'dropped' THEN 1 ELSE 0 END), 0) \
         FROM bookshelf",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    let read = reading_stats(conn)?;
    Ok(BookshelfStats {
        total,
        want,
        reading,
        finished,
        dropped,
        total_seconds: read.total_seconds,
        today_seconds: read.today_seconds,
    })
}

// ------------------------------------------------------------------ 阅读生涯（v3.2）

/// 一枚成就徽章（返回给前端展示）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Achievement {
    pub id: String,
    pub title: String,
    pub desc: String,
    /// 解锁时间（Unix 秒）；未解锁为 0。
    pub unlocked_at: f64,
    /// 进度 0~1；已解锁为 1。
    pub progress: f64,
    /// 当前值（秒 / 本 / 天 / 元 / 字）。
    pub current: i64,
    /// 目标值。
    pub target: i64,
}

/// 累计阅读生涯统计（接口 `stats.lifetime` 的数据来源）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct LifetimeStats {
    pub total_seconds: i64,
    pub today_seconds: i64,
    pub streak_days: i64,
    pub books_total: i64,
    pub books_finished: i64,
    pub books_reading: i64,
    /// 累计已读字数（`reading_sessions.words` 之和；老会话为 0）。
    pub words_read: i64,
    /// 已节约金额（`bookshelf.price` 之和，单位元）。
    pub money_saved: f64,
    pub achievements: Vec<Achievement>,
}

/// 徽章定义（顺序即返回顺序）：`(id, 标题, 说明, 目标值)`。
///
/// 目标值的单位跟徽章类型走：时长是秒、书籍是本、连续是天、节约是元、字数是字。
pub const ACHIEVEMENTS: &[(&str, &str, &str, i64)] = &[
    ("time_1h", "初读一刻", "累计阅读满 1 小时", 3600),
    ("time_10h", "小有坚持", "累计阅读满 10 小时", 36_000),
    ("time_100h", "书海漫游", "累计阅读满 100 小时", 360_000),
    ("time_500h", "半生书香", "累计阅读满 500 小时", 1_800_000),
    ("books_1", "第一本", "读完 1 本书", 1),
    ("books_10", "书虫入门", "读完 10 本书", 10),
    ("books_50", "博览群书", "读完 50 本书", 50),
    ("books_100", "百本达成", "读完 100 本书", 100),
    ("streak_7", "七日不辍", "连续阅读 7 天", 7),
    ("streak_30", "月读不倦", "连续阅读 30 天", 30),
    ("streak_100", "百日长读", "连续阅读 100 天", 100),
    ("money_100", "省下一本", "累计节约 100 元", 100),
    ("money_500", "省下五本", "累计节约 500 元", 500),
    ("money_1000", "省下十本", "累计节约 1000 元", 1000),
    ("words_100k", "十万字", "累计阅读 10 万字", 100_000),
    ("words_1m", "百万字", "累计阅读 100 万字", 1_000_000),
    ("words_10m", "千万字", "累计阅读 1000 万字", 10_000_000),
];

/// 统计阅读生涯，并把本次新达成的徽章写进 `achievements`（幂等）。
///
/// 徽章达成且库里还没有记录时，用当前时间写一条 `unlocked_at`；
/// 已有记录保留原时间，重复调用不覆盖。
pub fn lifetime(conn: &Connection) -> StoreResult<LifetimeStats> {
    let read = reading_stats(conn)?;
    let books_total: i64 = conn.query_row("SELECT COUNT(*) FROM bookshelf", [], |r| r.get(0))?;
    let books_reading: i64 = conn.query_row(
        "SELECT COUNT(*) FROM bookshelf WHERE status = 'reading'",
        [],
        |r| r.get(0),
    )?;
    let words_read: i64 = conn.query_row(
        "SELECT COALESCE(SUM(words), 0) FROM reading_sessions",
        [],
        |r| r.get(0),
    )?;
    // v3.8 AC6：没查到价格的书（price <= 0）按 30 元计，不再当作 0 元跳过。
    let money_saved: f64 = conn.query_row(
        &format!(
            "SELECT COALESCE(SUM(CASE WHEN price > 0 THEN price ELSE {DEFAULT_BOOK_PRICE} END), 0) FROM bookshelf"
        ),
        [],
        |r| r.get(0),
    )?;

    let now = now_secs();
    // 五类指标：累计时长 / 连续天数 / 读完本数 / 节约金额 / 累计字数。
    let counts: [(f64, f64); 5] = [
        (read.total_seconds as f64, read.total_seconds as f64),
        (read.streak_days as f64, read.streak_days as f64),
        (read.finished_books as f64, read.finished_books as f64),
        (money_saved, money_saved),
        (words_read as f64, words_read as f64),
    ];
    let mut achievements = Vec::with_capacity(ACHIEVEMENTS.len());
    for (id, title, desc, target) in ACHIEVEMENTS {
        let reached: f64 = match *id {
            "time_1h" | "time_10h" | "time_100h" | "time_500h" => counts[0].1,
            "streak_7" | "streak_30" | "streak_100" => counts[1].1,
            "books_1" | "books_10" | "books_50" | "books_100" => counts[2].1,
            "money_100" | "money_500" | "money_1000" => counts[3].1,
            _ => counts[4].1,
        };
        let unlocked_at: f64 = conn
            .query_row(
                "SELECT unlocked_at FROM achievements WHERE id = ?1",
                [*id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0.0);
        let unlocked = reached >= *target as f64 && *target > 0;
        let (final_unlocked_at, progress) = if unlocked {
            if unlocked_at > 0.0 {
                // 已解锁过：保留首次时间，不覆盖。
                (unlocked_at, 1.0)
            } else {
                // 首次达成：写入解锁时间（`OR IGNORE` 保证幂等，已有记录不覆盖）。
                let ts = now;
                conn.execute(
                    "INSERT OR IGNORE INTO achievements(id, unlocked_at) VALUES(?1, ?2)",
                    params![*id, ts],
                )?;
                (ts, 1.0)
            }
        } else {
            let p = if *target > 0 {
                (reached / *target as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (0.0, p)
        };
        achievements.push(Achievement {
            id: (*id).to_string(),
            title: (*title).to_string(),
            desc: (*desc).to_string(),
            unlocked_at: final_unlocked_at,
            progress,
            current: reached.round() as i64,
            target: *target,
        });
    }

    Ok(LifetimeStats {
        total_seconds: read.total_seconds,
        today_seconds: read.today_seconds,
        streak_days: read.streak_days,
        books_total,
        books_finished: read.finished_books,
        books_reading,
        words_read,
        money_saved,
        achievements,
    })
}

/// 补价结果：实际写入 / 失败 / 跳过（已有价格或书名取不到）的条数。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct FillPriceResult {
    pub updated: usize,
    pub failed: usize,
    pub skipped: usize,
}

/// 把「价格文本」解析成元（纯函数，便于单测）。
///
/// 兼容 `¥23.00` / `23.00元` / `￥23` / `23.00` 等写法；取不到数字返回 `None`。
/// 半角全角符号、常见空白都剥掉；逗号千分位会被去掉。
pub fn parse_price(text: &str) -> Option<f64> {
    let cleaned: String = text
        .chars()
        .filter(|c| !matches!(c, '¥' | '￥' | '元' | '块' | ',' | '_' | ' ' | '\u{00a0}' | '\t'))
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return None;
    }
    let num: f64 = cleaned.parse().ok()?;
    if !num.is_finite() || num <= 0.0 {
        return None;
    }
    Some((num * 100.0).round() / 100.0)
}

/// 给书架里缺价格的书补价格。
///
/// `book_id` 为 `Some` 时只补这一本；`None` 时按 `added_at` 倒序取 `limit`（默认 10、最大 20）本。
/// 只在「书名取不到」或「本来就有价格」时跳过，网络失败只记 `failed` 不中断。
/// `fetch` 是查价的闭包（测试里可以传假的），避免本层直接依赖网络。
pub fn fill_price<F>(conn: &Connection, book_id: Option<i64>, limit: i64, fetch: F) -> StoreResult<FillPriceResult>
where
    F: Fn(&str) -> Option<f64>,
{
    let rows: Vec<(i64, String, f64)> = match book_id {
        Some(id) => {
            let mut stmt = conn.prepare(
                "SELECT id, title, price FROM bookshelf WHERE id = ?1",
            )?;
            let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.filter_map(|r| r.ok()).collect()
        }
        None => {
            let limit = limit.clamp(1, 20);
            let mut stmt = conn.prepare(
                "SELECT id, title, price FROM bookshelf \
                 WHERE price <= 0 ORDER BY added_at DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map(
                [limit as i64],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            rows.filter_map(|r| r.ok()).collect()
        }
    };

    let mut result = FillPriceResult::default();
    for (id, title, price) in rows {
        let title = title.trim();
        // 本来就有价格或书名取不到：跳过，不计入失败。
        if price > 0.0 || title.is_empty() {
            result.skipped += 1;
            continue;
        }
        match fetch(title) {
            Some(price) => {
                conn.execute(
                    "UPDATE bookshelf SET price = ?1, price_source = ?2 WHERE id = ?3",
                    params![price, "dangdang", id],
                )?;
                result.updated += 1;
            }
            None => result.failed += 1,
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_tags_accepts_arrays_and_strings() {
        assert_eq!(normalize_tags(&Value::Null).unwrap(), "[]");
        assert_eq!(
            normalize_tags(&serde_json::json!([" 科幻 ", "", "悬疑", 3])).unwrap(),
            r#"["科幻","悬疑","3"]"#
        );
        assert_eq!(
            normalize_tags(&Value::String(r#"["a","b"]"#.into())).unwrap(),
            r#"["a","b"]"#
        );
        assert_eq!(
            normalize_tags(&Value::String("单标签".into())).unwrap(),
            r#"["单标签"]"#
        );
        assert_eq!(normalize_tags(&Value::String("   ".into())).unwrap(), "[]");
        assert!(normalize_tags(&serde_json::json!({"a": 1})).is_err());
    }

    #[test]
    fn deserialize_new_book_with_key_alias_and_numeric_starred() {
        let v = serde_json::json!({"key": "k1", "title": "三体", "starred": 1, "tags": ["科幻"]});
        let book: NewBookshelfBook = serde_json::from_value(v).unwrap();
        assert_eq!(book.book_key, "k1");
        assert!(book.starred);
        assert_eq!(book.tags, serde_json::json!(["科幻"]));
    }

    #[test]
    fn deserialize_patch_and_filter_defaults() {
        let p: BookshelfPatch = serde_json::from_value(serde_json::json!({"group": "想读", "starred": 0})).unwrap();
        assert_eq!(p.group_name.as_deref(), Some("想读"));
        assert_eq!(p.starred, Some(false));
        let f: BookshelfFilter = serde_json::from_value(serde_json::json!({"group_name": "默认", "starred": true})).unwrap();
        assert_eq!(f.group.as_deref(), Some("默认"));
        assert_eq!(f.starred, Some(true));
        let f2 = BookshelfFilter::default();
        assert!(f2.sort.is_none());
    }

    // ------------------------------------------------------------------ v3.10 AC5 用户评分

    fn rating_of(conn: &Connection, book_id: i64) -> (f64, bool) {
        conn.query_row(
            "SELECT user_rating, rating_set FROM bookshelf WHERE id = ?1",
            [book_id],
            |r| Ok((r.get::<_, f64>(0)?, r.get::<_, i64>(1)? != 0)),
        )
        .unwrap()
    }

    #[test]
    fn set_user_rating_keeps_zero_star_distinct_from_unrated() {
        let conn = crate::in_memory().unwrap();
        let input = NewBookshelfBook {
            title: "地煞七十二变".to_string(),
            ..Default::default()
        };
        let id = add_book(&conn, &input).unwrap().id;

        // 刚入架：未评分（两列都是 0），外部 `rating` 也不该被动到。
        let (rating, set) = rating_of(&conn, id);
        assert!(!set, "新加入书架应未评分：{set}");
        assert_eq!(rating, 0.0);

        // 明确的 0 星：`rating_set` 必须是 1。
        set_user_rating(&conn, id, 0.0, false).unwrap();
        let (rating, set) = rating_of(&conn, id);
        assert!(set, "0 星要算已评分：{set}");
        assert_eq!(rating, 0.0, "0 星应存成 0.0：{rating}");

        // 改成 4 星再改回 0 星，状态不丢。
        set_user_rating(&conn, id, 4.0, false).unwrap();
        assert_eq!(rating_of(&conn, id), (4.0, true));
        set_user_rating(&conn, id, 0.0, false).unwrap();
        assert_eq!(rating_of(&conn, id), (0.0, true), "改回 0 星仍是「已评分」");

        // 清除：回到「从未打过」，而不是「0 星」。
        set_user_rating(&conn, id, 4.0, true).unwrap();
        assert_eq!(
            rating_of(&conn, id),
            (0.0, false),
            "清除后应回到未评分，而不是 0 星"
        );

        // 不存在的 id：中文报错，不 panic。
        let err = set_user_rating(&conn, 99999, 3.0, false).unwrap_err();
        assert!(err.to_string().contains("99999"), "{err}");
    }

    #[test]
    fn upsert_does_not_drop_an_explicit_zero_rating() {
        let conn = crate::in_memory().unwrap();
        let id = add_book_with_words(&conn, "茶馆", 0, 0.0, "want");
        set_user_rating(&conn, id, 0.0, false).unwrap();
        assert_eq!(rating_of(&conn, id), (0.0, true));

        // 再入架一次（换源 / 同步回填的常见路径）：零分不能因为
        // 「0 不大于 0」被合并逻辑吃掉。
        let again = NewBookshelfBook {
            title: "茶馆".to_string(),
            author: "老舍".to_string(),
            ..Default::default()
        };
        let merged_id = add_book(&conn, &again).unwrap().id;
        assert_eq!(merged_id, id, "同名同键应合并而不是新增");
        assert_eq!(
            rating_of(&conn, id),
            (0.0, true),
            "upsert 之后零分必须还在"
        );

        // 外部评分回填也不动自评分（两列各管各的）。
        let patch: BookshelfPatch = serde_json::from_value(serde_json::json!({"rating": 9.2})).unwrap();
        let updated = update_book(&conn, id, &patch).unwrap();
        assert_eq!(updated.rating, 9.2, "外部评分应写入 rating 列");
        assert_eq!(updated.user_rating, 0.0, "外部评分不应覆盖自评分");
        assert!(updated.rating_set, "外部评分不应清掉评分状态");
    }

    #[test]
    fn migrate_adds_rating_columns_to_an_old_bookshelf() {
        let conn = Connection::open_in_memory().unwrap();
        // 只跑 v3.10 之前的原始 SCHEMA（没有 user_rating / rating_set），再走一遍迁移。
        conn.execute_batch(dailybooks_core::schema::SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO bookshelf(book_key, title, author, rating, added_at, updated_at) \
             VALUES('活着', '活着', '余华', 9.4, 1.0, 1.0)",
            [],
        )
        .unwrap();

        dailybooks_core::schema::migrate(&conn).unwrap();

        let row: (f64, f64, i64, f64) = conn
            .query_row(
                "SELECT user_rating, rating, rating_set, word_count FROM bookshelf WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(row.0, 0.0, "迁移后自评分默认 0");
        assert_eq!(row.2, 0, "迁移后默认未评分");
        assert_eq!(row.1, 9.4, "迁移不能动原有 rating 列");
        assert_eq!(row.3, 0.0, "迁移不能改老数据别的列");

        // 幂等：再跑一遍不报错。
        dailybooks_core::schema::migrate(&conn).unwrap();
    }

    // ------------------------------------------------------------------ v3.2 阅读生涯

    fn add_book_with_words(
        conn: &Connection,
        title: &str,
        word_count: i64,
        price: f64,
        status: &str,
    ) -> i64 {
        let input = NewBookshelfBook {
            title: title.to_string(),
            status: status.to_string(),
            word_count,
            price,
            price_source: if price > 0.0 { "dangdang".into() } else { String::new() },
            ..Default::default()
        };
        add_book(conn, &input).unwrap().id
    }

    #[test]
    fn session_words_from_progress_delta_and_rollback() {
        let conn = crate::in_memory().unwrap();
        let book_id = add_book_with_words(&conn, "三体", 1000, 0.0, "reading");

        // 进度 0.1 → 0.3：应折算 200 字。
        save_progress(&conn, book_id, &ProgressInput { percent: Some(0.1), ..Default::default() })
            .unwrap();
        let session = start_session(&conn, book_id, 0).unwrap();
        save_progress(&conn, book_id, &ProgressInput { percent: Some(0.3), ..Default::default() })
            .unwrap();
        end_session(&conn, session, 0, 3600).unwrap();

        let words: i64 = conn
            .query_row("SELECT words FROM reading_sessions WHERE id = ?1", [session], |r| r.get(0))
            .unwrap();
        assert_eq!(words, 200, "0.1→0.3 × 1000 字 = 200 字");

        // 进度回退（0.3 → 0.2）：不扣分，按 0 计。
        let session2 = start_session(&conn, book_id, 0).unwrap();
        save_progress(&conn, book_id, &ProgressInput { percent: Some(0.2), ..Default::default() })
            .unwrap();
        end_session(&conn, session2, 0, 100).unwrap();
        let words2: i64 = conn
            .query_row("SELECT words FROM reading_sessions WHERE id = ?1", [session2], |r| r.get(0))
            .unwrap();
        assert_eq!(words2, 0, "进度回退不扣分");

        // percent_start / percent_end 落库。
        let (ps, pe): (f64, f64) = conn
            .query_row(
                "SELECT percent_start, percent_end FROM reading_sessions WHERE id = ?1",
                [session],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!((ps - 0.1).abs() < 1e-9, "percent_start 应为 0.1：{ps}");
        assert!((pe - 0.3).abs() < 1e-9, "percent_end 应为 0.3：{pe}");
    }

    /// 在徽章列表里取一枚徽章（测试用）。
    fn find_achievement<'a>(list: &'a [Achievement], id: &str) -> &'a Achievement {
        list.iter()
            .find(|a| a.id == id)
            .unwrap_or_else(|| panic!("徽章缺失：{id}"))
    }

    #[test]
    fn lifetime_money_saved_and_achievement_idempotent() {
        let conn = crate::in_memory().unwrap();
        add_book_with_words(&conn, "A", 0, 30.0, "finished");
        add_book_with_words(&conn, "B", 0, 15.5, "reading");
        // v3.8 AC6：取不到价格的书按 30 元计。
        add_book_with_words(&conn, "C", 0, 0.0, "want");

        let first = lifetime(&conn).unwrap();
        assert!((first.money_saved - 75.5).abs() < 1e-9, "节约金额应为 75.5 元：{}", first.money_saved);
        assert_eq!(first.books_total, 3);
        assert_eq!(first.books_finished, 1);
        assert_eq!(first.books_reading, 1);
        assert_eq!(first.achievements.len(), ACHIEVEMENTS.len(), "17 个徽章");

        // money_100 未达成（75.5 < 100）；books_1 已达成（读完 1 本）。
        let money = find_achievement(&first.achievements, "money_100");
        assert_eq!(money.unlocked_at, 0.0, "未达成不应解锁");
        assert!((money.progress - 75.5 / 100.0).abs() < 1e-6, "进度应为 0.755：{}", money.progress);
        let books1 = find_achievement(&first.achievements, "books_1");
        assert!(books1.unlocked_at > 0.0, "读完 1 本应解锁");
        assert!((books1.progress - 1.0).abs() < 1e-9, "已解锁进度应为 1");
        let books1_unlocked_at = books1.unlocked_at;

        // 幂等：重复调用不重复写、解锁时间不变。
        let second = lifetime(&conn).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM achievements", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1, "同一天调用两次只应写一条");
        let again = find_achievement(&second.achievements, "books_1");
        assert_eq!(again.unlocked_at, books1_unlocked_at, "解锁时间不应被覆盖");
    }

    #[test]
    fn parse_price_accepts_yuan_and_bare_numbers() {
        assert!((parse_price("¥23.00").unwrap() - 23.0).abs() < 1e-9);
        assert!((parse_price("23.00元").unwrap() - 23.0).abs() < 1e-9);
        assert!((parse_price("￥23").unwrap() - 23.0).abs() < 1e-9);
        assert!((parse_price("1,299.00").unwrap() - 1299.0).abs() < 1e-9);
        assert!((parse_price("  45.5  ").unwrap() - 45.5).abs() < 1e-9);
        assert!(parse_price("").is_none());
        assert!(parse_price("暂无价格").is_none());
        assert!(parse_price("0").is_none(), "0 元不算取到价格");
        assert!(parse_price("-3").is_none(), "负数不算取到价格");
    }

    #[test]
    fn fill_price_updates_missing_and_skips_existing() {
        let conn = crate::in_memory().unwrap();
        let a = add_book_with_words(&conn, "A", 0, 0.0, "want");
        // 「查不到」的书名 → failed（不算跳过）。
        add_book_with_words(&conn, "查不到", 0, 0.0, "want");

        // fetch：只认识「A」，其它查不到价格。
        let result = fill_price(&conn, None, 10, |title| {
            if title == "A" { Some(19.9) } else { None }
        })
        .unwrap();
        assert_eq!(result.updated, 1, "应补上 A 的价格：{result:?}");
        assert_eq!(result.failed, 1, "查不到价格的应记 failed：{result:?}");

        let (price, source): (f64, String) = conn
            .query_row("SELECT price, price_source FROM bookshelf WHERE id = ?1", [a], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert!((price - 19.9).abs() < 1e-9, "A 的价格应为 19.9：{price}");
        assert_eq!(source, "dangdang", "来源应标 dangdang：{source}");

        // 再次补价：A 已有价格，不在待补名单里 → 只处理「查不到」。
        let second = fill_price(&conn, None, 10, |_t| None).unwrap();
        assert_eq!(second.updated, 0);
        assert_eq!(second.failed, 1, "已有价格的不算 failed：{second:?}");

        // 指定单本（已有价格）：跳过，不重复查价。
        let only = fill_price(&conn, Some(a), 10, |t| panic!("不应再查价：{t}")).unwrap();
        assert_eq!(only.updated, 0);
        assert_eq!(only.skipped, 1, "已有价格应跳过：{only:?}");
    }

    // ------------------------------------------------------------------ v3.13 开源阅读时长并入

    #[test]
    fn legado_sync_is_idempotent_and_adds_only_delta() {
        let conn = crate::in_memory().unwrap();
        let key = "书A\0作者A";
        let first = sync_legado_read(&conn, key, 0, 100_000, 0).unwrap();
        assert_eq!(first, 100);
        let total: i64 = conn
            .query_row("SELECT COALESCE(SUM(seconds),0) FROM reading_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 100);
        // 同一累计值再同步一次：不重复计。
        assert_eq!(sync_legado_read(&conn, key, 0, 100_000, 0).unwrap(), 0);
        let total: i64 = conn
            .query_row("SELECT COALESCE(SUM(seconds),0) FROM reading_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 100);
        // 增量 50 秒。
        assert_eq!(sync_legado_read(&conn, key, 0, 150_000, 0).unwrap(), 50);
        let total: i64 = conn
            .query_row("SELECT COALESCE(SUM(seconds),0) FROM reading_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 150);
    }

    #[test]
    fn legado_sync_resets_baseline_when_read_time_shrinks() {
        let conn = crate::in_memory().unwrap();
        let key = "书B\0作者B";
        sync_legado_read(&conn, key, 0, 100_000, 0).unwrap();
        // 开源阅读库被重建：累计时长掉回 50 秒。基线重置、不产生负增量。
        assert_eq!(sync_legado_read(&conn, key, 0, 50_000, 0).unwrap(), 0);
        let total: i64 = conn
            .query_row("SELECT COALESCE(SUM(seconds),0) FROM reading_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 100);
        // 之后从 50 秒涨到 60 秒：只加 10 秒。
        assert_eq!(sync_legado_read(&conn, key, 0, 60_000, 0).unwrap(), 10);
        let total: i64 = conn
            .query_row("SELECT COALESCE(SUM(seconds),0) FROM reading_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 110);
    }

    #[test]
    fn legado_sync_does_not_readd_after_clear_history() {
        let conn = crate::in_memory().unwrap();
        let key = "书C\0作者C";
        sync_legado_read(&conn, key, 0, 100_000, 0).unwrap();
        conn.execute("DELETE FROM reading_sessions", []).unwrap();
        // 清空阅读生涯后，同样的累计值同步不会再加回来。
        assert_eq!(sync_legado_read(&conn, key, 0, 100_000, 0).unwrap(), 0);
        let total: i64 = conn
            .query_row("SELECT COALESCE(SUM(seconds),0) FROM reading_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 0);
        // 清空后的新增才计入。
        assert_eq!(sync_legado_read(&conn, key, 0, 120_000, 0).unwrap(), 20);
    }

    #[test]
    fn legado_sync_first_time_counts_history_in_total_not_in_streak() {
        let conn = crate::in_memory().unwrap();
        let key = "书D\0作者D";
        sync_legado_read(&conn, key, 0, 259_200_000, 0).unwrap(); // 3 天
        let total: i64 = conn
            .query_row("SELECT COALESCE(SUM(seconds),0) FROM reading_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 259_200);
        // 历史部分记在很久以前（2000 年），不参与连续天数；今天的部分不超过「今天零点到现在」。
        let today_start = local_day_start_secs();
        let long_ago: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM reading_sessions WHERE started_at < ?1",
                [today_start - 1.0],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(long_ago, 1);
        let stats = reading_stats(&conn).unwrap();
        let since_midnight = (now_secs() - today_start).ceil() as i64;
        assert!(stats.today_seconds <= since_midnight + 1, "today={} since={}", stats.today_seconds, since_midnight);
        assert_eq!(stats.total_seconds, 259_200);
    }
}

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

const BOOK_COLUMNS: &str = "b.id, b.book_key, b.title, b.author, b.cover, b.category, b.family, \
     b.format, b.file_path, b.source_id, b.source_url, b.group_name, b.status, b.starred, \
     b.rating, b.tags, b.total_chapters, b.current_chapter, b.progress, b.added_at, \
     b.updated_at, b.finished_at";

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
    pub tags: String,
    pub total_chapters: i64,
    pub current_chapter: i64,
    pub progress: f64,
    pub added_at: f64,
    pub updated_at: f64,
    pub finished_at: f64,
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
        tags: row.get(15)?,
        total_chapters: row.get(16)?,
        current_chapter: row.get(17)?,
        progress: row.get(18)?,
        added_at: row.get(19)?,
        updated_at: row.get(20)?,
        finished_at: row.get(21)?,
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
                     rating, tags, total_chapters, added_at, updated_at, finished_at) \
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, \
                     ?17, ?18, ?19)",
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
                conn.execute(
                    "UPDATE bookshelf SET title = ?1, author = ?2, cover = ?3, category = ?4, \
                     family = ?5, format = ?6, file_path = ?7, source_id = ?8, source_url = ?9, \
                     group_name = ?10, status = ?11, starred = ?12, rating = ?13, tags = ?14, \
                     total_chapters = ?15, updated_at = ?16, finished_at = ?17 WHERE id = ?18",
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
        || patch.tags.is_some()
        || patch.total_chapters.is_some()
        || patch.title.is_some()
        || patch.author.is_some()
        || patch.cover.is_some()
        || patch.file_path.is_some()
        || patch.format.is_some();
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
         updated_at = ?12, finished_at = ?13 WHERE id = ?14",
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
    conn.execute(
        "INSERT INTO reading_sessions(book_id, started_at, ended_at, seconds, chapter_start, \
         chapter_end) VALUES(?1, ?2, 0, 0, ?3, ?3)",
        params![book_id, now, chapter],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 结束一次阅读会话。`seconds <= 0` 时按当前时间与 `started_at` 的差值自动结算；
/// `chapter <= 0` 时沿用 `chapter_start`。
pub fn end_session(
    conn: &Connection,
    session_id: i64,
    chapter: i64,
    seconds: i64,
) -> StoreResult<()> {
    let row: Option<(f64, i64)> = conn
        .query_row(
            "SELECT started_at, chapter_start FROM reading_sessions WHERE id = ?1",
            [session_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((started_at, chapter_start)) = row else {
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
    conn.execute(
        "UPDATE reading_sessions SET ended_at = ?1, seconds = ?2, chapter_end = ?3 WHERE id = ?4",
        params![now, secs, end_chapter, session_id],
    )?;
    Ok(())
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
}

//! 书源表、章节缓存，以及书源 JSON 的导入（JSON 规则本身的合法性由 scraper 层校验）。

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{now_secs, with_savepoint, StoreError, StoreResult};

/// 完整书源记录（`book_sources` 行）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BookSource {
    pub id: String,
    pub name: String,
    pub group_name: String,
    pub enabled: bool,
    /// 书源规则的 JSON 字符串（原样保存）。
    pub rule_json: String,
    pub updated_at: f64,
}

/// 书源列表摘要（API `sources.list` 的条目形状，不含 rule_json）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BookSourceSummary {
    pub id: String,
    pub name: String,
    pub group_name: String,
    pub enabled: bool,
    pub updated_at: f64,
}

/// 批量导入书源的结果。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SourceImportResult {
    pub imported: usize,
    pub skipped: usize,
}

/// 章节缓存记录。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ChapterCacheEntry {
    pub source_id: String,
    pub book_url: String,
    pub chapter_index: i64,
    pub title: String,
    pub content: String,
    pub cached_at: f64,
}

fn auto_source_id(rule_json: &str) -> String {
    let digest = Sha256::digest(rule_json.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("src-{hex}")
}

/// 从一条书源 JSON 提取 `BookSource`（兼容「完整书源对象」与「数据库记录对象」两种形状）。
///
/// - 对象里带 `rule_json` 字符串：视为记录形状，元数据取外层；
/// - 否则把整个对象序列化作为 `rule_json`，元数据取对象内的 `id/name/group/enabled`；
/// - 没有 `id` 时按 `rule_json` 的 SHA-256 生成稳定的 `src-xxxxxxxxxxxxxxxx`，
///   保证重复导入不会产生重复书源；
/// - 非对象或 `rule_json` 类型非法返回 `None`（调用方按 skipped 处理）。
pub fn source_from_value(value: &Value) -> Option<BookSource> {
    let obj = value.as_object()?;
    let rule_json = match obj.get("rule_json") {
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                return None;
            }
            t.to_string()
        }
        Some(Value::Object(_)) | Some(Value::Array(_)) => serde_json::to_string(obj.get("rule_json")?).ok()?,
        Some(_) => return None,
        None => serde_json::to_string(value).ok()?,
    };
    let rule_val: Option<Value> = serde_json::from_str(&rule_json).ok();
    let rule_ref = rule_val.as_ref();

    // 外层字段优先；外层为空串时再看 rule_json 里的同名字段。
    let pick = |key: &str| -> Option<String> {
        for candidate in [obj.get(key), rule_ref.and_then(|r| r.get(key))] {
            if let Some(text) = candidate.and_then(|v| v.as_str()) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
        None
    };

    let id = pick("id").unwrap_or_else(|| auto_source_id(&rule_json));
    let name = pick("name")
        .or_else(|| pick("title"))
        .unwrap_or_else(|| id.clone());
    let group_name = ["group_name", "group"]
        .iter()
        .find_map(|key| pick(key))
        .unwrap_or_default();
    let enabled = obj
        .get("enabled")
        .and_then(crate::json_bool)
        .or_else(|| rule_ref.and_then(|r| r.get("enabled")).and_then(crate::json_bool))
        .unwrap_or(true);
    let updated_at = obj
        .get("updated_at")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    Some(BookSource {
        id,
        name,
        group_name,
        enabled,
        rule_json,
        updated_at,
    })
}

fn map_source(row: &rusqlite::Row<'_>) -> rusqlite::Result<BookSource> {
    Ok(BookSource {
        id: row.get(0)?,
        name: row.get(1)?,
        group_name: row.get(2)?,
        enabled: row.get::<_, i64>(3)? != 0,
        rule_json: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

/// 全部书源摘要（按更新时间倒序）。需要规则内容时再按 id 调 [`get_source`]。
pub fn list_sources(conn: &Connection) -> StoreResult<Vec<BookSourceSummary>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, group_name, enabled, updated_at FROM book_sources \
         ORDER BY updated_at DESC, id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(BookSourceSummary {
            id: row.get(0)?,
            name: row.get(1)?,
            group_name: row.get(2)?,
            enabled: row.get::<_, i64>(3)? != 0,
            updated_at: row.get(4)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 取单条书源的完整记录。
pub fn get_source(conn: &Connection, id: &str) -> StoreResult<Option<BookSource>> {
    Ok(conn
        .query_row(
            "SELECT id, name, group_name, enabled, rule_json, updated_at \
             FROM book_sources WHERE id = ?1",
            [id],
            map_source,
        )
        .optional()?)
}

/// 新建或更新书源（按 id upsert），返回最终使用的 id。
///
/// `id` 为空时按 `rule_json` 生成稳定 id；`name` 为空时用 id 兜底；
/// `rule_json` 不能为空（其内容是否是合法书源规则由 scraper 层校验）。
pub fn save_source(conn: &Connection, source: &BookSource) -> StoreResult<String> {
    let rule_json = source.rule_json.trim();
    if rule_json.is_empty() {
        return Err(StoreError::Invalid("rule_json 不能为空".to_string()));
    }
    let id = {
        let provided = source.id.trim();
        if provided.is_empty() {
            // 未显式给 id 时，优先用 rule_json 里自带的 id，其次用内容哈希生成稳定 id
            let embedded = serde_json::from_str::<Value>(rule_json)
                .ok()
                .and_then(|v| {
                    v.get("id")
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_string())
                })
                .filter(|s| !s.is_empty());
            embedded.unwrap_or_else(|| auto_source_id(rule_json))
        } else {
            provided.to_string()
        }
    };
    let name = {
        let provided = source.name.trim();
        if provided.is_empty() {
            id.clone()
        } else {
            provided.to_string()
        }
    };
    let group_name = source.group_name.trim();
    conn.execute(
        "INSERT INTO book_sources(id, name, group_name, enabled, rule_json, updated_at) \
         VALUES(?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(id) DO UPDATE SET name = excluded.name, group_name = excluded.group_name, \
         enabled = excluded.enabled, rule_json = excluded.rule_json, updated_at = excluded.updated_at",
        params![
            id,
            name,
            group_name,
            if source.enabled { 1 } else { 0 },
            rule_json,
            now_secs()
        ],
    )?;
    Ok(id)
}

/// 删除书源；返回是否删掉了已有行。
pub fn delete_source(conn: &Connection, id: &str) -> StoreResult<bool> {
    let affected = conn.execute("DELETE FROM book_sources WHERE id = ?1", [id])?;
    Ok(affected > 0)
}

/// 启用 / 停用书源；不存在时报错。
pub fn toggle_source(conn: &Connection, id: &str, enabled: bool) -> StoreResult<()> {
    let affected = conn.execute(
        "UPDATE book_sources SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
        params![if enabled { 1 } else { 0 }, now_secs(), id],
    )?;
    if affected == 0 {
        return Err(StoreError::NotFound(format!("没有这个书源（id={id}）")));
    }
    Ok(())
}

fn expand_items(value: &Value, top_level: bool) -> StoreResult<Vec<Value>> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Object(_) => Ok(vec![value.clone()]),
        Value::Array(arr) => {
            let mut out = Vec::new();
            for item in arr {
                match item {
                    Value::String(s) => match serde_json::from_str::<Value>(s) {
                        Ok(inner) => out.extend(expand_items(&inner, false)?),
                        Err(_) => out.push(Value::Null), // 单条格式错误 → 计入 skipped
                    },
                    other => out.push(other.clone()),
                }
            }
            Ok(out)
        }
        Value::String(s) => {
            let text = s.trim();
            if text.is_empty() {
                return Ok(Vec::new());
            }
            match serde_json::from_str::<Value>(text) {
                Ok(inner) => expand_items(&inner, false),
                Err(err) if top_level => Err(StoreError::Invalid(format!(
                    "书源 JSON 解析失败：{err}"
                ))),
                Err(_) => Ok(vec![Value::Null]),
            }
        }
        _ if top_level => Err(StoreError::Invalid(
            "书源 JSON 必须是对象或数组".to_string(),
        )),
        _ => Ok(vec![Value::Null]),
    }
}

/// 批量导入书源（入参可以是 JSON 数组、单个书源对象，或装着 JSON 的字符串）。
///
/// 已存在的 id 跳过不覆盖；单条格式非法跳过；返回 `{imported, skipped}`。
/// 重复导入同一份书源数组是幂等的（第二次全部 skipped）。
pub fn import_sources(conn: &Connection, rules_json_array: &Value) -> StoreResult<SourceImportResult> {
    let items = expand_items(rules_json_array, true)?;
    with_savepoint(conn, |conn| {
        let mut imported = 0usize;
        let mut skipped = 0usize;
        for item in &items {
            let Some(source) = source_from_value(item) else {
                skipped += 1;
                continue;
            };
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM book_sources WHERE id = ?1",
                    [&source.id],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_some() {
                skipped += 1;
                continue;
            }
            let updated_at = if source.updated_at > 0.0 {
                source.updated_at
            } else {
                now_secs()
            };
            conn.execute(
                "INSERT INTO book_sources(id, name, group_name, enabled, rule_json, updated_at) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    source.id,
                    source.name,
                    source.group_name,
                    if source.enabled { 1 } else { 0 },
                    source.rule_json,
                    updated_at
                ],
            )?;
            imported += 1;
        }
        Ok(SourceImportResult { imported, skipped })
    })
}

/// 以 JSON 字符串为入参的 [`import_sources`] 包装。
pub fn import_sources_json(conn: &Connection, rules_json: &str) -> StoreResult<SourceImportResult> {
    import_sources(conn, &Value::String(rules_json.to_string()))
}

// ------------------------------------------------------------------ 章节缓存

fn map_chapter_cache(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChapterCacheEntry> {
    Ok(ChapterCacheEntry {
        source_id: row.get(0)?,
        book_url: row.get(1)?,
        chapter_index: row.get(2)?,
        title: row.get(3)?,
        content: row.get(4)?,
        cached_at: row.get(5)?,
    })
}

/// 读取缓存的章节内容。
pub fn get_chapter_cache(
    conn: &Connection,
    source_id: &str,
    book_url: &str,
    chapter_index: i64,
) -> StoreResult<Option<ChapterCacheEntry>> {
    Ok(conn
        .query_row(
            "SELECT source_id, book_url, chapter_index, title, content, cached_at \
             FROM chapter_cache WHERE source_id = ?1 AND book_url = ?2 AND chapter_index = ?3",
            params![source_id, book_url, chapter_index],
            map_chapter_cache,
        )
        .optional()?)
}

/// 写入 / 覆盖章节缓存；`cached_at <= 0` 时自动填当前时间。
pub fn put_chapter_cache(conn: &Connection, entry: &ChapterCacheEntry) -> StoreResult<()> {
    if entry.source_id.trim().is_empty() {
        return Err(StoreError::Invalid("source_id 不能为空".to_string()));
    }
    let cached_at = if entry.cached_at > 0.0 {
        entry.cached_at
    } else {
        now_secs()
    };
    conn.execute(
        "INSERT INTO chapter_cache(source_id, book_url, chapter_index, title, content, cached_at) \
         VALUES(?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(source_id, book_url, chapter_index) DO UPDATE SET \
         title = excluded.title, content = excluded.content, cached_at = excluded.cached_at",
        params![
            entry.source_id,
            entry.book_url,
            entry.chapter_index,
            entry.title,
            entry.content,
            cached_at
        ],
    )?;
    Ok(())
}

/// 清理章节缓存：`source_id` / `book_url` 传 `None` 或空串表示不限制；
/// 两个都不传则清空全部。返回删除的行数。
pub fn clear_chapter_cache(
    conn: &Connection,
    source_id: Option<&str>,
    book_url: Option<&str>,
) -> StoreResult<usize> {
    let source_id = source_id.map(str::trim).filter(|s| !s.is_empty());
    let book_url = book_url.map(str::trim).filter(|s| !s.is_empty());
    let mut clauses: Vec<&str> = Vec::new();
    let mut values: Vec<String> = Vec::new();
    if let Some(source) = source_id {
        clauses.push("source_id = ?");
        values.push(source.to_string());
    }
    if let Some(url) = book_url {
        clauses.push("book_url = ?");
        values.push(url.to_string());
    }
    let sql = if clauses.is_empty() {
        "DELETE FROM chapter_cache".to_string()
    } else {
        format!("DELETE FROM chapter_cache WHERE {}", clauses.join(" AND "))
    };
    let affected = conn.execute(&sql, rusqlite::params_from_iter(values.iter()))?;
    Ok(affected)
}

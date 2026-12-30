//! 导出 / 迁移：与 v2 `backend/app/api/export.py` 的 `daily-books-bundle-v1` 兼容，
//! 并追加 v3 的书架、阅读进度、阅读会话与书源。
//!
//! `import_bundle` 幂等：重复导入同一份数据不会产生重复行；所有写入在单个
//! SAVEPOINT 内完成，出错整体回滚。

use chrono::{Local, TimeZone};
use dailybooks_core::taxonomy::core_key;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

use crate::bookshelf::{
    get_progress, normalize_tags, BookshelfFilter, DEFAULT_GROUP, VALID_STATUSES,
};
use crate::door_state::{get_state, set_state};
use crate::settings::{load_settings, save_settings};
use crate::sources::source_from_value;
use crate::{now_secs, today_local, with_savepoint, StoreError, StoreResult};

/// 导出包格式标识（与 v2 保持一致）。
pub const BUNDLE_FORMAT: &str = "daily-books-bundle-v1";
/// 允许写进导出包的设置项（与 `dailybooks_core::config::SETTING_KEYS` 对齐；
/// 不含凭证 / 本机路径 / 个人服务地址，v3.14 起包含阅读、听书、备份、书源等全部非敏感偏好）。
pub const BUNDLE_SAFE_SETTING_KEYS: &[&str] = &[
    "book_count",
    "format_priority",
    "format_disabled",
    "explore_ratio",
    "auto_refill",
    "theme",
    "llm_enabled",
    "catalog_page_size",
    "reader_theme",
    "reader_font_size",
    "reader_line_height",
    "reader_font_family",
    "reader_page_mode",
    "tts_enabled",
    "tts_voice",
    "tts_rate",
    "tts_auto_next",
    "tts_backend",
    "tts_engine",
    "tts_voice_locale",
    "webdav_dir",
    "webdav_auto_sync",
    "webdav_sync_mode",
    "backup_enabled",
    "backup_keep_days",
    "backup_include_db",
    "bookshelf_default_group",
    "source_auto_cache",
    "source_timeout_secs",
    "zlib_allow_library",
    "zlib_allow_downloads",
    "zlib_record_search",
    "zlib_hide_cbz",
];
/// `catalog_snapshot` 在 `door_state` 里的键（与 core catalog 一致）。
pub const SNAPSHOT_STATE_KEY: &str = "catalog_snapshot";
/// 搜索缓存有效期（与 core recommender 一致）。
pub const SEARCH_CACHE_DAYS: f64 = 7.0;

/// 导入结果计数（各数据块实际写入/更新的条数）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ImportCounts {
    pub settings: usize,
    pub catalog: usize,
    pub snapshot: usize,
    pub feedback: usize,
    pub tag_taste: usize,
    pub booklists: usize,
    pub search_cache: usize,
    pub bookshelf: usize,
    pub progress: usize,
    pub sources: usize,
    #[serde(default)]
    pub reading_sessions: usize,
    #[serde(default)]
    pub achievements: usize,
}

// ------------------------------------------------------------------ 通用小工具

fn str_field(obj: &Map<String, Value>, key: &str) -> String {
    obj.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn i64_field(obj: &Map<String, Value>, key: &str) -> Option<i64> {
    obj.get(key).and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
    })
}

fn f64_field(obj: &Map<String, Value>, key: &str) -> Option<f64> {
    obj.get(key)
        .and_then(Value::as_f64)
        .filter(|f| f.is_finite())
}

fn day_from_unix(secs: f64) -> String {
    if secs.is_finite() && secs > 0.0 {
        if let Some(dt) = Local.timestamp_opt(secs as i64, 0).single() {
            return dt.format("%Y-%m-%d").to_string();
        }
    }
    today_local()
}

// ------------------------------------------------------------------ 导出

fn safe_settings(settings: &Value) -> Value {
    let mut out = Map::new();
    if let Some(src) = settings.as_object() {
        for key in BUNDLE_SAFE_SETTING_KEYS {
            if let Some(value) = src.get(*key) {
                out.insert((*key).to_string(), value.clone());
            }
        }
    }
    Value::Object(out)
}

fn snapshot_parts(conn: &Connection, snapshot: Option<&Value>) -> StoreResult<(Value, Value)> {
    let raw = match snapshot {
        Some(v) => v.clone(),
        None => get_state(conn, SNAPSHOT_STATE_KEY)?.unwrap_or(Value::Null),
    };
    let zrecommend = raw
        .get("zrecommend")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let hot_queries = raw
        .get("zlib_hot_queries")
        .and_then(Value::as_object)
        .cloned()
        .map(Value::Object)
        .unwrap_or_else(|| json!({}));
    Ok((Value::Array(zrecommend), hot_queries))
}

fn export_catalog(conn: &Connection) -> StoreResult<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, author, category, year, publisher, language, extension, \
         rating, filesize, book_id, origin FROM catalog_books ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| {
        let category: String = row.get(3)?;
        let origin: String = row.get(11)?;
        Ok(json!({
            "id": row.get::<_, i64>(0)?,
            "title": row.get::<_, String>(1)?,
            "author": row.get::<_, String>(2)?,
            "category": if category.is_empty() { "其他".to_string() } else { category },
            "year": row.get::<_, String>(4)?,
            "publisher": row.get::<_, String>(5)?,
            "language": row.get::<_, String>(6)?,
            "extension": row.get::<_, String>(7)?,
            "rating": row.get::<_, f64>(8)?,
            "filesize": row.get::<_, String>(9)?,
            "book_id": row.get::<_, String>(10)?,
            "origin": if origin.is_empty() { "library".to_string() } else { origin },
        }))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn export_feedback(conn: &Connection) -> StoreResult<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT title_key, title, verdict, family, created_at FROM feedback \
         ORDER BY created_at DESC, id DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(json!({
            "title_key": row.get::<_, String>(0)?,
            "title": row.get::<_, String>(1)?,
            "verdict": row.get::<_, String>(2)?,
            "family": row.get::<_, String>(3)?,
            "created_at": row.get::<_, f64>(4)?,
        }))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn export_tag_taste(conn: &Connection) -> StoreResult<Vec<Value>> {
    let mut stmt = conn.prepare("SELECT tag_key, alpha, beta FROM tag_taste ORDER BY tag_key")?;
    let rows = stmt.query_map([], |row| {
        Ok(json!({
            "tag_key": row.get::<_, String>(0)?,
            "alpha": row.get::<_, f64>(1)?,
            "beta": row.get::<_, f64>(2)?,
        }))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn export_booklists(conn: &Connection) -> StoreResult<Vec<Value>> {
    let mut stmt =
        conn.prepare("SELECT day, payload FROM booklists ORDER BY day DESC LIMIT 30")?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (day, payload_text) = row?;
        let Ok(payload) = serde_json::from_str::<Value>(&payload_text) else {
            continue;
        };
        let books = payload
            .get("books")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut entry = json!({
            "day": day,
            "count": books.len(),
            "books": books,
        });
        if let Some(pool) = payload.get("pool").and_then(Value::as_array) {
            if !pool.is_empty() {
                entry["pool"] = Value::Array(pool.clone());
            }
        }
        out.push(entry);
    }
    Ok(out)
}

fn export_search_cache(conn: &Connection) -> StoreResult<Vec<Value>> {
    let cutoff = now_secs() - SEARCH_CACHE_DAYS * 86400.0;
    let mut stmt = conn.prepare(
        "SELECT keyword, payload, created_at FROM search_cache ORDER BY created_at DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, f64>(2)?,
        ))
    })?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let (keyword, payload_text, created_at) = row?;
        let keyword = keyword.trim().to_string();
        if keyword.is_empty() || seen.contains(&keyword) || created_at < cutoff {
            continue;
        }
        seen.insert(keyword.clone());
        let Ok(cards) = serde_json::from_str::<Value>(&payload_text) else {
            continue;
        };
        let Some(array) = cards.as_array() else {
            continue;
        };
        if array.is_empty() {
            continue;
        }
        out.push(json!({
            "keyword": keyword,
            "cards": cards,
            "created_at": created_at,
        }));
    }
    Ok(out)
}

fn export_bookshelf(conn: &Connection) -> StoreResult<Vec<Value>> {
    let mut entries = crate::bookshelf::list_bookshelf(
        conn,
        &BookshelfFilter {
            sort: Some("added".to_string()),
            order: Some("asc".to_string()),
            ..Default::default()
        },
    )?;
    entries.sort_by_key(|e| e.id);
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        out.push(serde_json::to_value(entry)?);
    }
    Ok(out)
}

fn export_progress(conn: &Connection) -> StoreResult<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT rp.book_id, b.book_key, rp.chapter_index, rp.chapter_title, rp.page_index, \
         rp.total_pages, rp.percent, rp.locator, rp.updated_at \
         FROM reading_progress rp JOIN bookshelf b ON b.id = rp.book_id \
         ORDER BY rp.book_id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(json!({
            "book_id": row.get::<_, i64>(0)?,
            "book_key": row.get::<_, String>(1)?,
            "chapter_index": row.get::<_, i64>(2)?,
            "chapter_title": row.get::<_, String>(3)?,
            "page_index": row.get::<_, i64>(4)?,
            "total_pages": row.get::<_, i64>(5)?,
            "percent": row.get::<_, f64>(6)?,
            "locator": row.get::<_, String>(7)?,
            "updated_at": row.get::<_, f64>(8)?,
        }))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn export_reading_sessions(conn: &Connection) -> StoreResult<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.book_id, COALESCE(b.book_key, ''), s.started_at, s.ended_at, \
         s.seconds, s.chapter_start, s.chapter_end, s.words, s.percent_start, s.percent_end \
         FROM reading_sessions s LEFT JOIN bookshelf b ON b.id = s.book_id \
         ORDER BY s.id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(json!({
            "id": row.get::<_, i64>(0)?,
            "book_id": row.get::<_, i64>(1)?,
            "book_key": row.get::<_, String>(2)?,
            "started_at": row.get::<_, f64>(3)?,
            "ended_at": row.get::<_, f64>(4)?,
            "seconds": row.get::<_, i64>(5)?,
            "chapter_start": row.get::<_, i64>(6)?,
            "chapter_end": row.get::<_, i64>(7)?,
            "words": row.get::<_, i64>(8)?,
            "percent_start": row.get::<_, f64>(9)?,
            "percent_end": row.get::<_, f64>(10)?,
        }))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 导出成就徽章；老库里没有这张表时返回空数组（不算错）。
fn export_achievements(conn: &Connection) -> StoreResult<Vec<Value>> {
    let mut stmt = conn.prepare("SELECT id, unlocked_at FROM achievements ORDER BY unlocked_at")?;
    let rows = stmt.query_map([], |row| {
        Ok(json!({
            "id": row.get::<_, String>(0)?,
            "unlocked_at": row.get::<_, f64>(1)?,
        }))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn export_sources(conn: &Connection) -> StoreResult<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, group_name, enabled, rule_json, updated_at \
         FROM book_sources ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(json!({
            "id": row.get::<_, String>(0)?,
            "name": row.get::<_, String>(1)?,
            "group_name": row.get::<_, String>(2)?,
            "enabled": row.get::<_, i64>(3)? != 0,
            "rule_json": row.get::<_, String>(4)?,
            "updated_at": row.get::<_, f64>(5)?,
        }))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 构造导出包（不传 `douban_pool`，导出为 `[]`）。
///
/// `settings` 由调用方传入（通常是 `load_settings(conn)`），只导出白名单里的
/// 非机密偏好；`snapshot` 为 `None` 时读取 `door_state` 里的 `catalog_snapshot`。
pub fn build_bundle(
    conn: &Connection,
    settings: &Value,
    snapshot: Option<&Value>,
) -> StoreResult<Value> {
    build_bundle_with_pool(conn, settings, snapshot, None)
}

/// 自动读取当前库的设置与快照构造导出包。
pub fn build_bundle_auto(conn: &Connection) -> StoreResult<Value> {
    let settings = load_settings(conn)?;
    build_bundle(conn, &settings, None)
}

/// 带豆瓣候选池的完整导出。
pub fn build_bundle_with_pool(
    conn: &Connection,
    settings: &Value,
    snapshot: Option<&Value>,
    douban_pool: Option<&Value>,
) -> StoreResult<Value> {
    let (zrecommend, hot_queries) = snapshot_parts(conn, snapshot)?;
    let douban_pool = douban_pool
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let exported_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    Ok(json!({
        "format": BUNDLE_FORMAT,
        "version": env!("CARGO_PKG_VERSION"),
        "exported_at": exported_at,
        "settings": safe_settings(settings),
        "catalog": export_catalog(conn)?,
        "snapshot": {
            "zrecommend": zrecommend,
            "zlib_hot_queries": hot_queries,
        },
        "douban_pool": Value::Array(douban_pool),
        "feedback": export_feedback(conn)?,
        "tag_taste": export_tag_taste(conn)?,
        "booklists": export_booklists(conn)?,
        "search_cache": export_search_cache(conn)?,
        "bookshelf": export_bookshelf(conn)?,
        "progress": export_progress(conn)?,
        "reading_sessions": export_reading_sessions(conn)?,
        "achievements": export_achievements(conn)?,
        "sources": export_sources(conn)?,
    }))
}

// ------------------------------------------------------------------ 导入

fn is_valid_status(status: &str) -> bool {
    VALID_STATUSES.contains(&status)
}

fn resolve_book_id(
    conn: &Connection,
    obj: &Map<String, Value>,
    id_map: &HashMap<i64, i64>,
) -> StoreResult<Option<i64>> {
    if let Some(old_id) = i64_field(obj, "book_id") {
        if let Some(new_id) = id_map.get(&old_id) {
            return Ok(Some(*new_id));
        }
        let exists: Option<i64> = conn
            .query_row("SELECT 1 FROM bookshelf WHERE id = ?1", [old_id], |r| r.get(0))
            .optional()?;
        if exists.is_some() {
            return Ok(Some(old_id));
        }
    }
    let key = {
        let k = str_field(obj, "book_key");
        if k.is_empty() {
            str_field(obj, "key")
        } else {
            k
        }
    };
    if key.is_empty() {
        return Ok(None);
    }
    let id: Option<i64> = conn
        .query_row("SELECT id FROM bookshelf WHERE book_key = ?1", [&key], |r| r.get(0))
        .optional()?;
    Ok(id)
}

struct CatalogRow {
    title: String,
    author: String,
    category: String,
    year: String,
    publisher: String,
    language: String,
    extension: String,
    rating: f64,
    filesize: String,
    book_id: String,
    origin: String,
    dedupe_key: String,
}

fn import_catalog(conn: &Connection, rows: &Value) -> StoreResult<usize> {
    let Some(items) = rows.as_array() else {
        return Ok(0);
    };
    let mut count = 0usize;
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let title = str_field(obj, "title");
        if title.is_empty() {
            continue;
        }
        let dedupe_key = {
            let key = core_key(&title);
            if key.is_empty() {
                title.clone()
            } else {
                key
            }
        };
        let existing_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM catalog_books WHERE dedupe_key = ?1 ORDER BY id LIMIT 1",
                [&dedupe_key],
                |r| r.get(0),
            )
            .optional()?;
        let existing_id = match existing_id {
            Some(id) => Some(id),
            None => conn
                .query_row(
                    "SELECT id FROM catalog_books WHERE title = ?1 ORDER BY id LIMIT 1",
                    [&title],
                    |r| r.get(0),
                )
                .optional()?,
        };

        let incoming = CatalogRow {
            title: title.clone(),
            author: str_field(obj, "author"),
            category: {
                let c = str_field(obj, "category");
                if c.is_empty() {
                    "其他".to_string()
                } else {
                    c
                }
            },
            year: str_field(obj, "year"),
            publisher: str_field(obj, "publisher"),
            language: str_field(obj, "language"),
            extension: str_field(obj, "extension"),
            rating: f64_field(obj, "rating").unwrap_or(0.0),
            filesize: str_field(obj, "filesize"),
            book_id: str_field(obj, "book_id"),
            origin: {
                let o = str_field(obj, "origin");
                if o.is_empty() {
                    "library".to_string()
                } else {
                    o
                }
            },
            dedupe_key: dedupe_key.clone(),
        };

        match existing_id {
            Some(id) => {
                let old = conn.query_row(
                    "SELECT title, author, category, year, publisher, language, extension, \
                     rating, filesize, book_id, origin, dedupe_key FROM catalog_books WHERE id = ?1",
                    [id],
                    |row| {
                        Ok(CatalogRow {
                            title: row.get(0)?,
                            author: row.get(1)?,
                            category: row.get(2)?,
                            year: row.get(3)?,
                            publisher: row.get(4)?,
                            language: row.get(5)?,
                            extension: row.get(6)?,
                            rating: row.get(7)?,
                            filesize: row.get(8)?,
                            book_id: row.get(9)?,
                            origin: row.get(10)?,
                            dedupe_key: row.get(11)?,
                        })
                    },
                )?;
                let pick = |new: &str, old: &str| -> String {
                    if new.is_empty() {
                        old.to_string()
                    } else {
                        new.to_string()
                    }
                };
                let merged = CatalogRow {
                    title: pick(&incoming.title, &old.title),
                    author: pick(&incoming.author, &old.author),
                    category: pick(&incoming.category, &old.category),
                    year: pick(&incoming.year, &old.year),
                    publisher: pick(&incoming.publisher, &old.publisher),
                    language: pick(&incoming.language, &old.language),
                    extension: pick(&incoming.extension, &old.extension),
                    // 只有导出包里带了 rating 才覆盖（缺省 0 不抹掉旧评分）
                    rating: f64_field(obj, "rating").unwrap_or(old.rating),
                    filesize: pick(&incoming.filesize, &old.filesize),
                    book_id: pick(&incoming.book_id, &old.book_id),
                    origin: pick(&incoming.origin, &old.origin),
                    dedupe_key: if old.dedupe_key.is_empty() {
                        dedupe_key
                    } else {
                        old.dedupe_key
                    },
                };
                conn.execute(
                    "UPDATE catalog_books SET title = ?1, author = ?2, category = ?3, year = ?4, \
                     publisher = ?5, language = ?6, extension = ?7, rating = ?8, filesize = ?9, \
                     book_id = ?10, origin = ?11, dedupe_key = ?12 WHERE id = ?13",
                    params![
                        merged.title,
                        merged.author,
                        merged.category,
                        merged.year,
                        merged.publisher,
                        merged.language,
                        merged.extension,
                        merged.rating,
                        merged.filesize,
                        merged.book_id,
                        merged.origin,
                        merged.dedupe_key,
                        id
                    ],
                )?;
            }
            None => {
                conn.execute(
                    "INSERT INTO catalog_books(title, author, category, year, publisher, language, \
                     extension, rating, filesize, book_id, origin, updated_at, dedupe_key) \
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![
                        incoming.title,
                        incoming.author,
                        incoming.category,
                        incoming.year,
                        incoming.publisher,
                        incoming.language,
                        incoming.extension,
                        incoming.rating,
                        incoming.filesize,
                        incoming.book_id,
                        incoming.origin,
                        now_secs(),
                        incoming.dedupe_key
                    ],
                )?;
            }
        }
        count += 1;
    }
    Ok(count)
}

fn import_snapshot(conn: &Connection, snapshot: &Value) -> StoreResult<bool> {
    let Some(obj) = snapshot.as_object() else {
        return Ok(false);
    };
    if obj.is_empty() {
        return Ok(false);
    }
    let mut base = get_state(conn, SNAPSHOT_STATE_KEY)?
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mut changed = false;

    if let Some(arr) = obj.get("zrecommend").and_then(Value::as_array) {
        if !arr.is_empty() {
            base.insert("zrecommend".to_string(), Value::Array(arr.clone()));
            changed = true;
        }
    }
    if let Some(hot) = obj.get("zlib_hot_queries").and_then(Value::as_object) {
        if !hot.is_empty() {
            base.insert("zlib_hot_queries".to_string(), Value::Object(hot.clone()));
            changed = true;
        }
    }
    for key in ["library", "downloads"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            if !arr.is_empty() {
                base.insert(key.to_string(), Value::Array(arr.clone()));
                changed = true;
            }
        }
    }
    if let Some(captured) = obj
        .get("captured_at")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        base.insert("captured_at".to_string(), Value::String(captured.to_string()));
        changed = true;
    }
    if changed {
        set_state(conn, SNAPSHOT_STATE_KEY, &Value::Object(base))?;
    }
    Ok(changed)
}

fn import_feedback(conn: &Connection, rows: &Value) -> StoreResult<usize> {
    let Some(items) = rows.as_array() else {
        return Ok(0);
    };
    let mut count = 0usize;
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let title_key = str_field(obj, "title_key");
        let verdict = str_field(obj, "verdict");
        if title_key.is_empty() || !["like", "dislike"].contains(&verdict.as_str()) {
            continue;
        }
        let title = str_field(obj, "title");
        let family = str_field(obj, "family");
        let created_at = f64_field(obj, "created_at")
            .filter(|t| *t > 0.0)
            .unwrap_or_else(now_secs);
        conn.execute(
            "INSERT INTO feedback(title_key, title, verdict, family, created_at) \
             VALUES(?1, ?2, ?3, ?4, ?5) ON CONFLICT(title_key) DO UPDATE SET \
             title = excluded.title, verdict = excluded.verdict, \
             family = excluded.family, created_at = excluded.created_at",
            params![title_key, title, verdict, family, created_at],
        )?;
        count += 1;
    }
    Ok(count)
}

fn import_tag_taste(conn: &Connection, rows: &Value) -> StoreResult<usize> {
    let Some(items) = rows.as_array() else {
        return Ok(0);
    };
    let mut count = 0usize;
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let tag_key = str_field(obj, "tag_key");
        if tag_key.is_empty() {
            continue;
        }
        let alpha = f64_field(obj, "alpha").unwrap_or(1.0);
        let beta = f64_field(obj, "beta").unwrap_or(1.0);
        let updated_at = f64_field(obj, "updated_at")
            .filter(|t| *t > 0.0)
            .unwrap_or_else(now_secs);
        conn.execute(
            // 重复导入不改 updated_at（bundle 里没有这个时间戳，保持幂等）
            "INSERT INTO tag_taste(tag_key, alpha, beta, updated_at) VALUES(?1, ?2, ?3, ?4) \
             ON CONFLICT(tag_key) DO UPDATE SET alpha = excluded.alpha, beta = excluded.beta",
            params![tag_key, alpha, beta, updated_at],
        )?;
        count += 1;
    }
    Ok(count)
}

fn import_booklists(conn: &Connection, rows: &Value) -> StoreResult<usize> {
    let Some(items) = rows.as_array() else {
        return Ok(0);
    };
    let mut count = 0usize;
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let day = str_field(obj, "day");
        if day.is_empty() {
            continue;
        }
        let books = obj
            .get("books")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let pool = obj
            .get("pool")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let count_books = books.len();
        let created_at = f64_field(obj, "created_at")
            .filter(|t| *t > 0.0)
            .unwrap_or_else(now_secs);
        let payload = json!({
            "day": day,
            "count": count_books,
            "books": books,
            "pool": pool,
        });
        conn.execute(
            // 重复导入保留首次写入的 created_at
            "INSERT INTO booklists(day, count, payload, created_at) VALUES(?1, ?2, ?3, ?4) \
             ON CONFLICT(day) DO UPDATE SET count = excluded.count, payload = excluded.payload",
            params![
                day,
                count_books as i64,
                serde_json::to_string(&payload)?,
                created_at
            ],
        )?;
        count += 1;
    }
    Ok(count)
}

fn import_search_cache(conn: &Connection, rows: &Value) -> StoreResult<usize> {
    let Some(items) = rows.as_array() else {
        return Ok(0);
    };
    let mut count = 0usize;
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let keyword = str_field(obj, "keyword");
        if keyword.is_empty() {
            continue;
        }
        let Some(cards) = obj.get("cards").filter(|v| v.is_array()) else {
            continue;
        };
        let created_at = f64_field(obj, "created_at")
            .filter(|t| *t > 0.0)
            .unwrap_or_else(now_secs);
        let day = {
            let given = str_field(obj, "day");
            if given.is_empty() {
                day_from_unix(created_at)
            } else {
                given
            }
        };
        conn.execute(
            "INSERT INTO search_cache(keyword, day, payload, created_at) VALUES(?1, ?2, ?3, ?4) \
             ON CONFLICT(keyword, day) DO UPDATE SET payload = excluded.payload, \
             created_at = excluded.created_at",
            params![
                keyword,
                day,
                serde_json::to_string(cards)?,
                created_at
            ],
        )?;
        count += 1;
    }
    Ok(count)
}

fn import_bookshelf(conn: &Connection, rows: &Value) -> StoreResult<(usize, HashMap<i64, i64>)> {
    let Some(items) = rows.as_array() else {
        return Ok((0, HashMap::new()));
    };
    let mut count = 0usize;
    let mut id_map: HashMap<i64, i64> = HashMap::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let title = str_field(obj, "title");
        let book_key = {
            let k = str_field(obj, "book_key");
            if k.is_empty() {
                let key = str_field(obj, "key");
                if key.is_empty() {
                    title.clone()
                } else {
                    key
                }
            } else {
                k
            }
        };
        if title.is_empty() || book_key.is_empty() {
            continue;
        }
        let author = str_field(obj, "author");
        let cover = str_field(obj, "cover");
        let category = str_field(obj, "category");
        let family = str_field(obj, "family");
        let format = str_field(obj, "format");
        let file_path = str_field(obj, "file_path");
        let source_id = str_field(obj, "source_id");
        let source_url = str_field(obj, "source_url");
        let group_name = {
            let g = str_field(obj, "group_name");
            let g = if g.is_empty() {
                str_field(obj, "group")
            } else {
                g
            };
            if g.is_empty() {
                DEFAULT_GROUP.to_string()
            } else {
                g
            }
        };
        let raw_status = str_field(obj, "status");
        let status = if is_valid_status(&raw_status) {
            raw_status
        } else {
            "want".to_string()
        };
        let starred = obj
            .get("starred")
            .and_then(crate::json_bool)
            .unwrap_or(false);
        let rating = f64_field(obj, "rating").unwrap_or(0.0);
        let tags = normalize_tags(obj.get("tags").unwrap_or(&Value::Null))
            .unwrap_or_else(|_| "[]".to_string());
        let total_chapters = i64_field(obj, "total_chapters").unwrap_or(0).max(0);
        let current_chapter = i64_field(obj, "current_chapter").unwrap_or(0).max(0);
        let progress = f64_field(obj, "progress")
            .map(|p| p.clamp(0.0, 1.0))
            .unwrap_or(0.0);
        // v3.2 新增列：老备份里没有这些字段时按 0 / 空串导入，不报错。
        let word_count = i64_field(obj, "word_count").unwrap_or(0).max(0);
        let price = f64_field(obj, "price").filter(|p| *p > 0.0 && p.is_finite()).unwrap_or(0.0);
        let price_source = {
            let s = str_field(obj, "price_source");
            if price > 0.0 { s } else { String::new() }
        };
        let now = now_secs();
        let added_at = f64_field(obj, "added_at")
            .filter(|t| *t > 0.0)
            .unwrap_or(now);
        let updated_at = f64_field(obj, "updated_at")
            .filter(|t| *t > 0.0)
            .unwrap_or(added_at);
        let finished_at = if status == "finished" {
            f64_field(obj, "finished_at")
                .filter(|t| *t > 0.0)
                .unwrap_or(updated_at)
        } else {
            0.0
        };

        let existing_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM bookshelf WHERE book_key = ?1",
                [&book_key],
                |r| r.get(0),
            )
            .optional()?;
        let target_id = match existing_id {
            Some(id) => {
                conn.execute(
                    "UPDATE bookshelf SET title = ?1, author = ?2, cover = ?3, category = ?4, \
                     family = ?5, format = ?6, file_path = ?7, source_id = ?8, source_url = ?9, \
                     group_name = ?10, status = ?11, starred = ?12, rating = ?13, tags = ?14, \
                     total_chapters = ?15, current_chapter = ?16, progress = ?17, added_at = ?18, \
                     updated_at = ?19, finished_at = ?20, word_count = ?21, price = ?22, \
                     price_source = ?23 WHERE id = ?24",
                    params![
                        title,
                        author,
                        cover,
                        category,
                        family,
                        format,
                        file_path,
                        source_id,
                        source_url,
                        group_name,
                        status,
                        if starred { 1 } else { 0 },
                        rating,
                        tags,
                        total_chapters,
                        current_chapter,
                        progress,
                        added_at,
                        updated_at,
                        finished_at,
                        word_count,
                        price,
                        price_source,
                        id
                    ],
                )?;
                id
            }
            None => {
                conn.execute(
                    "INSERT INTO bookshelf(book_key, title, author, cover, category, family, \
                     format, file_path, source_id, source_url, group_name, status, starred, \
                     rating, tags, total_chapters, current_chapter, progress, added_at, \
                     updated_at, finished_at, word_count, price, price_source) \
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, \
                     ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)",
                    params![
                        book_key,
                        title,
                        author,
                        cover,
                        category,
                        family,
                        format,
                        file_path,
                        source_id,
                        source_url,
                        group_name,
                        status,
                        if starred { 1 } else { 0 },
                        rating,
                        tags,
                        total_chapters,
                        current_chapter,
                        progress,
                        added_at,
                        updated_at,
                        finished_at,
                        word_count,
                        price,
                        price_source
                    ],
                )?;
                conn.last_insert_rowid()
            }
        };
        conn.execute(
            "INSERT OR IGNORE INTO reading_progress(book_id) VALUES(?1)",
            [target_id],
        )?;
        if let Some(old_id) = i64_field(obj, "id") {
            if old_id > 0 {
                id_map.insert(old_id, target_id);
            }
        }
        count += 1;
    }
    Ok((count, id_map))
}

fn import_progress(
    conn: &Connection,
    rows: &Value,
    id_map: &HashMap<i64, i64>,
) -> StoreResult<usize> {
    let Some(items) = rows.as_array() else {
        return Ok(0);
    };
    let mut count = 0usize;
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(book_id) = resolve_book_id(conn, obj, id_map)? else {
            continue;
        };
        let existing = get_progress(conn, book_id)?.unwrap_or(crate::bookshelf::Progress {
            book_id,
            chapter_index: 0,
            chapter_title: String::new(),
            page_index: 0,
            total_pages: 0,
            percent: 0.0,
            locator: String::new(),
            updated_at: 0.0,
        });
        let chapter_index = i64_field(obj, "chapter_index")
            .unwrap_or(existing.chapter_index)
            .max(0);
        let chapter_title = obj
            .get("chapter_title")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or(existing.chapter_title);
        let page_index = i64_field(obj, "page_index")
            .unwrap_or(existing.page_index)
            .max(0);
        let total_pages = i64_field(obj, "total_pages")
            .unwrap_or(existing.total_pages)
            .max(0);
        let percent = match f64_field(obj, "percent") {
            Some(p) => p.clamp(0.0, 1.0),
            None => existing.percent,
        };
        let locator = obj
            .get("locator")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or(existing.locator);
        let updated_at = f64_field(obj, "updated_at")
            .filter(|t| *t > 0.0)
            .unwrap_or(existing.updated_at);
        let updated_at = if updated_at > 0.0 {
            updated_at
        } else {
            now_secs()
        };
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
                updated_at
            ],
        )?;
        conn.execute(
            "UPDATE bookshelf SET current_chapter = ?1, progress = ?2, \
             updated_at = CASE WHEN updated_at < ?3 THEN ?3 ELSE updated_at END WHERE id = ?4",
            params![chapter_index, percent, updated_at, book_id],
        )?;
        count += 1;
    }
    Ok(count)
}

fn import_reading_sessions(
    conn: &Connection,
    rows: &Value,
    id_map: &HashMap<i64, i64>,
) -> StoreResult<usize> {
    let Some(items) = rows.as_array() else {
        return Ok(0);
    };
    let mut count = 0usize;
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(book_id) = resolve_book_id(conn, obj, id_map)? else {
            continue;
        };
        let Some(started_at) = f64_field(obj, "started_at").filter(|t| *t > 0.0) else {
            continue;
        };
        let ended_at = f64_field(obj, "ended_at").unwrap_or(0.0);
        let seconds = i64_field(obj, "seconds").unwrap_or(0).max(0);
        let chapter_start = i64_field(obj, "chapter_start").unwrap_or(0).max(0);
        let chapter_end = i64_field(obj, "chapter_end").unwrap_or(chapter_start).max(0);
        // v3.2 新增列：老备份缺失按 0 处理（老会话不折算字数）。
        let words = i64_field(obj, "words").unwrap_or(0).max(0);
        let percent_start = f64_field(obj, "percent_start").unwrap_or(0.0).clamp(0.0, 1.0);
        let percent_end = f64_field(obj, "percent_end").unwrap_or(0.0).clamp(0.0, 1.0);
        let dup: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM reading_sessions WHERE book_id = ?1 AND ABS(started_at - ?2) < 0.000001 \
                 AND seconds = ?3 AND chapter_start = ?4 LIMIT 1",
                params![book_id, started_at, seconds, chapter_start],
                |r| r.get(0),
            )
            .optional()?;
        if dup.is_some() {
            continue;
        }
        conn.execute(
            "INSERT INTO reading_sessions(book_id, started_at, ended_at, seconds, chapter_start, \
             chapter_end, words, percent_start, percent_end) \
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                book_id,
                started_at,
                ended_at,
                seconds,
                chapter_start,
                chapter_end,
                words,
                percent_start,
                percent_end
            ],
        )?;
        count += 1;
    }
    Ok(count)
}

/// 导入成就徽章；老备份没有这一项时 `rows` 为空，计 0（不算错）。
fn import_achievements(conn: &Connection, rows: &Value) -> StoreResult<usize> {
    let Some(items) = rows.as_array() else {
        return Ok(0);
    };
    let mut count = 0usize;
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let id = str_field(obj, "id");
        let unlocked_at = f64_field(obj, "unlocked_at").unwrap_or(0.0);
        if id.is_empty() || unlocked_at <= 0.0 {
            continue;
        }
        // `ON CONFLICT DO NOTHING`：本机已解锁的徽章保留原时间，不被导入覆盖。
        conn.execute(
            "INSERT INTO achievements(id, unlocked_at) VALUES(?1, ?2) \
             ON CONFLICT(id) DO NOTHING",
            params![id, unlocked_at],
        )?;
        count += 1;
    }
    Ok(count)
}

fn import_sources(conn: &Connection, rows: &Value) -> StoreResult<usize> {
    let Some(items) = rows.as_array() else {
        return Ok(0);
    };
    let mut count = 0usize;
    for item in items {
        let parsed;
        let source_value = match item {
            Value::String(s) => match serde_json::from_str::<Value>(s) {
                Ok(v) => {
                    parsed = v;
                    &parsed
                }
                Err(_) => continue,
            },
            other => other,
        };
        let Some(source) = source_from_value(source_value) else {
            continue;
        };
        let updated_at = if source.updated_at > 0.0 {
            source.updated_at
        } else {
            now_secs()
        };
        conn.execute(
            "INSERT INTO book_sources(id, name, group_name, enabled, rule_json, updated_at) \
             VALUES(?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(id) DO UPDATE SET \
             name = excluded.name, group_name = excluded.group_name, \
             enabled = excluded.enabled, rule_json = excluded.rule_json, \
             updated_at = excluded.updated_at",
            params![
                source.id,
                source.name,
                source.group_name,
                if source.enabled { 1 } else { 0 },
                source.rule_json,
                updated_at
            ],
        )?;
        count += 1;
    }
    Ok(count)
}

/// 导入导出包（幂等）。
///
/// 支持 v2 `daily-books-bundle-v1`（无 v3 字段时对应块计 0）与 v3 扩展：
/// `settings`、`catalog`、`snapshot`、`feedback`、`tag_taste`、`booklists`、
/// `search_cache`、`bookshelf`、`progress`、`reading_sessions`、`achievements`、`sources`。
/// 老备份缺 `word_count` / `price` / `words` / `achievements` 等块时按默认值处理，不报错。
/// 所有写入在单个 SAVEPOINT 内，任一步失败整体回滚。
pub fn import_bundle(conn: &Connection, bundle: &Value) -> StoreResult<ImportCounts> {
    let root = bundle
        .as_object()
        .ok_or_else(|| StoreError::Invalid("导出包必须是 JSON 对象".to_string()))?;
    // 容错：也接受 `{"bundle": {...}}` 外壳。
    let root = match root.get("bundle").and_then(Value::as_object) {
        Some(inner) if !root.contains_key("catalog") && !root.contains_key("settings") => inner,
        _ => root,
    };

    with_savepoint(conn, |conn| {
        let mut counts = ImportCounts::default();

        if let Some(settings) = root.get("settings").filter(|v| v.is_object()) {
            // 与导出对称：只接受白名单里的非机密偏好，忽略 provider 引用 / 路径 / 机密键
            let filtered = safe_settings(settings);
            save_settings(conn, &filtered)?;
            counts.settings = 1;
        }
        if let Some(catalog) = root.get("catalog") {
            counts.catalog = import_catalog(conn, catalog)?;
        }
        if let Some(snapshot) = root.get("snapshot") {
            if import_snapshot(conn, snapshot)? {
                counts.snapshot = 1;
            }
        }
        if let Some(feedback) = root.get("feedback") {
            counts.feedback = import_feedback(conn, feedback)?;
        }
        if let Some(taste) = root.get("tag_taste") {
            counts.tag_taste = import_tag_taste(conn, taste)?;
        }
        if let Some(booklists) = root.get("booklists") {
            counts.booklists = import_booklists(conn, booklists)?;
        }
        if let Some(search_cache) = root.get("search_cache") {
            counts.search_cache = import_search_cache(conn, search_cache)?;
        }

        let (bookshelf_count, id_map) = match root.get("bookshelf") {
            Some(rows) => import_bookshelf(conn, rows)?,
            None => (0, HashMap::new()),
        };
        counts.bookshelf = bookshelf_count;

        if let Some(progress) = root
            .get("progress")
            .or_else(|| root.get("reading_progress"))
        {
            counts.progress = import_progress(conn, progress, &id_map)?;
        }
        if let Some(sessions) = root
            .get("reading_sessions")
            .or_else(|| root.get("sessions"))
        {
            counts.reading_sessions = import_reading_sessions(conn, sessions, &id_map)?;
        }
        if let Some(achievements) = root.get("achievements") {
            counts.achievements = import_achievements(conn, achievements)?;
        }
        if let Some(sources) = root.get("sources") {
            counts.sources = import_sources(conn, sources)?;
        }
        Ok(counts)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_settings_filters_whitelist() {
        let settings = json!({
            "book_count": 12,
            "theme": "dark",
            "llm_provider_id": "1",
            "admin_password_hash": "hash",
            "session_secret": "secret",
            "webdav_url": "https://webdav.example",
            "download_dir": "/tmp/x",
            "evil": 1
        });
        let out = safe_settings(&settings);
        let obj = out.as_object().unwrap();
        assert_eq!(obj.len(), 2);
        assert_eq!(obj["book_count"], 12);
        assert_eq!(obj["theme"], "dark");
        for k in [
            "llm_provider_id",
            "admin_password_hash",
            "session_secret",
            "webdav_url",
            "download_dir",
            "evil",
        ] {
            assert!(!obj.contains_key(k), "{k} 不应导出");
        }
    }

    #[test]
    fn day_from_unix_formats_local_date() {
        let d = day_from_unix(1_700_000_000.0);
        assert_eq!(d.len(), 10);
        assert_eq!(&d[4..5], "-");
        assert_eq!(day_from_unix(0.0), today_local());
    }

    /// v3.2 新列随导出包往返：字数 / 书价 / 会话字数 / 成就徽章；老备份缺这些块也能导。
    #[test]
    fn bundle_roundtrip_carries_v32_columns() {
        let conn = crate::in_memory().unwrap();
        let input = crate::bookshelf::NewBookshelfBook {
            title: "三体".into(),
            word_count: 880_000,
            price: 45.0,
            price_source: "dangdang".into(),
            ..Default::default()
        };
        let entry = crate::bookshelf::add_book(&conn, &input).unwrap();
        let session_id = crate::bookshelf::start_session(&conn, entry.id, 0).unwrap();
        crate::bookshelf::end_session(&conn, session_id, 0, 600).unwrap();
        conn.execute("INSERT INTO achievements(id, unlocked_at) VALUES('books_1', 100.0)", [])
            .unwrap();

        let bundle = build_bundle_auto(&conn).unwrap();
        let book = bundle["bookshelf"][0].clone();
        assert_eq!(book["word_count"], 880_000, "字数应导出：{book}");
        assert_eq!(book["price"], 45.0, "书价应导出：{book}");
        assert_eq!(book["price_source"], "dangdang", "书价来源应导出：{book}");
        assert_eq!(bundle["reading_sessions"][0]["words"], 0, "会话字数应导出：{bundle}");
        assert_eq!(bundle["achievements"][0]["id"], "books_1", "成就应导出：{bundle}");

        // 导入到另一个库：新列应原样还原。
        let conn2 = crate::in_memory().unwrap();
        let counts = import_bundle(&conn2, &bundle).unwrap();
        assert_eq!(counts.achievements, 1, "应导入 1 枚成就");
        let entry2 = crate::bookshelf::get_by_key(&conn2, "三体").unwrap().expect("应导入书架");
        assert_eq!(entry2.word_count, 880_000, "导入后字数应还原");
        assert_eq!(entry2.price, 45.0, "导入后书价应还原");
        assert_eq!(entry2.price_source, "dangdang", "导入后来源应还原");

        // 老备份：完全没有 v3.2 字段 → 按默认值导入，不报错。
        let legacy = json!({
            "format": BUNDLE_FORMAT,
            "bookshelf": [{
                "book_key": "旧书",
                "title": "旧书",
                "status": "want",
                "added_at": 1.0
            }],
            "reading_sessions": [{
                "book_key": "旧书",
                "started_at": 1.0,
                "seconds": 60
            }]
        });
        let conn3 = crate::in_memory().unwrap();
        let counts3 = import_bundle(&conn3, &legacy).unwrap();
        assert_eq!(counts3.achievements, 0, "老备份无成就块应计 0");
        let legacy_entry = crate::bookshelf::get_by_key(&conn3, "旧书")
            .unwrap()
            .expect("老备份书应能导入");
        assert_eq!(legacy_entry.word_count, 0, "老备份缺字数应按 0 导入");
        assert_eq!(legacy_entry.price, 0.0, "老备份缺书价应按 0 导入");
    }
}

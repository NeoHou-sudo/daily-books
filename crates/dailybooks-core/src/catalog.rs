//! 线上书库目录：Z-Library 快照导入、标签聚合、检索与统计。
//!
//! 逐条对齐 `backend/app/services/catalog.py`。数据落在 `catalog_books` 表
//! （`origin="library"` 表示线上书库，`origin="downloads"` 表示下载历史）。
//! 推荐模块通过 [`snapshot`] 读取原始快照（Z-Recommend / 热门搜索等非书库
//! 元数据存在 `door_state` 的 `catalog_snapshot` 键里），书库与下载历史则直接
//! 查表，因此两边看到的是同一份数据。

use crate::model::{
    BookSeed, CatalogBook, CatalogSearchResult, CatalogStats, FormatCount, LibrarySeedRow,
    Snapshot, TagCount,
};
use crate::taxonomy::{
    category_title, clean_author, clean_text, core_key, display_title, primary_category, year_of,
    HIDDEN_CATEGORIES,
};
use chrono::{Local, TimeZone};
use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Z-Library 入口拿不到时的兜底域名（官方域名会变动，door 模块正常时不会用到）。
pub const DEFAULT_ZLIB_BASE: &str = "https://z-lib.by";
/// 原始快照（Z-Recommend、热门搜索、下载历史、采集时间）在 door_state 里的键。
pub const SNAPSHOT_KEY: &str = "catalog_snapshot";

const ORIGIN_LIBRARY: &str = "library";
const ORIGIN_DOWNLOADS: &str = "downloads";

// ------------------------------------------------------------------ 小工具

/// 拼出 Z-Library 搜索直达地址（使用内置默认入口）。
pub fn zlib_url_default(title: &str) -> String {
    zlib_url_with(title, DEFAULT_ZLIB_BASE)
}

/// 用已解析好的入口拼地址（列表场景避免每本书都探一次入口）。
///
/// 与 Python `_url_with()` 一致：`{base}/s/{quote(title)}?`，`base` 原样拼接。
pub fn zlib_url_with(title: &str, base: &str) -> String {
    format!("{base}/s/{}?", urlencoding::encode(title))
}

/// 快照导入结果：新入库条数与跳过条数（已存在 / 空标题）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ImportResult {
    pub imported: usize,
    pub skipped: usize,
}

// ------------------------------------------------------------------ JSON / SQLite 值转换

/// Python 式真值判断（`if item.get("x") or ...` 里的语义）。
fn py_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python `str(v or "")` 的近似：字符串原样、数字转文本、null/其它为空。
fn as_text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(true)) => "True".to_string(),
        Some(Value::Bool(false)) => "False".to_string(),
        _ => String::new(),
    }
}

/// Python `item.get("a") or item.get("b") or ""`：按顺序取第一个真值并转文本。
fn py_or_text(map: &Map<String, Value>, keys: &[&str]) -> String {
    for key in keys {
        if let Some(v) = map.get(*key) {
            if py_truthy(v) {
                return as_text(Some(v));
            }
        }
    }
    String::new()
}

/// Python `float(v or 0)`：数字、数字字符串、布尔都可解析，失败按 0。
fn as_f64(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(0.0),
        Some(Value::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        _ => 0.0,
    }
}

/// 条目里的评分：返回值 + 「原始值是否为真」（对齐 Python `item.get("rating")` 的条件）。
fn item_rating_parts(item: &Map<String, Value>) -> (f64, bool) {
    match item.get("rating") {
        Some(v) if py_truthy(v) => (as_f64(Some(v)), true),
        _ => (0.0, false),
    }
}

fn valref_text(v: ValueRef<'_>) -> String {
    match v {
        ValueRef::Null => String::new(),
        ValueRef::Integer(i) => i.to_string(),
        ValueRef::Real(f) => f.to_string(),
        ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        ValueRef::Blob(_) => String::new(),
    }
}

fn valref_f64(v: ValueRef<'_>) -> f64 {
    match v {
        ValueRef::Integer(i) => i as f64,
        ValueRef::Real(f) => f,
        ValueRef::Text(bytes) => String::from_utf8_lossy(bytes)
            .trim()
            .parse::<f64>()
            .unwrap_or(0.0),
        _ => 0.0,
    }
}

fn valref_i64(v: ValueRef<'_>) -> i64 {
    match v {
        ValueRef::Integer(i) => i,
        ValueRef::Real(f) => f as i64,
        ValueRef::Text(bytes) => String::from_utf8_lossy(bytes)
            .trim()
            .parse::<i64>()
            .unwrap_or(0),
        _ => 0,
    }
}

fn row_str(row: &rusqlite::Row<'_>, name: &str) -> rusqlite::Result<String> {
    Ok(valref_text(row.get_ref(name)?))
}

fn row_f64(row: &rusqlite::Row<'_>, name: &str) -> rusqlite::Result<f64> {
    Ok(valref_f64(row.get_ref(name)?))
}

fn row_i64(row: &rusqlite::Row<'_>, name: &str) -> rusqlite::Result<i64> {
    Ok(valref_i64(row.get_ref(name)?))
}

fn now_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 把 Unix 秒转成本地时间字符串 `%Y-%m-%d %H:%M:%S`（对齐 Python `time.strftime`）。
fn format_local_timestamp(ts: f64) -> String {
    if !ts.is_finite() {
        return String::new();
    }
    let secs = ts.floor() as i64;
    let nanos = (((ts - secs as f64) * 1_000_000_000.0).round() as u32).min(999_999_999);
    match Local.timestamp_opt(secs, nanos) {
        chrono::LocalResult::Single(dt) => dt.format("%Y-%m-%d %H:%M:%S").to_string(),
        _ => String::new(),
    }
}

// ------------------------------------------------------------------ door_state 读写

fn get_door_state(conn: &Connection, key: &str) -> rusqlite::Result<Option<Value>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM door_state WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|text| serde_json::from_str::<Value>(&text).ok()))
}

fn set_door_state(conn: &Connection, key: &str, value: &Value) -> rusqlite::Result<()> {
    let text = serde_json::to_string(value)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    conn.execute(
        "INSERT INTO door_state(key, value) VALUES(?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, text],
    )?;
    Ok(())
}

// ------------------------------------------------------------------ 导入

/// 已入库 / 同批待插入条目的统一表示。
#[derive(Debug, Clone)]
struct Entry {
    id: Option<i64>,
    title: String,
    author: String,
    category: String,
    year: String,
    publisher: String,
    language: String,
    extension: String,
    rating: f64,
    filesize: String,
    cover: String,
    book_id: String,
    origin: String,
    dedupe_key: String,
    /// 同批待插入行在 `inserted` 里的下标；已入库行为 None。
    pending: Option<usize>,
}

/// 只补空字段：已入库行 + 新快照条目，不覆盖已有值。
fn fill_missing(existing: &Entry, item: &Map<String, Value>, author: &str) -> Entry {
    let mut merged = existing.clone();
    let pairs: [(&str, String); 8] = [
        ("author", author.to_string()),
        ("year", year_of(&as_text(item.get("year")))),
        ("publisher", clean_text(&as_text(item.get("publisher")))),
        ("language", clean_text(&as_text(item.get("language")))),
        ("extension", clean_text(&as_text(item.get("extension")))),
        ("filesize", clean_text(&as_text(item.get("filesize")))),
        ("cover", clean_text(&as_text(item.get("cover")))),
        (
            "book_id",
            clean_text(&py_or_text(item, &["book_id", "zlib_id"])),
        ),
    ];
    for (field, value) in pairs {
        let slot: &mut String = match field {
            "author" => &mut merged.author,
            "year" => &mut merged.year,
            "publisher" => &mut merged.publisher,
            "language" => &mut merged.language,
            "extension" => &mut merged.extension,
            "filesize" => &mut merged.filesize,
            "cover" => &mut merged.cover,
            "book_id" => &mut merged.book_id,
            _ => continue,
        };
        // Python: if not str(merged.get(field) or "").strip() and value: merged[field] = value
        if slot.trim().is_empty() && !value.is_empty() {
            *slot = value;
        }
    }
    // Python: if not float(merged.get("rating") or 0) and item.get("rating"): ...
    if merged.rating == 0.0 {
        let (rating, truthy) = item_rating_parts(item);
        if truthy {
            merged.rating = rating;
        }
    }
    merged
}

/// 把合并结果写回同批待插入的行（只补空字段）。
fn merge_into_pending(row: &mut Entry, merged: &Entry) {
    fn fill_if_empty(dst: &mut String, src: &str) {
        if dst.is_empty() && !src.is_empty() {
            *dst = src.to_string();
        }
    }
    // 对应 Python `_INSERT_FIELDS` 中除 origin / updated_at / dedupe_key 外的字段。
    fill_if_empty(&mut row.title, &merged.title);
    fill_if_empty(&mut row.author, &merged.author);
    fill_if_empty(&mut row.category, &merged.category);
    fill_if_empty(&mut row.year, &merged.year);
    fill_if_empty(&mut row.publisher, &merged.publisher);
    fill_if_empty(&mut row.language, &merged.language);
    fill_if_empty(&mut row.extension, &merged.extension);
    fill_if_empty(&mut row.filesize, &merged.filesize);
    fill_if_empty(&mut row.cover, &merged.cover);
    fill_if_empty(&mut row.book_id, &merged.book_id);
    if row.rating == 0.0 && merged.rating != 0.0 {
        row.rating = merged.rating;
    }
}

/// 已入库行需要 UPDATE 的字段（值与现有值不同的部分）。
fn changed_fields(merged: &Entry, existing: &Entry) -> Vec<(&'static str, SqlValue)> {
    let mut out: Vec<(&'static str, SqlValue)> = Vec::new();
    if merged.author != existing.author {
        out.push(("author", SqlValue::Text(merged.author.clone())));
    }
    if merged.year != existing.year {
        out.push(("year", SqlValue::Text(merged.year.clone())));
    }
    if merged.publisher != existing.publisher {
        out.push(("publisher", SqlValue::Text(merged.publisher.clone())));
    }
    if merged.language != existing.language {
        out.push(("language", SqlValue::Text(merged.language.clone())));
    }
    if merged.extension != existing.extension {
        out.push(("extension", SqlValue::Text(merged.extension.clone())));
    }
    if merged.filesize != existing.filesize {
        out.push(("filesize", SqlValue::Text(merged.filesize.clone())));
    }
    if merged.cover != existing.cover {
        out.push(("cover", SqlValue::Text(merged.cover.clone())));
    }
    if merged.book_id != existing.book_id {
        out.push(("book_id", SqlValue::Text(merged.book_id.clone())));
    }
    if merged.rating != existing.rating {
        out.push(("rating", SqlValue::Real(merged.rating)));
    }
    out
}

/// 已入库条目索引：`dedupe_key -> Entry`。同一键已有 library 行时优先用它承载后续合并。
fn existing_index(conn: &Connection) -> rusqlite::Result<HashMap<String, Entry>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, author, category, year, publisher, language, extension, \
         rating, filesize, cover, book_id, origin, dedupe_key FROM catalog_books ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| -> rusqlite::Result<Entry> {
        Ok(Entry {
            id: Some(row_i64(row, "id")?),
            title: row_str(row, "title")?,
            author: row_str(row, "author")?,
            category: row_str(row, "category")?,
            year: row_str(row, "year")?,
            publisher: row_str(row, "publisher")?,
            language: row_str(row, "language")?,
            extension: row_str(row, "extension")?,
            rating: row_f64(row, "rating")?,
            filesize: row_str(row, "filesize")?,
            cover: row_str(row, "cover")?,
            book_id: row_str(row, "book_id")?,
            origin: row_str(row, "origin")?,
            dedupe_key: row_str(row, "dedupe_key")?,
            pending: None,
        })
    })?;
    let mut index: HashMap<String, Entry> = HashMap::new();
    for row in rows {
        let row = row?;
        let key = if !row.dedupe_key.is_empty() {
            row.dedupe_key.clone()
        } else {
            core_key(&row.title)
        };
        if key.is_empty() {
            continue;
        }
        let replace = match index.get(&key) {
            None => true,
            Some(current) => current.origin != ORIGIN_LIBRARY && row.origin == ORIGIN_LIBRARY,
        };
        if replace {
            let mut item = row;
            item.dedupe_key = key.clone();
            index.insert(key, item);
        }
    }
    Ok(index)
}

struct ImportState<'a> {
    hints: &'a HashMap<String, String>,
    index: HashMap<String, Entry>,
    inserted: Vec<Entry>,
    updated: Vec<(i64, Vec<(&'static str, SqlValue)>)>,
    skipped: usize,
}

/// 把一个快照条目排队：去重、合并空字段、或准备插入。
fn queue_item(item: &Map<String, Value>, origin: &str, state: &mut ImportState<'_>) {
    let title = clean_text(&as_text(item.get("title")));
    if title.is_empty() {
        state.skipped += 1;
        return;
    }
    let key = core_key(&title);
    if key.is_empty() {
        state.skipped += 1;
        return;
    }
    let author = {
        let cleaned = clean_author(&as_text(item.get("author")));
        if cleaned.is_empty() {
            state.hints.get(&key).cloned().unwrap_or_default()
        } else {
            cleaned
        }
    };

    if let Some(existing) = state.index.get(&key).cloned() {
        state.skipped += 1;
        let merged = fill_missing(&existing, item, &author);
        if existing.id.is_none() {
            // 同一批里刚排队、还没写入的行：直接改待插入的数据
            if let Some(idx) = existing.pending {
                let mut row = state.inserted[idx].clone();
                merge_into_pending(&mut row, &merged);
                state.inserted[idx] = row.clone();
                state.index.insert(key, row);
            } else {
                state.index.insert(key, merged);
            }
            return;
        }
        let changed = changed_fields(&merged, &existing);
        if !changed.is_empty() {
            state.updated.push((existing.id.unwrap_or(0), changed));
            state.index.insert(key, merged);
        }
        return;
    }

    // 分类只看书名：作者名会把书带偏（例如《三体》作者「刘慈欣」命中经典文学规则，
    // 就会被误判成文学）。书名判不出类别时才用作者兜底。
    let mut category = primary_category(&category_title(&title));
    if category == "其他" && !author.is_empty() {
        category = primary_category(&format!("{title} {author}"));
    }

    let row = Entry {
        id: None,
        title: display_title(&title),
        author,
        category,
        year: year_of(&as_text(item.get("year"))),
        publisher: clean_text(&as_text(item.get("publisher"))),
        language: clean_text(&as_text(item.get("language"))),
        extension: clean_text(&as_text(item.get("extension"))),
        rating: as_f64(item.get("rating")),
        filesize: clean_text(&as_text(item.get("filesize"))),
        cover: clean_text(&as_text(item.get("cover"))),
        book_id: clean_text(&py_or_text(item, &["book_id", "zlib_id"])),
        origin: origin.to_string(),
        dedupe_key: key.clone(),
        pending: Some(state.inserted.len()),
    };
    state.inserted.push(row.clone());
    state.index.insert(key, row);
}

/// 快照里其它条目（Z-Recommend / 热门搜索）提供的作者，用于补下载记录的空作者。
fn merge_author_hints<'a>(items: impl Iterator<Item = &'a Value>) -> HashMap<String, String> {
    let mut hints: HashMap<String, String> = HashMap::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let key = core_key(&as_text(obj.get("title")));
        let author = clean_author(&as_text(obj.get("author")));
        if !key.is_empty() && !author.is_empty() {
            hints.entry(key).or_insert(author);
        }
    }
    hints
}

/// 快照里的 Z-Library 热门搜索条目（`zlib_hot_queries` 下所有列表里的对象）。
fn iter_hot_items<'a>(meta: &'a Snapshot) -> impl Iterator<Item = &'a Value> {
    meta.zlib_hot_queries
        .values()
        .flatten()
        .filter(|item| item.is_object())
}

/// 把 Z-Library 线上书库元数据写进 `catalog_books`，返回 `{imported, skipped}`。
///
/// 按 `core_key(title)` 去重：同一本书的不同版本/册数、已入库的条目都算 skipped。
/// 下载历史以 `origin="downloads"` 一并入库，供目录检索使用。
/// `snapshot_meta` 可传完整快照（含 Z-Recommend / 热门搜索），供推荐模块使用。
pub fn import_snapshot(
    conn: &Connection,
    library: &[Value],
    downloads: &[Value],
    snapshot_meta: Option<&Snapshot>,
) -> rusqlite::Result<ImportResult> {
    crate::schema::init(conn)?;
    // 清理历史遗留的模板占位卡片（旧版本把 `${book.title}` 这类串当成书写进了书库）。
    let _ = conn.execute(
        "DELETE FROM catalog_books WHERE title LIKE '%${%'",
        [],
    );

    let library: Vec<Value> = library
        .iter()
        .filter(|item| item.is_object())
        .cloned()
        .collect();
    let downloads: Vec<Value> = downloads
        .iter()
        .filter(|item| item.is_object())
        .cloned()
        .collect();

    let hints = match snapshot_meta {
        Some(meta) => {
            let recommend = meta.zrecommend.iter().filter(|item| item.is_object());
            merge_author_hints(recommend.chain(iter_hot_items(meta)))
        }
        None => HashMap::new(),
    };
    let now = now_seconds();

    let mut state = ImportState {
        hints: &hints,
        index: existing_index(conn)?,
        inserted: Vec::new(),
        updated: Vec::new(),
        skipped: 0,
    };

    for item in &library {
        if let Some(obj) = item.as_object() {
            queue_item(obj, ORIGIN_LIBRARY, &mut state);
        }
    }
    for item in &downloads {
        if let Some(obj) = item.as_object() {
            queue_item(obj, ORIGIN_DOWNLOADS, &mut state);
        }
    }

    for row in &state.inserted {
        conn.execute(
            "INSERT INTO catalog_books \
             (title, author, category, year, publisher, language, extension, rating, \
              filesize, cover, book_id, origin, updated_at, dedupe_key) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                row.title,
                row.author,
                row.category,
                row.year,
                row.publisher,
                row.language,
                row.extension,
                row.rating,
                row.filesize,
                row.cover,
                row.book_id,
                row.origin,
                now,
                row.dedupe_key,
            ],
        )?;
    }

    for (id, changed) in &state.updated {
        let assignments = changed
            .iter()
            .map(|(name, _)| format!("{name} = ?"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut vals: Vec<SqlValue> = changed.iter().map(|(_, v)| v.clone()).collect();
        vals.push(SqlValue::Real(now));
        vals.push(SqlValue::Integer(*id));
        conn.execute(
            &format!("UPDATE catalog_books SET {assignments}, updated_at = ? WHERE id = ?"),
            params_from_iter(vals),
        )?;
    }

    let imported = state.inserted.len();
    let skipped = state.skipped;

    let meta_to_save = match snapshot_meta {
        Some(meta) => meta.clone(),
        None => Snapshot {
            library,
            downloads,
            ..Default::default()
        },
    };
    save_snapshot_meta(conn, &meta_to_save)?;

    Ok(ImportResult { imported, skipped })
}

/// 记下导入时间和原始快照（推荐模块要用 Z-Recommend / 热门搜索）。
///
/// 入参是完整快照；不认识的键忽略；库表里已有的数据不受影响。
/// 新的 zrecommend / zlib_hot_queries 为空时保留旧值（与 Python 一致）。
pub fn save_snapshot_meta(conn: &Connection, snapshot: &Snapshot) -> rusqlite::Result<()> {
    let previous: Map<String, Value> = match get_door_state(conn, SNAPSHOT_KEY)? {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let captured_at = if snapshot.captured_at.is_empty() {
        Local::now().format("%Y-%m-%dT%H:%M:%S%z").to_string()
    } else {
        snapshot.captured_at.clone()
    };
    let library: Vec<Value> = snapshot
        .library
        .iter()
        .filter(|item| item.is_object())
        .cloned()
        .collect();
    let downloads: Vec<Value> = snapshot
        .downloads
        .iter()
        .filter(|item| item.is_object())
        .cloned()
        .collect();
    let zrecommend: Vec<Value> = snapshot
        .zrecommend
        .iter()
        .filter(|item| item.is_object())
        .cloned()
        .collect();
    let stored_zrecommend = if zrecommend.is_empty() {
        previous
            .get("zrecommend")
            .cloned()
            .unwrap_or_else(|| json!([]))
    } else {
        Value::Array(zrecommend)
    };
    let stored_hot = if snapshot.zlib_hot_queries.is_empty() {
        previous
            .get("zlib_hot_queries")
            .cloned()
            .unwrap_or_else(|| json!({}))
    } else {
        let mut obj = Map::new();
        for (key, items) in &snapshot.zlib_hot_queries {
            obj.insert(key.clone(), Value::Array(items.clone()));
        }
        Value::Object(obj)
    };
    let stored = json!({
        "captured_at": captured_at,
        "library": library,
        "downloads": downloads,
        "zrecommend": stored_zrecommend,
        "zlib_hot_queries": stored_hot,
    });
    set_door_state(conn, SNAPSHOT_KEY, &stored)
}

/// 读回原始快照；没有导入过时返回空壳（不报错）。
pub fn snapshot(conn: &Connection) -> rusqlite::Result<Snapshot> {
    let data = match get_door_state(conn, SNAPSHOT_KEY)? {
        Some(Value::Object(map)) => map,
        _ => return Ok(Snapshot::default()),
    };
    let captured_at = match data.get("captured_at") {
        Some(Value::String(s)) => s.clone(),
        Some(v) if !v.is_null() => as_text(Some(v)),
        _ => String::new(),
    };
    let as_list = |key: &str| -> Vec<Value> {
        data.get(key)
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
    };
    let library = as_list("library");
    let downloads = as_list("downloads");
    let zrecommend = as_list("zrecommend");
    let mut zlib_hot_queries: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    if let Some(Value::Object(map)) = data.get("zlib_hot_queries") {
        for (key, value) in map {
            if let Some(items) = value.as_array() {
                zlib_hot_queries.insert(key.clone(), items.clone());
            }
        }
    }
    Ok(Snapshot {
        captured_at,
        library,
        downloads,
        zrecommend,
        zlib_hot_queries,
    })
}

/// 清掉公开推荐快照（退出登录时用；书库 / 下载历史的目录行由调用方另外删）。
pub fn clear_snapshot(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM door_state WHERE key = ?1",
        params![SNAPSHOT_KEY],
    )?;
    Ok(())
}

/// 按来源删除目录行，返回删除条数（退出登录清 Z-Library 派生数据用）。
pub fn delete_catalog_by_origins(conn: &Connection, origins: &[&str]) -> rusqlite::Result<usize> {
    if origins.is_empty() {
        return Ok(0);
    }
    let marks = vec!["?"; origins.len()].join(",");
    let sql = format!("DELETE FROM catalog_books WHERE origin IN ({marks})");
    conn.execute(&sql, params_from_iter(origins.iter()))
}

/// 某 origin 下已入库的书（title/author）。
fn rows_by_origin(conn: &Connection, origin: &str) -> rusqlite::Result<Vec<BookSeed>> {
    let mut stmt = conn.prepare("SELECT title, author FROM catalog_books WHERE origin = ?1")?;
    let rows = stmt.query_map([origin], |row| {
        Ok(BookSeed {
            title: row_str(row, "title")?,
            author: row_str(row, "author")?,
        })
    })?;
    rows.collect()
}

/// 书库里已有的书（title/author），供推荐模块排除「已拥有」。
pub fn library_rows(conn: &Connection) -> rusqlite::Result<Vec<BookSeed>> {
    rows_by_origin(conn, ORIGIN_LIBRARY)
}

/// 书库里带 `book_id` 的书（v3.5 AC1：拿 id 当 Z-Recommend 的种子）。
pub fn library_seed_rows(conn: &Connection) -> rusqlite::Result<Vec<LibrarySeedRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT title, author, book_id, rating FROM catalog_books WHERE origin = '{ORIGIN_LIBRARY}' \
         ORDER BY rating DESC, id DESC"
    ))?;
    let rows = stmt.query_map([], |row| {
        Ok(LibrarySeedRow {
            title: row_str(row, "title")?,
            author: row_str(row, "author")?,
            book_id: row_str(row, "book_id")?,
            rating: row_f64(row, "rating")?,
        })
    })?;
    rows.collect()
}

/// 下载历史里的书（title/author），同样用于排除「已拥有」。
///
/// 同一本书既在书库又在下载历史时，导入阶段会合并成 library 一行，
/// 这里用快照里的下载标题补齐，保证「下载过」也算已拥有。
pub fn snapshot_downloads(conn: &Connection) -> rusqlite::Result<Vec<BookSeed>> {
    let mut out = rows_by_origin(conn, ORIGIN_DOWNLOADS)?;
    let mut seen: HashSet<String> = out.iter().map(|item| core_key(&item.title)).collect();
    for item in &snapshot(conn)?.downloads {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let title = clean_text(&as_text(obj.get("title")));
        let key = core_key(&title);
        if !title.is_empty() && !key.is_empty() && !seen.contains(&key) {
            seen.insert(key);
            out.push(BookSeed {
                title,
                author: clean_author(&as_text(obj.get("author"))),
            });
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ 标签 / 检索 / 统计

/// 按分类聚合的标签列表，数量降序、同名按 tag 升序，末尾追加「全部」。
///
/// 与旧项目一致：`HIDDEN_CATEGORIES`（成人向加料）不出现在公开标签里，
/// 「全部」也只统计可见分类，保证标签数量之和与列表分页总数一致。
pub fn tags(conn: &Connection) -> rusqlite::Result<Vec<TagCount>> {
    let mut stmt = conn.prepare(
        "SELECT category, COUNT(*) AS n FROM catalog_books \
         GROUP BY category ORDER BY n DESC, category",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((row_str(row, "category")?, row_i64(row, "n")?))
    })?;
    let mut items: Vec<TagCount> = Vec::new();
    for row in rows {
        let (category, count) = row?;
        if HIDDEN_CATEGORIES.contains(&category.as_str()) {
            continue;
        }
        let tag = if category.is_empty() {
            "其他".to_string()
        } else {
            category
        };
        items.push(TagCount { tag, count });
    }
    let total: i64 = items.iter().map(|item| item.count).sum();
    items.push(TagCount {
        tag: "全部".to_string(),
        count: total,
    });
    Ok(items)
}

/// 按格式聚合的格式列表，数量降序再按 ext 升序，末尾追加「全部」（`ext: ""`）。
///
/// 只统计 `extension` 非空且不在禁用列表里的格式；「全部」数量等于这些
/// 可见格式的数量之和（与 `tags()` 的口径一致）。
pub fn formats(conn: &Connection, disabled: &[String]) -> rusqlite::Result<Vec<FormatCount>> {
    let disabled_set: HashSet<String> = disabled
        .iter()
        .map(|ext| ext.to_lowercase().trim_start_matches('.').to_string())
        .collect();
    let mut stmt = conn.prepare(
        "SELECT extension, COUNT(*) AS n FROM catalog_books \
         WHERE extension IS NOT NULL AND extension != '' \
         GROUP BY extension ORDER BY n DESC, extension",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((row_str(row, "extension")?, row_i64(row, "n")?))
    })?;
    let mut items: Vec<FormatCount> = Vec::new();
    for row in rows {
        let (raw_ext, count) = row?;
        let ext = raw_ext.trim();
        if ext.is_empty() || disabled_set.contains(&ext.to_lowercase()) {
            continue;
        }
        items.push(FormatCount {
            ext: ext.to_string(),
            count,
        });
    }
    // 数量降序、同数量按 ext 升序（与 SQL 排序口径一致，但基于 trim 后的 ext 再保证一次）
    items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.ext.cmp(&b.ext)));
    let total: i64 = items.iter().map(|item| item.count).sum();
    items.push(FormatCount {
        ext: String::new(),
        count: total,
    });
    Ok(items)
}

/// 拼单个 CatalogBook 的 Z-Library 链接：base 为空时用默认入口。
fn book_url(title: &str, base: Option<&str>) -> String {
    match base {
        Some(b) if !b.is_empty() => zlib_url_with(title, b),
        _ => zlib_url_default(title),
    }
}

/// 按标签过滤 + 标题/作者模糊匹配 + 格式筛选，分页返回契约形状。
///
/// 不带标签时同样不返回隐藏分类（与 [`tags`] 的口径一致）。
/// `format` 为空或 `all` 时不过滤，否则只返回 `extension` 匹配的书（大小写不敏感）。
pub fn search(
    conn: &Connection,
    tag: &str,
    q: &str,
    page: i64,
    page_size: i64,
    include_hidden: bool,
    format: &str,
    base: Option<&str>,
) -> rusqlite::Result<CatalogSearchResult> {
    let page = page.max(1);
    // 对齐 Python：page_size 为 0 时按默认 24，再夹在 1..=120。
    let page_size = if page_size == 0 { 24 } else { page_size }.clamp(1, 120);

    let mut where_parts: Vec<String> = Vec::new();
    let mut params: Vec<SqlValue> = Vec::new();

    let tag = clean_text(tag);
    if !tag.is_empty() && tag != "全部" {
        where_parts.push("category = ?".to_string());
        params.push(SqlValue::Text(tag));
    } else if !include_hidden && !HIDDEN_CATEGORIES.is_empty() {
        let mut hidden: Vec<String> = HIDDEN_CATEGORIES.iter().map(|c| c.to_string()).collect();
        hidden.sort();
        let placeholders = vec!["?"; hidden.len()].join(", ");
        where_parts.push(format!("category NOT IN ({placeholders})"));
        params.extend(hidden.into_iter().map(SqlValue::Text));
    }

    let fmt = clean_text(format);
    if !fmt.is_empty() && fmt.to_lowercase() != "all" {
        where_parts.push("LOWER(extension) = ?".to_string());
        params.push(SqlValue::Text(fmt.to_lowercase()));
    }

    let keyword = clean_text(q);
    if !keyword.is_empty() {
        let like = format!("%{keyword}%");
        where_parts.push("(title LIKE ? OR author LIKE ?)".to_string());
        params.push(SqlValue::Text(like.clone()));
        params.push(SqlValue::Text(like));
    }

    let clause = if where_parts.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", where_parts.join(" AND "))
    };

    let total: i64 = conn.query_row(
        &format!("SELECT COUNT(*) AS n FROM catalog_books{clause}"),
        params_from_iter(params.iter()),
        |row| row_i64(row, "n"),
    )?;

    let offset = (page - 1).saturating_mul(page_size);
    let mut page_params = params.clone();
    page_params.push(SqlValue::Integer(page_size));
    page_params.push(SqlValue::Integer(offset));

    let mut stmt = conn.prepare(&format!(
        "SELECT * FROM catalog_books{clause} \
         ORDER BY rating DESC, year DESC, id DESC LIMIT ? OFFSET ?"
    ))?;
    let rows = stmt.query_map(params_from_iter(page_params.iter()), |row| {
        let title = row_str(row, "title")?;
        let category = {
            let c = row_str(row, "category")?;
            if c.is_empty() {
                "其他".to_string()
            } else {
                c
            }
        };
        let rating = row_f64(row, "rating")?;
        Ok(CatalogBook {
            id: row_i64(row, "id")?,
            zlib_url: book_url(&title, base),
            title,
            author: row_str(row, "author")?,
            category,
            year: row_str(row, "year")?,
            publisher: row_str(row, "publisher")?,
            language: row_str(row, "language")?,
            extension: row_str(row, "extension")?,
            rating: (rating * 100.0).round() / 100.0,
            filesize: row_str(row, "filesize")?,
            cover: row_str(row, "cover")?,
            book_id: row_str(row, "book_id")?,
            origin: row_str(row, "origin")?,
        })
    })?;
    let books: Vec<CatalogBook> = rows.collect::<rusqlite::Result<Vec<_>>>()?;

    let pages = ((total + page_size - 1) / page_size).max(1);
    Ok(CatalogSearchResult {
        ok: true,
        total,
        page,
        page_size,
        pages,
        books,
    })
}

/// 目录概况：总数、分类分布（排除隐藏分类）、最近导入时间（本地时间）。
pub fn stats(conn: &Connection) -> rusqlite::Result<CatalogStats> {
    let mut stmt = conn.prepare(
        "SELECT category, COUNT(*) AS n FROM catalog_books \
         GROUP BY category ORDER BY n DESC, category",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((row_str(row, "category")?, row_i64(row, "n")?))
    })?;
    let mut by_category: BTreeMap<String, i64> = BTreeMap::new();
    for row in rows {
        let (category, count) = row?;
        if HIDDEN_CATEGORIES.contains(&category.as_str()) {
            continue;
        }
        let name = if category.is_empty() {
            "其他".to_string()
        } else {
            category
        };
        by_category.insert(name, count);
    }
    let last: Option<f64> = conn.query_row(
        "SELECT MAX(updated_at) AS t FROM catalog_books",
        [],
        |row| {
            Ok(match row.get_ref("t")? {
                ValueRef::Null => None,
                other => Some(valref_f64(other)),
            })
        },
    )?;
    let last_import_at = match last {
        Some(ts) if ts != 0.0 => format_local_timestamp(ts),
        _ => String::new(),
    };
    let total: i64 = by_category.values().sum();
    Ok(CatalogStats {
        ok: true,
        total,
        by_category,
        last_import_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Snapshot;
    use crate::schema;
    use rusqlite::Connection;
    use serde_json::json;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        conn
    }

    /// 旧测试 `test_api_catalog.py` 的 LIBRARY，另加格式与评分。
    fn sample_library() -> Value {
        json!([
            {"title": "斗破苍穹", "author": "天蚕土豆", "year": "2009", "extension": "epub", "rating": 4.5},
            {"title": "诡秘之主", "author": "爱潜水的乌贼", "year": "2018", "extension": "epub", "rating": 4.8},
            {"title": "盗墓笔记", "author": "南派三叔", "year": "2011", "extension": "pdf"},
            {"title": "三体", "author": "刘慈欣", "year": "2008", "extension": "pdf", "rating": 5.0},
            {"title": "全球通史", "author": "斯塔夫里阿诺斯", "year": "2006", "extension": ""}
        ])
    }

    fn import_lib(conn: &Connection, library: &Value) -> ImportResult {
        import_snapshot(conn, library.as_array().unwrap(), &[], None).unwrap()
    }

    fn row_by_title(conn: &Connection, title: &str) -> Entry {
        conn.query_row(
            "SELECT id, title, author, category, year, publisher, language, extension, \
             rating, filesize, cover, book_id, origin, dedupe_key FROM catalog_books WHERE title = ?1",
            [title],
            |row| {
                Ok(Entry {
                    id: Some(row_i64(row, "id")?),
                    title: row_str(row, "title")?,
                    author: row_str(row, "author")?,
                    category: row_str(row, "category")?,
                    year: row_str(row, "year")?,
                    publisher: row_str(row, "publisher")?,
                    language: row_str(row, "language")?,
                    extension: row_str(row, "extension")?,
                    rating: row_f64(row, "rating")?,
                    filesize: row_str(row, "filesize")?,
                    cover: row_str(row, "cover")?,
                    book_id: row_str(row, "book_id")?,
                    origin: row_str(row, "origin")?,
                    dedupe_key: row_str(row, "dedupe_key")?,
                    pending: None,
                })
            },
        )
        .unwrap()
    }

    // ---------------------------------------------------------- zlib 链接

    #[test]
    fn zlib_url_default_and_with_base() {
        assert_eq!(
            zlib_url_default("三体"),
            "https://z-lib.by/s/%E4%B8%89%E4%BD%93?"
        );
        assert_eq!(zlib_url_default("a b"), "https://z-lib.by/s/a%20b?");
        assert_eq!(
            zlib_url_with("三体", "https://example.org"),
            "https://example.org/s/%E4%B8%89%E4%BD%93?"
        );
    }

    // ---------------------------------------------------------- 导入

    #[test]
    fn import_dedupes_editions_and_empty_titles() {
        let conn = mem();
        let library = json!([
            {"title": "斗破苍穹", "author": "天蚕土豆", "year": "2009"},
            {"title": "诡秘之主", "author": "爱潜水的乌贼", "year": "2018"},
            {"title": "斗破苍穹（典藏版）", "author": "天蚕土豆", "year": "2015"},
            {"title": ""},
            {"author": "没有书名"},
            {"title": "（全三册）"},
            "not-an-object"
        ]);
        let res = import_lib(&conn, &library);
        // 斗破苍穹（典藏版）与斗破苍穹同键；空标题、缺书名、只有括号各跳过 1
        assert_eq!(res.imported, 2);
        assert_eq!(res.skipped, 4);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM catalog_books", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2);
        let doupo = row_by_title(&conn, "斗破苍穹");
        assert_eq!(doupo.author, "天蚕土豆");
        assert_eq!(doupo.dedupe_key, "斗破苍穹");
    }

    #[test]
    fn import_dedupes_three_body_series_and_merges_pending_row() {
        let conn = mem();
        let library = json!([
            {"title": "三体"},
            {"title": "三体（全三册）", "author": "刘慈欣", "year": "2008年", "extension": "epub", "rating": 4.8}
        ]);
        let res = import_lib(&conn, &library);
        assert_eq!(res.imported, 1);
        assert_eq!(res.skipped, 1);
        let row = row_by_title(&conn, "三体");
        assert_eq!(row.author, "刘慈欣");
        assert_eq!(row.year, "2008");
        assert_eq!(row.extension, "epub");
        assert_eq!(row.rating, 4.8);
        assert_eq!(row.category, "科幻");
        assert_eq!(row.origin, "library");
    }

    #[test]
    fn import_keeps_existing_values_and_only_fills_blanks() {
        let conn = mem();
        // 第一次：只有书名，其余空
        let first = import_lib(&conn, &json!([{"title": "三体"}]));
        assert_eq!(
            first,
            ImportResult {
                imported: 1,
                skipped: 0
            }
        );
        let before = row_by_title(&conn, "三体");
        assert_eq!(before.author, "");
        assert_eq!(before.year, "");
        assert_eq!(before.category, "科幻");

        // 人为把 updated_at 调小，方便观察补字段是否 UPDATE
        conn.execute("UPDATE catalog_books SET updated_at = 1.0", [])
            .unwrap();

        // 第二次：同键的另一个版本来补空字段
        let second = import_snapshot(
            &conn,
            &json!([{
                "title": "三体（全三册）",
                "author": "刘慈欣",
                "year": "2008年5月",
                "publisher": "  重庆  出版社 ",
                "language": "Chinese",
                "extension": "EPUB",
                "filesize": "1.2 MB",
                "zlib_id": "z123",
                "rating": 4.8
            }])
            .as_array()
            .unwrap(),
            &[],
            None,
        )
        .unwrap();
        assert_eq!(
            second,
            ImportResult {
                imported: 0,
                skipped: 1
            }
        );
        let filled = row_by_title(&conn, "三体");
        assert_eq!(filled.title, "三体"); // 已入库标题不被覆盖
        assert_eq!(filled.author, "刘慈欣");
        assert_eq!(filled.year, "2008");
        assert_eq!(filled.publisher, "重庆 出版社");
        assert_eq!(filled.language, "Chinese");
        assert_eq!(filled.extension, "EPUB");
        assert_eq!(filled.filesize, "1.2 MB");
        assert_eq!(filled.book_id, "z123"); // book_id 空时用 zlib_id
        assert_eq!(filled.rating, 4.8);
        let updated_at: f64 = conn
            .query_row("SELECT updated_at FROM catalog_books", [], |r| r.get(0))
            .unwrap();
        assert!(updated_at > 1.0, "补字段后应更新 updated_at");

        // 第三次：所有字段都已存在，不该覆盖，也不该触发 UPDATE
        conn.execute("UPDATE catalog_books SET updated_at = 1.0", [])
            .unwrap();
        let third = import_snapshot(
            &conn,
            &json!([{
                "title": "三体",
                "author": "别的作者",
                "year": "1999",
                "publisher": "另一家",
                "language": "English",
                "extension": "pdf",
                "filesize": "9MB",
                "book_id": "b2",
                "rating": 5.0
            }])
            .as_array()
            .unwrap(),
            &[],
            None,
        )
        .unwrap();
        assert_eq!(
            third,
            ImportResult {
                imported: 0,
                skipped: 1
            }
        );
        let kept = row_by_title(&conn, "三体");
        assert_eq!(kept.author, "刘慈欣");
        assert_eq!(kept.year, "2008");
        assert_eq!(kept.publisher, "重庆 出版社");
        assert_eq!(kept.language, "Chinese");
        assert_eq!(kept.extension, "EPUB");
        assert_eq!(kept.filesize, "1.2 MB");
        assert_eq!(kept.book_id, "z123");
        assert_eq!(kept.rating, 4.8);
        let unchanged_at: f64 = conn
            .query_row("SELECT updated_at FROM catalog_books", [], |r| r.get(0))
            .unwrap();
        assert_eq!(unchanged_at, 1.0, "无字段变化时不应 UPDATE");
    }

    #[test]
    fn import_author_hints_from_recommend_and_hot_queries() {
        let conn = mem();
        let library = json!([
            {"title": "三体"},
            {"title": "火星救援"},
            {"title": "无提示书"}
        ]);
        let downloads = json!([
            {"title": "三体", "author": "下载作者"},
            {"title": "下载专属", "author": "某人"}
        ]);
        let meta = Snapshot {
            captured_at: "2026-01-02T03:04:05+0800".into(),
            library: library.as_array().unwrap().clone(),
            downloads: downloads.as_array().unwrap().clone(),
            zrecommend: vec![json!({"title": "三体（全三册）", "author": "刘慈欣"})],
            zlib_hot_queries: BTreeMap::from([(
                "火星".to_string(),
                vec![json!({"title": "火星救援", "author": "安迪·威尔"})],
            )]),
        };
        let res = import_snapshot(
            &conn,
            library.as_array().unwrap(),
            downloads.as_array().unwrap(),
            Some(&meta),
        )
        .unwrap();
        assert_eq!(res.imported, 4);
        assert_eq!(res.skipped, 1);

        let santi = row_by_title(&conn, "三体");
        assert_eq!(santi.author, "刘慈欣"); // 来自 zrecommend 提示
        assert_eq!(santi.origin, "library");
        assert_eq!(row_by_title(&conn, "火星救援").author, "安迪·威尔");
        assert_eq!(row_by_title(&conn, "无提示书").author, "");
        let d = row_by_title(&conn, "下载专属");
        assert_eq!(d.origin, "downloads");
        assert_eq!(d.author, "某人");

        // 原始快照完整保留
        let snap = snapshot(&conn).unwrap();
        assert_eq!(snap.captured_at, "2026-01-02T03:04:05+0800");
        assert_eq!(snap.library.len(), 3);
        assert_eq!(snap.downloads.len(), 2);
        assert_eq!(snap.zrecommend.len(), 1);
        assert_eq!(snap.zlib_hot_queries.get("火星").unwrap().len(), 1);

        // 书库已有 3 本（origin=library）
        let lib_rows = library_rows(&conn).unwrap();
        assert_eq!(lib_rows.len(), 3);
        let titles: Vec<&str> = lib_rows.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(titles, vec!["三体", "火星救援", "无提示书"]);

        // 下载历史：DB 里的 downloads 行 + 快照里被合并进 library 的「三体」
        let dl = snapshot_downloads(&conn).unwrap();
        let dl_titles: Vec<&str> = dl.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(dl_titles, vec!["下载专属", "三体"]);
        assert_eq!(dl[1].author, "下载作者");
    }

    #[test]
    fn import_categories_display_title_and_clean_author() {
        let conn = mem();
        let library = json!([
            {"title": "三体", "author": "刘慈欣"},
            {"title": "未知书名", "author": "东野圭吾"},
            {"title": "未知书名二"},
            {"title": "斗破苍穹（典藏版）", "author": "天蚕土豆"},
            {"title": "献给阿尔吉侬的花束", "author": "[美] 丹尼尔 ; 某人"}
        ]);
        import_lib(&conn, &library);
        // 三体：书名直接命中科幻，不能被作者「刘慈欣」带偏成经典文学
        assert_eq!(row_by_title(&conn, "三体").category, "科幻");
        // 书名判不出类别时用作者兜底
        assert_eq!(row_by_title(&conn, "未知书名").category, "悬疑盗墓推理");
        assert_eq!(row_by_title(&conn, "未知书名二").category, "其他");
        // display_title 去掉括号卖点
        let doupo = row_by_title(&conn, "斗破苍穹");
        assert_eq!(doupo.category, "男频网文");
        // clean_author 去方括号、只取第一位
        let algy = row_by_title(&conn, "献给阿尔吉侬的花束");
        assert_eq!(algy.author, "丹尼尔");
        assert_eq!(algy.category, "其他");
    }

    #[test]
    fn import_download_duplicate_of_library_is_skipped() {
        let conn = mem();
        let library = json!([{"title": "三体", "author": "刘慈欣"}]);
        let downloads =
            json!([{"title": "三体（全三册）", "author": "另一人", "extension": "epub"}]);
        let res = import_snapshot(
            &conn,
            library.as_array().unwrap(),
            downloads.as_array().unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(
            res,
            ImportResult {
                imported: 1,
                skipped: 1
            }
        );
        let row = row_by_title(&conn, "三体");
        assert_eq!(row.origin, "library");
        // 下载条目补空字段，但不覆盖已有作者
        assert_eq!(row.author, "刘慈欣");
        assert_eq!(row.extension, "epub");
        // snapshot_meta None 时由 library/downloads 构造快照
        let snap = snapshot(&conn).unwrap();
        assert_eq!(snap.library.len(), 1);
        assert_eq!(snap.downloads.len(), 1);
        assert!(!snap.captured_at.is_empty());
        assert!(snap.zrecommend.is_empty());
        assert!(snap.zlib_hot_queries.is_empty());
    }

    // ---------------------------------------------------------- 快照元数据

    #[test]
    fn snapshot_empty_returns_shell() {
        let conn = mem();
        assert_eq!(snapshot(&conn).unwrap(), Snapshot::default());

        conn.execute(
            "INSERT INTO door_state(key, value) VALUES(?1, ?2)",
            params![SNAPSHOT_KEY, "[]"],
        )
        .unwrap();
        assert_eq!(snapshot(&conn).unwrap(), Snapshot::default());

        conn.execute(
            "UPDATE door_state SET value = 'not-json' WHERE key = ?1",
            [SNAPSHOT_KEY],
        )
        .unwrap();
        assert_eq!(snapshot(&conn).unwrap(), Snapshot::default());
    }

    #[test]
    fn save_snapshot_meta_preserves_previous_zrecommend_and_hot() {
        let conn = mem();
        let first = Snapshot {
            library: vec![json!({"title": "旧书", "extra": 1})],
            downloads: vec![json!({"title": "旧下载"})],
            zrecommend: vec![json!({"title": "推荐书"})],
            zlib_hot_queries: BTreeMap::from([(
                "悬疑".to_string(),
                vec![json!({"title": "热门书", "author": "某作者"})],
            )]),
            ..Default::default()
        };
        save_snapshot_meta(&conn, &first).unwrap();
        let saved = snapshot(&conn).unwrap();
        assert!(!saved.captured_at.is_empty());
        assert_eq!(saved.library, first.library);
        assert_eq!(saved.zrecommend, first.zrecommend);
        assert_eq!(saved.zlib_hot_queries, first.zlib_hot_queries);

        // 新快照 zrecommend / hot 为空 -> 保留旧值
        let second = Snapshot {
            captured_at: "固定时间".into(),
            library: vec![json!({"title": "新书"})],
            ..Default::default()
        };
        save_snapshot_meta(&conn, &second).unwrap();
        let after = snapshot(&conn).unwrap();
        assert_eq!(after.captured_at, "固定时间");
        assert_eq!(after.library.len(), 1);
        assert!(after.downloads.is_empty());
        assert_eq!(after.zrecommend, first.zrecommend);
        assert_eq!(after.zlib_hot_queries, first.zlib_hot_queries);

        // 非对象条目在保存时被过滤
        let third = Snapshot {
            captured_at: "t3".into(),
            library: vec![json!({"title": "A"}), json!("bad"), json!(123)],
            zrecommend: vec![json!("bad")],
            zlib_hot_queries: BTreeMap::from([("q".to_string(), vec![json!({"title": "B"})])]),
            ..Default::default()
        };
        save_snapshot_meta(&conn, &third).unwrap();
        let s3 = snapshot(&conn).unwrap();
        assert_eq!(s3.library.len(), 1);
        assert_eq!(s3.zrecommend, first.zrecommend); // 过滤后为空 -> 保留
        assert_eq!(s3.zlib_hot_queries.get("q").unwrap().len(), 1);
    }

    #[test]
    fn import_without_meta_preserves_previous_recommend_and_hot() {
        let conn = mem();
        let meta = Snapshot {
            zrecommend: vec![json!({"title": "推荐书", "author": "作者"})],
            zlib_hot_queries: BTreeMap::from([(
                "历史".to_string(),
                vec![json!({"title": "热门书"})],
            )]),
            ..Default::default()
        };
        import_snapshot(
            &conn,
            &json!([{"title": "三体"}]).as_array().unwrap(),
            &[],
            Some(&meta),
        )
        .unwrap();
        import_lib(&conn, &json!([{"title": "诡秘之主"}]));
        let snap = snapshot(&conn).unwrap();
        assert_eq!(snap.library.len(), 1);
        assert_eq!(snap.library[0]["title"], "诡秘之主");
        assert_eq!(snap.zrecommend.len(), 1);
        assert_eq!(snap.zlib_hot_queries.get("历史").unwrap().len(), 1);
    }

    // ---------------------------------------------------------- 标签 / 格式

    fn insert_hidden(conn: &Connection) {
        let lib = json!([{"title": "加料合集", "author": "某人"}]);
        import_lib(conn, &lib);
        let row = row_by_title(conn, "加料合集");
        assert_eq!(row.category, "成人向加料");
    }

    #[test]
    fn tags_exclude_hidden_and_append_all() {
        let conn = mem();
        import_lib(&conn, &sample_library());
        insert_hidden(&conn);

        let items = tags(&conn).unwrap();
        let names: Vec<&str> = items.iter().map(|t| t.tag.as_str()).collect();
        assert!(!names.contains(&"成人向加料"));
        assert_eq!(*names.last().unwrap(), "全部");
        assert_eq!(items.last().unwrap().count, 5);
        assert_eq!(
            items.last().unwrap().count,
            items[..items.len() - 1]
                .iter()
                .map(|t| t.count)
                .sum::<i64>()
        );
        // 男频网文 2 本排第一；其余数量相同（1），按 tag 升序
        assert_eq!(items[0].tag, "男频网文");
        assert_eq!(items[0].count, 2);
        let visible: Vec<TagCount> = items[..items.len() - 1].to_vec();
        assert_eq!(visible.len(), 4);
        let mut rest: Vec<String> = visible[1..].iter().map(|t| t.tag.clone()).collect();
        let expected = rest.clone();
        rest.sort();
        assert_eq!(expected, rest);
        for t in &visible[1..] {
            assert_eq!(t.count, 1);
        }
    }

    #[test]
    fn tags_and_formats_empty_catalog() {
        let conn = mem();
        assert_eq!(
            tags(&conn).unwrap(),
            vec![TagCount {
                tag: "全部".into(),
                count: 0
            }]
        );
        assert_eq!(
            formats(&conn, &[]).unwrap(),
            vec![FormatCount {
                ext: String::new(),
                count: 0
            }]
        );
    }

    #[test]
    fn formats_counts_order_and_disabled() {
        let conn = mem();
        import_lib(&conn, &sample_library());

        let all = formats(&conn, &[]).unwrap();
        let by_ext: HashMap<&str, i64> = all.iter().map(|f| (f.ext.as_str(), f.count)).collect();
        assert_eq!(by_ext.get("epub"), Some(&2));
        assert_eq!(by_ext.get("pdf"), Some(&2));
        assert_eq!(by_ext.get(""), Some(&4));
        assert_eq!(all.last().unwrap().ext, "");
        assert_eq!(all.last().unwrap().count, 4);
        assert_eq!(
            all.last().unwrap().count,
            all[..all.len() - 1].iter().map(|f| f.count).sum::<i64>()
        );
        // 数量相同按 ext 升序
        assert_eq!(all[0].ext, "epub");
        assert_eq!(all[1].ext, "pdf");
        // 空 extension 不出现在可见格式里
        assert!(!all[..all.len() - 1].iter().any(|f| f.ext.is_empty()));

        // 禁用列表：小写、去前导点
        let no_epub = formats(&conn, &["EPUB".to_string()]).unwrap();
        assert_eq!(
            no_epub,
            vec![
                FormatCount {
                    ext: "pdf".into(),
                    count: 2
                },
                FormatCount {
                    ext: String::new(),
                    count: 2
                },
            ]
        );
        let no_pdf = formats(&conn, &[".Pdf".to_string()]).unwrap();
        assert_eq!(
            no_pdf,
            vec![
                FormatCount {
                    ext: "epub".into(),
                    count: 2
                },
                FormatCount {
                    ext: String::new(),
                    count: 2
                },
            ]
        );
        let none = formats(&conn, &[".epub".to_string(), "PDF".to_string()]).unwrap();
        assert_eq!(
            none,
            vec![FormatCount {
                ext: String::new(),
                count: 0
            }]
        );
    }

    // ---------------------------------------------------------- 检索

    #[test]
    fn search_filters_hidden_tag_format_and_keyword() {
        let conn = mem();
        import_lib(&conn, &sample_library());
        insert_hidden(&conn);

        // 默认排除隐藏分类
        let all = search(&conn, "", "", 1, 24, false, "", None).unwrap();
        assert!(all.ok);
        assert_eq!(all.total, 5);
        assert_eq!(all.books.len(), 5);
        assert!(all.books.iter().all(|b| b.category != "成人向加料"));

        // include_hidden 拿全部
        let with_hidden = search(&conn, "", "", 1, 24, true, "", None).unwrap();
        assert_eq!(with_hidden.total, 6);

        // 「全部」按无标签处理，仍排除隐藏
        let tag_all = search(&conn, "全部", "", 1, 24, false, "", None).unwrap();
        assert_eq!(tag_all.total, 5);

        // 显式指定隐藏标签时能看到（对齐 Python：tag 分支不做隐藏过滤）
        let hidden = search(&conn, "成人向加料", "", 1, 24, false, "", None).unwrap();
        assert_eq!(hidden.total, 1);
        assert_eq!(hidden.books[0].title, "加料合集");

        // 标签过滤
        let scifi = search(&conn, "科幻", "", 1, 24, false, "", None).unwrap();
        assert_eq!(scifi.total, 1);
        assert_eq!(scifi.books[0].title, "三体");

        // 标题 / 作者模糊搜索
        assert_eq!(
            search(&conn, "", "斗破", 1, 24, false, "", None)
                .unwrap()
                .total,
            1
        );
        let by_author = search(&conn, "", "刘慈欣", 1, 24, false, "", None).unwrap();
        assert_eq!(by_author.total, 1);
        assert_eq!(by_author.books[0].title, "三体");
        let none = search(&conn, "", "不存在的书", 1, 24, false, "", None).unwrap();
        assert_eq!(none.total, 0);
        assert!(none.books.is_empty());
        assert_eq!(none.pages, 1);

        // 格式筛选（大小写不敏感；all / 空 不过滤）
        let epub = search(&conn, "", "", 1, 24, false, "epub", None).unwrap();
        assert_eq!(epub.total, 2);
        assert!(epub.books.iter().all(|b| b.extension == "epub"));
        let epub_upper = search(&conn, "", "", 1, 24, false, "EPUB", None).unwrap();
        assert_eq!(epub_upper.total, 2);
        assert_eq!(
            search(&conn, "", "", 1, 24, false, "all", None)
                .unwrap()
                .total,
            5
        );
        assert_eq!(
            search(&conn, "", "", 1, 24, false, "", None).unwrap().total,
            5
        );

        // 组合：标签 + 关键字 + 格式
        let combo = search(&conn, "男频网文", "斗", 1, 24, false, "epub", None).unwrap();
        assert_eq!(combo.total, 1);
        assert_eq!(combo.books[0].title, "斗破苍穹");
    }

    #[test]
    fn search_pagination_and_clamping() {
        let conn = mem();
        import_lib(&conn, &sample_library());

        let page1 = search(&conn, "", "", 1, 2, false, "", None).unwrap();
        assert_eq!(page1.total, 5);
        assert_eq!(page1.page, 1);
        assert_eq!(page1.page_size, 2);
        assert_eq!(page1.pages, 3);
        assert_eq!(page1.books.len(), 2);

        let page3 = search(&conn, "", "", 3, 2, false, "", None).unwrap();
        assert_eq!(page3.page, 3);
        assert_eq!(page3.books.len(), 1);

        let page99 = search(&conn, "", "", 99, 2, false, "", None).unwrap();
        assert_eq!(page99.total, 5);
        assert_eq!(page99.pages, 3);
        assert!(page99.books.is_empty());

        // page >= 1
        let neg_page = search(&conn, "", "", -5, 2, false, "", None).unwrap();
        assert_eq!(neg_page.page, 1);
        assert_eq!(neg_page.books.len(), 2);

        // page_size 夹在 1..=120；0 按 Python 语义回退 24
        assert_eq!(
            search(&conn, "", "", 1, 999, false, "", None)
                .unwrap()
                .page_size,
            120
        );
        assert_eq!(
            search(&conn, "", "", 1, 0, false, "", None)
                .unwrap()
                .page_size,
            24
        );
        let tiny = search(&conn, "", "", 2, -3, false, "", None).unwrap();
        assert_eq!(tiny.page_size, 1);
        assert_eq!(tiny.pages, 5);
        assert_eq!(tiny.books.len(), 1);

        // 空目录：pages 至少为 1
        let empty_conn = mem();
        let empty = search(&empty_conn, "", "", 1, 24, false, "", None).unwrap();
        assert_eq!(empty.total, 0);
        assert_eq!(empty.pages, 1);
        assert!(empty.books.is_empty());
    }

    #[test]
    fn search_orders_by_rating_year_id_desc() {
        let conn = mem();
        let library = json!([
            {"title": "甲书", "rating": 4.0, "year": "2010"},
            {"title": "乙书", "rating": 4.0, "year": "2012"},
            {"title": "丙书", "rating": 4.0, "year": "2012"},
            {"title": "丁书", "rating": 5.0, "year": "2000"},
            {"title": "戊书", "rating": 4.0, "year": "2012"},
            {"title": "空评分", "year": "2020"}
        ]);
        import_lib(&conn, &library);
        let res = search(&conn, "", "", 1, 24, false, "", None).unwrap();
        let titles: Vec<&str> = res.books.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["丁书", "戊书", "丙书", "乙书", "甲书", "空评分"]
        );
    }

    #[test]
    fn search_returns_catalog_book_with_zlib_url() {
        let conn = mem();
        import_lib(&conn, &sample_library());

        let res = search(&conn, "", "三体", 1, 24, false, "", None).unwrap();
        let book = &res.books[0];
        assert_eq!(book.title, "三体");
        assert_eq!(book.author, "刘慈欣");
        assert_eq!(book.category, "科幻");
        assert_eq!(book.year, "2008");
        assert_eq!(book.extension, "pdf");
        assert_eq!(book.rating, 5.0);
        assert_eq!(book.origin, "library");
        assert!(book.id > 0);
        assert_eq!(book.zlib_url, "https://z-lib.by/s/%E4%B8%89%E4%BD%93?");

        // 自定义 base
        let custom = search(
            &conn,
            "",
            "三体",
            1,
            24,
            false,
            "",
            Some("https://mirror.example"),
        )
        .unwrap();
        assert_eq!(
            custom.books[0].zlib_url,
            "https://mirror.example/s/%E4%B8%89%E4%BD%93?"
        );
        // 空 base 回退默认
        let empty_base = search(&conn, "", "三体", 1, 24, false, "", Some("")).unwrap();
        assert_eq!(
            empty_base.books[0].zlib_url,
            "https://z-lib.by/s/%E4%B8%89%E4%BD%93?"
        );

        // rating 保留两位小数
        conn.execute(
            "INSERT INTO catalog_books (title, rating, updated_at) VALUES ('评分书', 4.567, 0)",
            [],
        )
        .unwrap();
        let rated = search(&conn, "", "评分书", 1, 24, false, "", None).unwrap();
        assert_eq!(rated.books[0].rating, 4.57);
    }

    // ---------------------------------------------------------- 统计

    #[test]
    fn stats_totals_category_and_last_import_at() {
        let conn = mem();
        let empty = stats(&conn).unwrap();
        assert!(empty.ok);
        assert_eq!(empty.total, 0);
        assert!(empty.by_category.is_empty());
        assert_eq!(empty.last_import_at, "");

        import_lib(&conn, &sample_library());
        insert_hidden(&conn);

        let s = stats(&conn).unwrap();
        assert!(s.ok);
        assert_eq!(s.total, 5); // 隐藏分类不计入
        let by: HashMap<&str, i64> = s
            .by_category
            .iter()
            .map(|(k, v)| (k.as_str(), *v))
            .collect();
        assert_eq!(by.get("男频网文"), Some(&2));
        assert_eq!(by.get("悬疑盗墓推理"), Some(&1));
        assert_eq!(by.get("科幻"), Some(&1));
        assert_eq!(by.get("历史社科"), Some(&1));
        assert!(!by.contains_key("成人向加料"));
        assert_eq!(s.last_import_at.len(), 19);
        assert!(s.last_import_at.as_bytes()[4] == b'-');
        assert!(s.last_import_at.as_bytes()[10] == b' ');
        assert!(s.last_import_at.as_bytes()[13] == b':');
        assert!(s.last_import_at.as_bytes()[16] == b':');

        // 固定时间戳验证本地时间格式
        conn.execute("UPDATE catalog_books SET updated_at = 1700000000.0", [])
            .unwrap();
        let fixed = stats(&conn).unwrap();
        let expected = Local
            .timestamp_opt(1_700_000_000, 0)
            .unwrap()
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        assert_eq!(fixed.last_import_at, expected);

        // updated_at 为 0 视为没有导入时间（对齐 Python `if last:`）
        conn.execute("UPDATE catalog_books SET updated_at = 0", [])
            .unwrap();
        assert_eq!(stats(&conn).unwrap().last_import_at, "");
    }
}

//! 推荐流（`feed.*`）：按会话向后追加，滑到底自动继续加载。
//!
//! 阶段轮换：今日书单候选池 → 书库目录 → 历史下载。只读，不覆盖 `booklists`。
//! 会话内按书名去重（与前端 `title.trim()` 同口径），同一次浏览不出现重复书名。

use crate::{get_i64_or, require_str, AppService};
use dailybooks_core::{catalog, recommender, Booklist, CatalogBook};
use dailybooks_store as store;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

/// 每次默认取几本。
pub(crate) const DEFAULT_COUNT: i64 = 12;
/// 单次最多取几本。
const MAX_COUNT: i64 = 30;
/// 书库阶段每页读多少行（内部翻页用，不影响前端一次取多少）。
const CATALOG_PAGE_SIZE: i64 = 60;
/// 历史下载最多回看多少条。
const DOWNLOAD_LIMIT: i64 = 200;
/// 会话数上限，超过就整体清空（会话只是一次浏览的状态，丢了不影响数据）。
const MAX_SESSIONS: usize = 64;

static SESSION_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Today,
    Catalog,
    Downloads,
    Done,
}

impl Phase {
    fn as_str(self) -> &'static str {
        match self {
            Phase::Today => "today",
            Phase::Catalog => "catalog",
            Phase::Downloads => "downloads",
            Phase::Done => "done",
        }
    }
}

/// 一次推荐浏览的游标。
pub(crate) struct FeedSession {
    phase: Phase,
    /// 本批已发出的书名（已 `trim`）。
    used: HashSet<String>,
    /// 当前阶段已取到、还没发出去的书。
    pending: VecDeque<Value>,
    catalog_page: i64,
    catalog_pages: i64,
    catalog_loaded: bool,
}

impl FeedSession {
    fn new() -> Self {
        Self {
            phase: Phase::Today,
            used: HashSet::new(),
            pending: VecDeque::new(),
            catalog_page: 0,
            catalog_pages: 0,
            catalog_loaded: false,
        }
    }

    fn has_more(&self) -> bool {
        !(self.phase == Phase::Done && self.pending.is_empty())
    }
}

pub(crate) fn handle(svc: &AppService, method: &str, params: &Value) -> Option<Value> {
    let result = match method {
        "feed.start" => feed_start(svc, params),
        "feed.next" => feed_next(svc, params),
        "feed.reset" => feed_reset(svc),
        _ => return None,
    };
    Some(match result {
        Ok(value) => value,
        Err(message) => crate::err(message),
    })
}

// ------------------------------------------------------------------ 组装

fn count_of(params: &Value) -> Result<usize, String> {
    let raw = get_i64_or(params, "count", DEFAULT_COUNT)?;
    Ok(raw.clamp(1, MAX_COUNT) as usize)
}

fn zlib_base(conn: &Connection) -> Result<String, String> {
    let settings = store::load_settings(conn).map_err(|e| e.to_string())?;
    Ok(settings
        .get("zlib_base")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string())
}

/// 最近一天的推荐书单（今日书单存在时就是今日的）。
fn latest_booklist(conn: &Connection) -> Option<Booklist> {
    let day: Option<String> = conn
        .query_row(
            "SELECT day FROM booklists ORDER BY day DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .ok();
    let day = day?;
    recommender::get_booklist(conn, &day).ok()?
}

fn item_title(item: &Value) -> String {
    item.get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn catalog_item(book: &CatalogBook) -> Value {
    json!({
        "title": book.title,
        "author": book.author,
        "category": book.category,
        "rating": book.rating,
        "year": book.year,
        "publisher": book.publisher,
        "extension": book.extension,
        "zlib_url": book.zlib_url,
        "source": "catalog",
        "source_label": "书库",
        "why": "",
        "cover": "",
    })
}

fn download_item(row: &store::DownloadRecord) -> Value {
    json!({
        "title": row.title,
        "author": "",
        "category": "",
        "rating": row.rating,
        "extension": row.ext,
        "file": row.file,
        "source": "downloads",
        "source_label": "下载记录",
        "why": "你以前下载过",
        "cover": "",
    })
}

/// 当前阶段没货了就换下一阶段；换到有货返回 `true`，彻底没有返回 `false`。
fn refill(
    session: &mut FeedSession,
    conn: &Connection,
    base: &str,
) -> Result<bool, String> {
    loop {
        match session.phase {
            Phase::Today => {
                // 今日候选池在 start 时已装进 pending；装完就去书库。
                if !session.pending.is_empty() {
                    return Ok(true);
                }
                session.phase = Phase::Catalog;
            }
            Phase::Catalog => {
                if session.catalog_loaded && session.catalog_page >= session.catalog_pages {
                    session.phase = Phase::Downloads;
                    continue;
                }
                session.catalog_page += 1;
                let base_opt = if base.is_empty() { None } else { Some(base) };
                let result = catalog::search(
                    conn,
                    "",
                    "",
                    session.catalog_page,
                    CATALOG_PAGE_SIZE,
                    false,
                    "",
                    base_opt,
                )
                .map_err(|e| e.to_string())?;
                session.catalog_loaded = true;
                session.catalog_pages = result.pages.max(0);
                session.pending = result
                    .books
                    .iter()
                    .filter(|book| !book.title.trim().is_empty())
                    .map(catalog_item)
                    .collect();
                if session.pending.is_empty() {
                    if session.catalog_page >= session.catalog_pages {
                        session.phase = Phase::Downloads;
                    }
                    continue;
                }
                return Ok(true);
            }
            Phase::Downloads => {
                let rows = store::list_downloads(conn, DOWNLOAD_LIMIT)
                    .map_err(|e| e.to_string())?;
                session.pending = rows
                    .iter()
                    .filter(|row| row.ok && !row.title.trim().is_empty())
                    .map(download_item)
                    .collect();
                session.phase = Phase::Done;
                if session.pending.is_empty() {
                    continue;
                }
                return Ok(true);
            }
            Phase::Done => return Ok(false),
        }
    }
}

/// 取 `want` 本；同名（`trim` 后）跳过。
fn take(
    session: &mut FeedSession,
    conn: &Connection,
    base: &str,
    want: usize,
) -> Result<Vec<Value>, String> {
    let mut out: Vec<Value> = Vec::new();
    while out.len() < want {
        if session.pending.is_empty() && !refill(session, conn, base)? {
            break;
        }
        let Some(item) = session.pending.pop_front() else {
            break;
        };
        let key = item_title(&item);
        if key.is_empty() || !session.used.insert(key) {
            continue;
        }
        out.push(item);
    }
    Ok(out)
}

fn batch_value(session_id: &str, session: &FeedSession, books: Vec<Value>) -> Value {
    json!({
        "ok": true,
        "session_id": session_id,
        "count": books.len() as i64,
        "books": books,
        "has_more": session.has_more(),
        "phase": session.phase.as_str(),
    })
}

// ------------------------------------------------------------------ handlers

fn feed_start(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let count = count_of(params)?;
    let base = zlib_base(&conn)?;

    let mut session = FeedSession::new();
    if let Some(list) = latest_booklist(&conn) {
        let source = if list.pool.is_empty() {
            list.books
        } else {
            list.pool
        };
        session.pending = source
            .iter()
            .filter_map(|book| serde_json::to_value(book).ok())
            .filter(|value| value.is_object())
            .collect();
    }
    let books = take(&mut session, &conn, &base, count)?;

    let session_id = format!("feed-{}", SESSION_SEQ.fetch_add(1, Ordering::Relaxed));
    let mut sessions = svc
        .feed_sessions
        .lock()
        .map_err(|_| "推荐会话被占用，请重试".to_string())?;
    if sessions.len() >= MAX_SESSIONS {
        sessions.clear();
    }
    let value = batch_value(&session_id, &session, books);
    sessions.insert(session_id, session);
    Ok(value)
}

fn feed_next(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let session_id = require_str(params, "session_id", "缺少 session_id，请下拉刷新重新开始")?;
    let count = count_of(params)?;
    let base = zlib_base(&conn)?;

    let mut sessions = svc
        .feed_sessions
        .lock()
        .map_err(|_| "推荐会话被占用，请重试".to_string())?;
    let Some(session) = sessions.get_mut(&session_id) else {
        return Err("推荐会话已过期，请下拉刷新重新开始".to_string());
    };
    let books = take(session, &conn, &base, count)?;
    Ok(batch_value(&session_id, session, books))
}

fn feed_reset(svc: &AppService) -> Result<Value, String> {
    let mut sessions = svc
        .feed_sessions
        .lock()
        .map_err(|_| "推荐会话被占用，请重试".to_string())?;
    let cleared = sessions.len();
    sessions.clear();
    Ok(json!({"ok": true, "cleared": cleared as i64}))
}

// ------------------------------------------------------------------ 测试

#[cfg(test)]
mod tests {
    use super::*;
    use dailybooks_core::schema;

    fn memory_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        conn
    }

    fn insert_booklist(conn: &Connection, day: &str, titles: &[&str]) {
        let books: Vec<Value> = titles
            .iter()
            .map(|title| json!({"title": title, "author": "作者"}))
            .collect();
        let payload = json!({
            "day": day,
            "count": books.len(),
            "books": books,
            "pool": books,
        })
        .to_string();
        conn.execute(
            "INSERT INTO booklists(day, count, payload, created_at) VALUES(?1, ?2, ?3, 0)",
            rusqlite::params![day, books.len() as i64, payload],
        )
        .unwrap();
    }

    fn insert_catalog(conn: &Connection, titles: &[&str]) {
        for (i, title) in titles.iter().enumerate() {
            conn.execute(
                "INSERT INTO catalog_books(title, author, category, extension, rating, \
                 book_id, origin) VALUES(?1, '作者', '小说', 'epub', 8.0, ?2, 'library')",
                rusqlite::params![title, format!("b{i}")],
            )
            .unwrap();
        }
    }

    #[test]
    fn feed_pages_through_pool_then_catalog_without_duplicates() {
        let conn = memory_conn();
        insert_booklist(&conn, "2026-12-26", &["甲", "乙", "丙"]);
        insert_catalog(&conn, &["甲", "丁", "戊", "己"]);

        let mut session = FeedSession::new();
        session.pending = latest_booklist(&conn)
            .unwrap()
            .pool
            .iter()
            .filter_map(|book| serde_json::to_value(book).ok())
            .collect();

        let first = take(&mut session, &conn, "", 2).unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(item_title(&first[0]), "甲");
        assert!(session.has_more());

        // 第二批：先把「丙」发完，再进书库；书库里的「甲」已发过，必须跳过。
        let mut rest: Vec<String> = take(&mut session, &conn, "", 10)
            .unwrap()
            .iter()
            .map(item_title)
            .collect();
        // 书库阶段按书库自己的排序出书（不是插入顺序），这里只校验集合与去重。
        assert_eq!(rest.first().map(String::as_str), Some("丙"));
        rest.sort();
        assert_eq!(rest, vec!["丁", "丙", "己", "戊"]);
        assert!(!session.has_more());

        let empty = take(&mut session, &conn, "", 10).unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn feed_titles_are_trimmed_for_dedup() {
        let conn = memory_conn();
        insert_booklist(&conn, "2026-12-26", &[" 甲 ", "甲"]);
        let mut session = FeedSession::new();
        session.pending = latest_booklist(&conn)
            .unwrap()
            .pool
            .iter()
            .filter_map(|book| serde_json::to_value(book).ok())
            .collect();
        let items = take(&mut session, &conn, "", 10).unwrap();
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn feed_falls_back_to_downloads_and_reports_exhausted() {
        let conn = memory_conn();
        insert_catalog(&conn, &["丁"]);
        store::insert_download(
            &conn,
            &store::NewDownload {
                title: "丁".to_string(),
                ok: true,
                ..Default::default()
            },
        )
        .unwrap();
        store::insert_download(
            &conn,
            &store::NewDownload {
                title: "庚".to_string(),
                ok: true,
                ..Default::default()
            },
        )
        .unwrap();

        let mut session = FeedSession::new();
        let items = take(&mut session, &conn, "", 10).unwrap();
        let titles: Vec<String> = items.iter().map(item_title).collect();
        assert_eq!(titles, vec!["丁", "庚"]);
        assert!(!session.has_more());
    }
}

//! 推荐流（`feed.*`）：按会话向后追加，滑到底自动继续加载。
//!
//! 阶段轮换：今日书单候选池 → 书库目录 → 历史下载。只读，不覆盖 `booklists`。
//! 会话内按书名去重（与前端 `title.trim()` 同口径），同一次浏览不出现重复书名。

use crate::{get_i64_or, require_str, AppService};
use dailybooks_core::{catalog, recommender, taxonomy, Booklist, CatalogBook, Snapshot};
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
    Online,
    Today,
    Catalog,
    Downloads,
    Done,
}

impl Phase {
    fn as_str(self) -> &'static str {
        match self {
            Phase::Online => "online",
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
    /// 公开推荐池是否已装进 pending（一次浏览只装一次）。
    online_loaded: bool,
    /// 今日书单是否已装进 pending。
    today_loaded: bool,
}

impl FeedSession {
    /// 从今日书单开始（老行为，测试也用它）。
    fn new() -> Self {
        Self {
            phase: Phase::Today,
            used: HashSet::new(),
            pending: VecDeque::new(),
            catalog_page: 0,
            catalog_pages: 0,
            catalog_loaded: false,
            online_loaded: true,
            today_loaded: true,
        }
    }

    /// 从 Z-Library 公开推荐开始（今天还没有算法书单时）。
    fn new_online() -> Self {
        Self {
            phase: Phase::Online,
            used: HashSet::new(),
            pending: VecDeque::new(),
            catalog_page: 0,
            catalog_pages: 0,
            catalog_loaded: false,
            online_loaded: false,
            today_loaded: false,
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
        "language": book.language,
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
        "language": "",
        "file": row.file,
        "source": "downloads",
        "source_label": "下载记录",
        "why": "你以前下载过",
        "cover": "",
    })
}

/// 把快照里的公开推荐拼成推荐卡片：Z-Recommend 在前、热门在后，中文优先。
fn online_items(snap: &Snapshot, owned: &HashSet<String>) -> VecDeque<Value> {
    let mut items: Vec<Value> = Vec::new();
    for (source, list) in [
        ("zrec", &snap.zrecommend),
        (
            "zhot",
            &snap
                .zlib_hot_queries
                .get("popular")
                .cloned()
                .unwrap_or_default(),
        ),
    ] {
        for raw in list {
            let Some(item) = online_item(raw, source, owned) else {
                continue;
            };
            items.push(item);
        }
    }
    // 中文优先（稳定排序：同档内保持原来的顺序）。
    items.sort_by_key(|item| language_rank(item));
    items.into_iter().collect()
}

fn online_item(raw: &Value, source: &str, owned: &HashSet<String>) -> Option<Value> {
    let title = raw
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }
    let key = taxonomy::core_key(&title);
    if key.is_empty() || owned.contains(&key) {
        return None;
    }
    let author = raw
        .get("author")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let cover = raw
        .get("cover")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let zlib_url = raw
        .get("url")
        .or_else(|| raw.get("href"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let language = raw
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let (source_label, why) = if source == "zrec" {
        ("Z-Library 推荐", "Z-Library 首页推荐给你")
    } else {
        ("Z-Library 热门", "Z-Library 热门榜单")
    };
    Some(json!({
        "title": title,
        "author": author,
        "category": "",
        "rating": 0.0,
        "year": "",
        "publisher": "",
        "extension": "",
        "language": language,
        "zlib_url": zlib_url,
        "source": source,
        "source_label": source_label,
        "why": why,
        "cover": cover,
    }))
}

fn language_rank(item: &Value) -> u8 {
    let language = item
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase();
    if matches!(language.as_str(), "chinese" | "zh" | "中文") {
        return 0;
    }
    if language.is_empty() {
        let title = item.get("title").and_then(Value::as_str).unwrap_or("");
        if title
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
        {
            return 0;
        }
    }
    if matches!(language.as_str(), "english" | "en") {
        return 1;
    }
    2
}

/// 当前阶段没货了就换下一阶段；换到有货返回 `true`，彻底没有返回 `false`。
fn refill(session: &mut FeedSession, conn: &Connection, base: &str) -> Result<bool, String> {
    loop {
        match session.phase {
            Phase::Online => {
                if !session.online_loaded {
                    session.online_loaded = true;
                    let snap = catalog::snapshot(conn).map_err(|e| e.to_string())?;
                    let owned = store::owned_title_keys(conn).map_err(|e| e.to_string())?;
                    session.pending = online_items(&snap, &owned);
                }
                if !session.pending.is_empty() {
                    return Ok(true);
                }
                session.phase = Phase::Today;
            }
            Phase::Today => {
                if !session.today_loaded {
                    session.today_loaded = true;
                    if let Some(list) = latest_booklist(conn) {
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
                }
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
                let rows =
                    store::list_downloads(conn, DOWNLOAD_LIMIT).map_err(|e| e.to_string())?;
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
    let settings = store::load_settings(conn).unwrap_or(Value::Null);
    let hide_adult = settings
        .get("zlib_hide_adult")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let hide_cbz = settings
        .get("zlib_hide_cbz")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut out: Vec<Value> = Vec::new();
    while out.len() < want {
        if session.pending.is_empty() && !refill(session, conn, base)? {
            break;
        }
        let Some(item) = session.pending.pop_front() else {
            break;
        };
        let key = item_title(&item);
        if key.is_empty() || !session.used.insert(key.clone()) {
            continue;
        }
        if hide_adult && taxonomy::is_adult_title(&key) {
            continue;
        }
        if hide_cbz {
            let ext = item.get("extension").and_then(Value::as_str).unwrap_or("");
            if taxonomy::is_cbz(ext) {
                continue;
            }
        }
        out.push(item);
    }
    Ok(out)
}

fn batch_value(session_id: &str, session: &FeedSession, books: Vec<Value>, phase: &str) -> Value {
    json!({
        "ok": true,
        "session_id": session_id,
        "count": books.len() as i64,
        "books": books,
        "has_more": session.has_more(),
        "phase": phase,
    })
}

// ------------------------------------------------------------------ handlers

fn feed_start(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let count = count_of(params)?;
    let base = zlib_base(&conn)?;

    let today = store::today_local();
    let today_list = latest_booklist(&conn).filter(|list| list.day == today);
    let mut session = if today_list.is_some() {
        FeedSession::new()
    } else {
        FeedSession::new_online()
    };
    if let Some(list) = today_list {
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
    let phase = session.phase.as_str().to_string();
    let books = take(&mut session, &conn, &base, count)?;

    let session_id = format!("feed-{}", SESSION_SEQ.fetch_add(1, Ordering::Relaxed));
    let mut sessions = svc
        .feed_sessions
        .lock()
        .map_err(|_| "推荐会话被占用，请重试".to_string())?;
    if sessions.len() >= MAX_SESSIONS {
        sessions.clear();
    }
    let value = batch_value(&session_id, &session, books, &phase);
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
    let phase = session.phase.as_str().to_string();
    let books = take(session, &conn, &base, count)?;
    Ok(batch_value(&session_id, session, books, &phase))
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

    fn seed_snapshot(conn: &Connection, zrec: &[&str], popular: &[&str]) {
        let snap = Snapshot {
            zrecommend: zrec
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    json!({"title": t, "author": "作者", "cover": format!("https://c/{i}.jpg"),
                           "url": format!("https://z/book/{i}"), "book_id": format!("{i}"),
                           "language": if t.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) { "chinese" } else { "english" }})
                })
                .collect(),
            zlib_hot_queries: {
                let mut map = std::collections::BTreeMap::new();
                if !popular.is_empty() {
                    map.insert(
                        "popular".to_string(),
                        popular
                            .iter()
                            .map(|t| json!({"title": t, "author": "作者", "cover": "", "url": "https://z/book/p", "book_id": "p", "language": "english"}))
                            .collect(),
                    );
                }
                map
            },
            ..Default::default()
        };
        catalog::import_snapshot(conn, &[], &[], Some(&snap)).unwrap();
    }

    #[test]
    fn online_phase_serves_snapshot_before_any_algo_booklist() {
        let conn = memory_conn();
        seed_snapshot(&conn, &["三体", "Dune"], &["Popular One"]);
        insert_catalog(&conn, &["书库里的书"]);
        let mut session = FeedSession::new_online();
        let items = take(&mut session, &conn, "", 10).unwrap();
        let titles: Vec<String> = items.iter().map(item_title).collect();
        assert_eq!(titles, vec!["三体", "Dune", "Popular One", "书库里的书"]);
        assert_eq!(items[0]["source_label"], "Z-Library 推荐");
        assert_eq!(items[2]["source_label"], "Z-Library 热门");
        assert_eq!(items[3]["source_label"], "书库");
        assert!(!session.has_more());
    }

    #[test]
    fn online_phase_is_chinese_first_and_stable() {
        let conn = memory_conn();
        seed_snapshot(&conn, &["English A", "中文甲", "English B", "中文乙"], &[]);
        let mut session = FeedSession::new_online();
        let items = take(&mut session, &conn, "", 10).unwrap();
        let titles: Vec<String> = items.iter().map(item_title).collect();
        assert_eq!(titles, vec!["中文甲", "中文乙", "English A", "English B"]);
    }

    #[test]
    fn adult_titles_are_skipped_and_next_book_fills_in() {
        let conn = memory_conn();
        seed_snapshot(&conn, &["某本（略）", "正常书", "Erotic Tales"], &[]);
        let mut session = FeedSession::new_online();
        let items = take(&mut session, &conn, "", 10).unwrap();
        let titles: Vec<String> = items.iter().map(item_title).collect();
        assert_eq!(titles, vec!["正常书"]);

        // 关掉隐藏 18+ 后，成人书重新出现
        store::save_settings(&conn, &json!({"zlib_hide_adult": false})).unwrap();
        let mut session2 = FeedSession::new_online();
        let items2 = take(&mut session2, &conn, "", 10).unwrap();
        assert_eq!(items2.len(), 3);
    }

    #[test]
    fn owned_books_are_not_recommended_in_online_phase() {
        let conn = memory_conn();
        seed_snapshot(&conn, &["三体", "剑来"], &[]);
        conn.execute(
            "INSERT INTO bookshelf(book_key, title) VALUES('k1', '三体')",
            [],
        )
        .unwrap();
        let mut session = FeedSession::new_online();
        let items = take(&mut session, &conn, "", 10).unwrap();
        let titles: Vec<String> = items.iter().map(item_title).collect();
        assert_eq!(titles, vec!["剑来"]);
    }

    #[test]
    fn cbz_is_skipped_only_when_switch_is_on() {
        let conn = memory_conn();
        insert_catalog(&conn, &["漫画甲"]);
        conn.execute(
            "UPDATE catalog_books SET extension = 'cbz' WHERE title = '漫画甲'",
            [],
        )
        .unwrap();
        let mut session = FeedSession::new_online();
        let items = take(&mut session, &conn, "", 10).unwrap();
        assert_eq!(items.len(), 1);

        store::save_settings(&conn, &json!({"zlib_hide_cbz": true})).unwrap();
        let mut session2 = FeedSession::new_online();
        let items2 = take(&mut session2, &conn, "", 10).unwrap();
        assert!(items2.is_empty());
    }
}

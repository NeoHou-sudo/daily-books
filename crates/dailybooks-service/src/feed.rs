//! 推荐流（`feed.*`）：按会话向后追加，滑到底自动继续加载。
//!
//! 阶段轮换：今日书单候选池 → 书库目录 → 历史下载。只读，不覆盖 `booklists`。
//! 会话内按书名去重（与前端 `title.trim()` 同口径），同一次浏览不出现重复书名。

use crate::{get_i64_or, require_str, AppService};
use dailybooks_core::{catalog, recommender, taxonomy, Booklist, CatalogBook, Snapshot};
use dailybooks_store as store;
use rusqlite::Connection;
use rand::Rng;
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
    /// 「换一批」：同语言组内打乱、今日书单随机起点、书库随机起始页。
    shuffle: bool,
}

impl FeedSession {
    /// 阶段顺序固定 `Online → Today → Catalog → Downloads`（v3.4 AC3/AC4：
    /// 即使今天有算法书单也从公开推荐开始，今日书单从 `Today` 阶段进入）。
    fn new(shuffle: bool) -> Self {
        Self {
            phase: Phase::Online,
            used: HashSet::new(),
            pending: VecDeque::new(),
            catalog_page: 0,
            catalog_pages: 0,
            catalog_loaded: false,
            online_loaded: false,
            today_loaded: false,
            shuffle,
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

/// 从 `douban_content` 读豆瓣评分（10 分制）与评分人数；没有返回 `(0.0, 0)`。
fn douban_fields(conn: &Connection, title: &str) -> (f64, i64) {
    let key = taxonomy::core_key(title);
    if key.is_empty() {
        return (0.0, 0);
    }
    match store::get_douban_content(conn, &key) {
        Ok(Some(content)) => (content.rating, content.votes),
        _ => (0.0, 0),
    }
}

/// 下载记录本身没有封皮：按书名去 `catalog_books` 找同一条（导入下载历史时会带上封皮）。
fn catalog_cover(conn: &Connection, title: &str) -> String {
    let key = taxonomy::core_key(title);
    if key.is_empty() {
        return String::new();
    }
    conn.query_row(
        "SELECT cover FROM catalog_books WHERE dedupe_key = ?1 AND cover <> '' LIMIT 1",
        rusqlite::params![key],
        |row| row.get::<_, String>(0),
    )
    .ok()
    .unwrap_or_default()
}

fn catalog_item(conn: &Connection, book: &CatalogBook) -> Value {
    let (douban_rating, douban_votes) = douban_fields(conn, &book.title);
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
        "cover": book.cover,
        "douban_rating": douban_rating,
        "douban_votes": douban_votes,
    })
}

fn download_item(conn: &Connection, row: &store::DownloadRecord) -> Value {
    let (douban_rating, douban_votes) = douban_fields(conn, &row.title);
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
        "cover": catalog_cover(conn, &row.title),
        "douban_rating": douban_rating,
        "douban_votes": douban_votes,
    })
}

/// 把快照里的公开推荐拼成推荐卡片：Z-Recommend 在前、热门在后，中文优先，
/// 再按口味期望分（`taste::expected_tags`）降序做稳定二次排序 —— 同语言块内口味好的在前，
/// 中文仍然整体排在非中文前面（阶段顺序不变，只在阶段内部调口味）。
fn online_items(conn: &Connection, snap: &Snapshot, owned: &HashSet<String>) -> VecDeque<Value> {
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
            let Some(item) = online_item(conn, raw, source, owned) else {
                continue;
            };
            items.push(item);
        }
    }
    // 中文优先（稳定排序：同档内保持原来的顺序）。
    items.sort_by_key(|item| language_rank(item));
    // 口味：书库 + 下载里出现过的标签权重高，期望分高的排前（稳定排序，不打乱语言块）。
    let taste_map = dailybooks_core::taste::load_taste(conn).unwrap_or_default();
    let prior = dailybooks_core::taste::library_prior(&{
        let mut library = catalog::library_rows(conn).unwrap_or_default();
        library.extend(catalog::snapshot_downloads(conn).unwrap_or_default());
        library
    });
    items.sort_by(|a, b| {
        let score_of = |item: &Value| -> f64 {
            let title = item.get("title").and_then(Value::as_str).unwrap_or("");
            let tags = dailybooks_core::tags::tag_book(title, "", "");
            dailybooks_core::taste::expected_tags(&tags, &taste_map, &prior)
        };
        score_of(b)
            .total_cmp(&score_of(a))
            .then_with(|| std::cmp::Ordering::Equal)
    });
    items.into_iter().collect()
}

/// 换一批：同语言块内打乱（中文仍在前），不同语言块之间不打乱。
fn shuffle_within_language_blocks(items: &mut Vec<Value>) {
    let mut start = 0usize;
    while start < items.len() {
        let rank = language_rank(&items[start]);
        let mut end = start + 1;
        while end < items.len() && language_rank(&items[end]) == rank {
            end += 1;
        }
        if end - start > 1 {
            // 自实现的 Fisher-Yates（不额外引入 rand 到 service 之外）。
            let mut i = end - start;
            while i > 1 {
                i -= 1;
                let j = rand::thread_rng().gen_range(0..=i);
                items.swap(start + i, start + j);
            }
        }
        start = end;
    }
}

fn online_item(conn: &Connection, raw: &Value, source: &str, owned: &HashSet<String>) -> Option<Value> {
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
    let (douban_rating, douban_votes) = douban_fields(conn, &title);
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
        "douban_rating": douban_rating,
        "douban_votes": douban_votes,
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
                    let mut items = online_items(conn, &snap, &owned);
                    if session.shuffle {
                        let mut vec: Vec<Value> = items.into_iter().collect();
                        shuffle_within_language_blocks(&mut vec);
                        items = vec.into_iter().collect();
                    }
                    session.pending = items;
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
                        let mut pending: VecDeque<Value> = source
                            .iter()
                            .filter_map(|book| serde_json::to_value(book).ok())
                            .filter(|value| value.is_object())
                            .map(|mut value| {
                                if let Some(obj) = value.as_object_mut() {
                                    let empty = obj
                                        .get("source_label")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .is_empty();
                                    if empty {
                                        obj.insert(
                                            "source_label".to_string(),
                                            Value::String("为你推荐".to_string()),
                                        );
                                    }
                                    let title = obj
                                        .get("title")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    let (douban_rating, douban_votes) =
                                        douban_fields(conn, &title);
                                    obj.insert(
                                        "douban_rating".to_string(),
                                        serde_json::json!(douban_rating),
                                    );
                                    obj.insert(
                                        "douban_votes".to_string(),
                                        serde_json::json!(douban_votes),
                                    );
                                }
                                value
                            })
                            .collect();
                        // 换一批：从随机下标开始循环取，池子顺序不变但起点变了。
                        if session.shuffle {
                            let len = pending.len();
                            if len > 1 {
                                let start = rand::thread_rng().gen_range(0..len);
                                pending.rotate_left(start);
                            }
                        }
                        session.pending = pending;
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
                // 换一批：随机起始页，避免每次都从第 1 页翻。
                if session.shuffle && !session.catalog_loaded {
                    let pages = catalog::search(
                        conn,
                        "",
                        "",
                        1,
                        CATALOG_PAGE_SIZE,
                        false,
                        "",
                        if base.is_empty() { None } else { Some(base) },
                    )
                    .map(|r| r.pages.max(1))
                    .unwrap_or(1);
                    if pages > 1 {
                        session.catalog_page = rand::thread_rng().gen_range(1..pages);
                    }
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
                    .map(|book| catalog_item(conn, book))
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
                let mut items: Vec<Value> = rows
                    .iter()
                    .filter(|row| row.ok && !row.title.trim().is_empty())
                    .map(|row| download_item(conn, row))
                    .collect();
                session.phase = Phase::Done;
                // 换一批：下载记录最多 200 条，随机 offset 循环取。
                if session.shuffle && items.len() > 1 {
                    let start = rand::thread_rng().gen_range(0..items.len());
                    let mut tail = items.split_off(start);
                    tail.extend(items);
                    items = tail;
                }
                session.pending = items.into_iter().collect();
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
    // 成人词表已停用（v3.4 AC10）：推荐流不再按「隐藏 18+」过滤，只保留 CBZ 漫画开关。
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
    // 「换一批」：shuffle=true 时同语言组内打乱、今日书单随机起点、书库随机起始页。
    let shuffle = params.get("shuffle").and_then(Value::as_bool).unwrap_or(false);

    // 阶段顺序固定 Online → Today → Catalog → Downloads：
    // 即使今天有算法书单，也从公开推荐开始（今日书单在 Today 阶段进入）。
    let mut session = FeedSession::new(shuffle);
    let phase = session.phase.as_str().to_string();
    let books = take(&mut session, &conn, &base, count)?;
    // v3.4 AC6：距上次豆瓣补齐超过 30 分钟，就在后台补一轮（不阻塞本次返回）。
    crate::douban_enrich::maybe_spawn(&conn, svc.db_path());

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

        let mut session = FeedSession::new(false);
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
        let mut session = FeedSession::new(false);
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

        let mut session = FeedSession::new(false);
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
        let mut session = FeedSession::new(false);
        let items = take(&mut session, &conn, "", 10).unwrap();
        // 阶段顺序固定：公开推荐（zrec + zhot）先出，再落到书库；
        // 同阶段内部会按口味排序，所以这里校验集合与阶段，不校验精确顺序。
        let titles: Vec<String> = items.iter().map(item_title).collect();
        assert_eq!(titles.len(), 4);
        assert_eq!(items[3]["source_label"], "书库");
        assert_eq!(items[3]["title"], "书库里的书");
        let online_titles: std::collections::BTreeSet<String> = titles
            .iter()
            .take(3)
            .cloned()
            .collect();
        assert_eq!(
            online_titles,
            ["Dune".to_string(), "Popular One".to_string(), "三体".to_string()]
                .into_iter()
                .collect()
        );
        assert!(!session.has_more());
        let online: Vec<String> = items
            .iter()
            .take(3)
            .map(|b| b["source_label"].as_str().unwrap().to_string())
            .collect();
        assert!(online.contains(&"Z-Library 推荐".to_string()), "{online:?}");
        assert!(online.contains(&"Z-Library 热门".to_string()), "{online:?}");
    }

    #[test]
    fn online_phase_is_chinese_first_and_stable() {
        let conn = memory_conn();
        seed_snapshot(&conn, &["English A", "中文甲", "English B", "中文乙"], &[]);
        let mut session = FeedSession::new(false);
        let items = take(&mut session, &conn, "", 10).unwrap();
        let titles: Vec<String> = items.iter().map(item_title).collect();
        // 语言块之间不重排：中文仍整体排在英文前，块内顺序保持稳定。
        assert_eq!(titles, vec!["中文甲", "中文乙", "English A", "English B"]);
    }

    #[test]
    fn online_phase_orders_by_taste_within_language_blocks() {
        // 书库全是男频 → 男频候选在同语言块内排到最前（v3.4 AC1 口味排序）。
        let conn = memory_conn();
        conn.execute(
            "INSERT INTO catalog_books(title, author, category, origin) \
             VALUES(?1, '辰东', '男频网文', 'library')",
            rusqlite::params!["神墓"],
        )
        .unwrap();
        dailybooks_core::taste::record_like_titles(&conn, &["神墓".to_string()]).unwrap();
        seed_snapshot(
            &conn,
            &["飞鸟集", "遮天", "凡人修仙传", "唐诗三百首"],
            &[],
        );
        let mut session = FeedSession::new(false);
        let items = take(&mut session, &conn, "", 10).unwrap();
        let titles: Vec<String> = items.iter().map(item_title).collect();
        // 男频（遮天 / 凡人修仙传）排到诗歌（飞鸟集 / 唐诗三百首）前面。
        assert!(
            titles[0].contains("遮天") || titles[0].contains("凡人"),
            "男频候选应排在最前：{titles:?}"
        );
        let poetry_idx = titles.iter().position(|t| t.contains("飞鸟集")).unwrap();
        let male_idx = titles.iter().position(|t| t.contains("遮天")).unwrap();
        assert!(male_idx < poetry_idx, "{titles:?}");
    }

    #[test]
    fn adult_titles_are_no_longer_filtered() {
        // v3.4 AC10：成人词表停用，「隐藏 18+」开关与过滤一起移除，
        // 无论设置写什么都不再过滤（词表常量与函数保留但推荐路径不使用）。
        let conn = memory_conn();
        seed_snapshot(&conn, &["某本（略）", "正常书", "Erotic Tales"], &[]);
        let mut session = FeedSession::new(false);
        let items = take(&mut session, &conn, "", 10).unwrap();
        assert_eq!(items.len(), 3, "成人标题不应再被过滤");

        // 老库残留的开关值也不影响
        store::save_settings(&conn, &json!({"zlib_hide_adult": true})).unwrap();
        let mut session2 = FeedSession::new(false);
        let items2 = take(&mut session2, &conn, "", 10).unwrap();
        assert_eq!(items2.len(), 3, "残留开关值也不能再过滤成人内容");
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
        let mut session = FeedSession::new(false);
        let items = take(&mut session, &conn, "", 10).unwrap();
        let titles: Vec<String> = items.iter().map(item_title).collect();
        assert_eq!(titles, vec!["剑来"]);
    }

    // ---------------------------------------------------------- v3.4 AC3：换一批

    #[test]
    fn shuffle_changes_the_order_but_keeps_the_same_pool() {
        let conn = memory_conn();
        let titles: Vec<String> = (1..=30).map(|i| format!("推荐书{i}")).collect();
        seed_snapshot(&conn, &titles.iter().map(String::as_str).collect::<Vec<_>>(), &[]);
        let first: Vec<String> = {
            let mut session = FeedSession::new(true);
            take(&mut session, &conn, "", 30)
                .unwrap()
                .iter()
                .map(item_title)
                .collect()
        };
        let second: Vec<String> = {
            let mut session = FeedSession::new(true);
            take(&mut session, &conn, "", 30)
                .unwrap()
                .iter()
                .map(item_title)
                .collect()
        };
        // 两次都是同一池子（集合相同），但起点不同 → 顺序不同。
        assert_eq!(
            first.iter().collect::<std::collections::BTreeSet<_>>(),
            second.iter().collect::<std::collections::BTreeSet<_>>(),
            "换一批只换顺序，不换池子"
        );
        // 口味分相同（都没学过分），所以随机起点必须真的改变顺序；
        // 跑 20 次里至少有几次不同。
        let mut different = 0usize;
        for _ in 0..20 {
            let mut session = FeedSession::new(true);
            let shuffled: Vec<String> = take(&mut session, &conn, "", 30)
                .unwrap()
                .iter()
                .map(item_title)
                .collect();
            if shuffled != first {
                different += 1;
            }
        }
        assert!(
            different >= 5,
            "shuffle 应让两次结果不同（20 次里只有 {different} 次不同）"
        );
    }

    #[test]
    fn shuffle_off_keeps_legacy_order() {
        let conn = memory_conn();
        seed_snapshot(&conn, &["甲", "乙", "丙", "丁"], &[]);
        let mut session = FeedSession::new(false);
        let items = take(&mut session, &conn, "", 10).unwrap();
        let titles: Vec<String> = items.iter().map(item_title).collect();
        // 老行为：不 shuffle 时保持快照顺序（同语言块内口味分相同 → 稳定）。
        assert_eq!(titles, vec!["甲", "乙", "丙", "丁"]);
    }

    #[test]
    fn shuffle_rotates_catalog_and_download_offset() {
        let conn = memory_conn();
        insert_catalog(&conn, &["甲", "乙", "丙", "丁", "戊", "己"]);
        store::insert_download(
            &conn,
            &store::NewDownload {
                title: "下载甲".to_string(),
                ok: true,
                ..Default::default()
            },
        )
        .unwrap();
        store::insert_download(
            &conn,
            &store::NewDownload {
                title: "下载乙".to_string(),
                ok: true,
                ..Default::default()
            },
        )
        .unwrap();
        // 不 shuffle：书库从第 1 页开始；shuffle：随机起始页（页大小 60，只有 1 页时
        // 随机区间为 1..1 → 仍是 1，行为安全）。
        let mut plain = FeedSession::new(false);
        plain.phase = Phase::Catalog;
        let plain_items = take(&mut plain, &conn, "", 3).unwrap();
        assert_eq!(plain_items.len(), 3);
        let mut shuffled = FeedSession::new(true);
        shuffled.phase = Phase::Catalog;
        let shuffled_items = take(&mut shuffled, &conn, "", 3).unwrap();
        assert_eq!(shuffled_items.len(), 3);
        // 下载阶段在书库后；两次都能取到全部下载记录。
        let mut to_downloads = FeedSession::new(true);
        to_downloads.phase = Phase::Downloads;
        let downloads: Vec<String> = take(&mut to_downloads, &conn, "", 10)
            .unwrap()
            .iter()
            .map(item_title)
            .collect();
        assert_eq!(
            downloads.iter().cloned().collect::<std::collections::BTreeSet<_>>(),
            ["下载甲".to_string(), "下载乙".to_string()]
                .into_iter()
                .collect()
        );
    }

    #[test]
    fn phase_order_is_fixed_even_when_booklist_exists() {
        // v3.4 AC3/AC4：即使今天有算法书单，也从公开推荐开始。
        let conn = memory_conn();
        insert_booklist(&conn, "2099-01-01", &["书单甲", "书单乙"]);
        seed_snapshot(&conn, &["推荐甲", "推荐乙"], &[]);
        let mut session = FeedSession::new(false);
        let items = take(&mut session, &conn, "", 10).unwrap();
        let titles: Vec<String> = items.iter().map(item_title).collect();
        assert_eq!(titles, vec!["推荐甲", "推荐乙", "书单甲", "书单乙"]);
        assert_eq!(items[0]["source_label"], "Z-Library 推荐");
        assert_eq!(items[2]["source_label"], "为你推荐");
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
        let mut session = FeedSession::new(false);
        let items = take(&mut session, &conn, "", 10).unwrap();
        assert_eq!(items.len(), 1);

        store::save_settings(&conn, &json!({"zlib_hide_cbz": true})).unwrap();
        let mut session2 = FeedSession::new(false);
        let items2 = take(&mut session2, &conn, "", 10).unwrap();
        assert!(items2.is_empty());
    }
}

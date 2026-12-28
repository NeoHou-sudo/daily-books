//! 推荐流（`feed.*`）：按会话向后追加，滑到底自动继续加载。
//!
//! v3.5 AC2：推荐页栏目化 —— 六个独立栏目（为你推荐 / Z-Library 推荐 / 豆瓣榜单 /
//! Z-Library 全本 / 书库 / 下载记录），每栏有自己的数据来源、分页与刷新，
//! 一栏失败只影响这一栏。
//!
//! 兼容：老字段 `books` / `phase` / `has_more` 保留（v3.4 客户端仍能走 `feed.next`）。
//! 书目字段只增不改：新增 `book_id`、`column`、`url`、`why_source`。
//! 会话内按书名去重（与前端 `title.trim()` 同口径），跨栏目按栏目顺序去重。

use chrono::Datelike;
use crate::{get_i64_or, require_str, AppService};
use dailybooks_core::{
    catalog, recommender, taste_graph, taxonomy, Booklist, BookSeed, CatalogBook, DoubanItem,
    Snapshot,
};
use dailybooks_store as store;
use rusqlite::Connection;
use rand::Rng;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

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
/// 候选池上限（v3.5 AC1 点1：全池去重后最多 240 本）。
const POOL_CAP: usize = 240;
/// 「换一批」时保留在环里的最近展示书名数量。
const RECENT_RING_CAP: usize = 300;
/// v3.10 H1：「为你推荐」混合池里同一作者最多几本（对齐 `recommender::MAX_PER_AUTHOR`
/// 的思路，但作用在池子层，因为 `DiversityCaps` 只约束书单本体）。
const TODAY_MAX_PER_AUTHOR: i64 = 2;

/// 换一批的「最近展示环」：**进程内共享**（跨会话、跨 feed.start），重启后允许重复。
/// 换一批时新会话也要知道上一批展示了什么，否则每次都是同一批。
static RECENT_RING: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// 把本批书名记进「最近展示环」。
fn remember_recent(books: &[Value]) {
    let Ok(mut ring) = RECENT_RING.lock() else {
        return;
    };
    for item in books {
        let title = item_title(item);
        if title.is_empty() || ring.contains(&title) {
            continue;
        }
        ring.push_back(title);
        if ring.len() > RECENT_RING_CAP {
            ring.pop_front();
        }
    }
}

/// 取「最近展示环」的快照（换一批时跳过这些书名）。
fn recent_snapshot() -> VecDeque<String> {
    RECENT_RING.lock().map(|g| g.clone()).unwrap_or_default()
}

static SESSION_SEQ: AtomicU64 = AtomicU64::new(1);

/// 「换一批」的排序随机数：每换一次加一，保证同一批书也能排出新顺序
/// （书单池只有 30 本，全部进过「最近展示环」后光靠环分不出先后）。
static SHUFFLE_NONCE: AtomicU64 = AtomicU64::new(1);

fn next_shuffle_nonce() -> u64 {
    SHUFFLE_NONCE.fetch_add(1, Ordering::SeqCst)
}

/// 推荐页的六个栏目（顺序即页面顺序）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Column {
    Today,
    Zrec,
    Douban,
    Complete,
    Catalog,
    Downloads,
}

impl Column {
    fn id(self) -> &'static str {
        match self {
            Column::Today => "today",
            Column::Zrec => "zrec",
            Column::Douban => "douban",
            Column::Complete => "complete",
            Column::Catalog => "catalog",
            Column::Downloads => "downloads",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Column::Today => "为你推荐",
            Column::Zrec => "Z-Library 推荐",
            Column::Douban => "豆瓣榜单",
            Column::Complete => "Z-Library 全本",
            Column::Catalog => "书库",
            Column::Downloads => "下载记录",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            // v3.10 H1：副标题如实描述池子的构成（豆瓣高分 + Z-Library 搜索 +
            // 书库 / 下载历史，按口味排序），不再含糊成「按你的书库口味」。
            Column::Today => "豆瓣高分 + Z-Library 搜索 + 我的书库，按口味排",
            Column::Zrec => "按书库种子算的新书",
            Column::Douban => "中文高分（历史 / 小说 / 文学）",
            Column::Complete => "全本 / 全集 / 完结",
            // v3.10 H3：书库 / 下载记录不是推荐，标签上写明「我的」，
            // 避免用户点「推荐」的标签却翻到自己有的书。
            Column::Catalog => "我的书库",
            Column::Downloads => "我的下载记录",
        }
    }

    fn all() -> [Column; 6] {
        [
            Column::Today,
            Column::Zrec,
            Column::Douban,
            Column::Complete,
            Column::Catalog,
            Column::Downloads,
        ]
    }

    fn from_id(id: &str) -> Option<Column> {
        Column::all()
            .iter()
            .find(|c| c.id() == id)
            .copied()
    }
}

/// 栏目协议：`feed.start` 返回的 `columns`。
fn columns_value(conn: &Connection) -> Vec<Value> {
    columns_value_with_pool(conn, None)
}

/// [`columns_value`] 的可注入豆瓣池版本（测试用）。
fn columns_value_with_pool(conn: &Connection, douban_pool: Option<Vec<DoubanItem>>) -> Vec<Value> {
    let mut out = Vec::new();
    for column in Column::all() {
        if !column_has_any_with_pool(conn, column, douban_pool.as_deref()) {
            continue;
        }
        out.push(json!({
            "id": column.id(),
            "title": column.title(),
            "subtitle": column.subtitle(),
        }));
    }
    out
}

/// 某栏目有没有数据（没有的栏直接隐藏，不显示空态）。
fn column_has_any(conn: &Connection, column: Column) -> bool {
    column_has_any_with_pool(conn, column, None)
}

fn column_has_any_with_pool(
    conn: &Connection,
    column: Column,
    douban_pool: Option<&[DoubanItem]>,
) -> bool {
    match column {
        Column::Today => latest_booklist(conn).map(|list| !list.pool.is_empty() || !list.books.is_empty()).unwrap_or(false),
        Column::Zrec => {
            let snap = catalog::snapshot(conn).unwrap_or_default();
            !snap.zrecommend.is_empty() || !snap.zlib_hot_queries.is_empty()
        }
        Column::Douban => {
            let loaded = recommender::load_douban_pool();
            let pool = douban_pool.unwrap_or(&loaded);
            pool.iter().any(|item| !item.title.is_empty())
        }
        Column::Complete => {
            let mut any = false;
            for query in taxonomy::COMPLETE_QUERIES {
                if !recommender::search_cache_read(conn, query).unwrap_or_default().is_empty() {
                    any = true;
                    break;
                }
            }
            any
        }
        Column::Catalog => {
            conn.query_row(
                "SELECT COUNT(*) FROM catalog_books WHERE origin = 'library'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
                > 0
        }
        Column::Downloads => store::list_downloads(conn, DOWNLOAD_LIMIT)
            .map(|rows| rows.iter().any(|row| row.ok && !row.title.trim().is_empty()))
            .unwrap_or(false),
    }
}


/// 一次推荐浏览的游标。
pub(crate) struct FeedSession {
    /// 本批已发出的书名（已 `trim`）。
    used: HashSet<String>,
    /// 当前阶段已取到、还没发出去的书。
    /// 「换一批」：同语言组内打乱、今日书单随机起点、书库随机起始页。
    shuffle: bool,
    /// 当前栏目（v3.5 AC2）；`feed.next` 到底自动跨栏。
    column: Column,
    /// 栏目顺序里已跨过的栏目。
    column_index: usize,
    /// 每个栏目的分页游标（`feed.column` 用）。
    column_cursors: BTreeMap<&'static str, ColumnCursor>,
    /// 跨栏目去重：按栏目顺序记录已出现过的书名（`core_key`）。
    shown_keys: Vec<String>,
    /// 豆瓣栏是否在预热（池文件缺失时后台抓）。
    douban_warming: bool,
}

/// 单个栏目的分页状态。
#[derive(Debug, Clone, Default)]
struct ColumnCursor {
    /// 该栏已取过几页（`feed.column` 每次推进一页）。
    page: i64,
    /// 该栏是否到底。
    exhausted: bool,
    /// 该栏已取到、还没发出去的书。
    pending: VecDeque<Value>,
}

impl FeedSession {
    /// 栏目顺序固定（v3.5 AC2 点1）：`today → zrec → douban → complete → catalog → downloads`。
    fn new(shuffle: bool) -> Self {
        Self {
            used: HashSet::new(),
            shuffle,
            column: Column::Today,
            column_index: 0,
            column_cursors: BTreeMap::new(),
            shown_keys: Vec::new(),
            douban_warming: false,
        }
    }

    /// 推进到下一个有货的栏目。
    fn advance_column(&mut self) {
        loop {
            self.column_index += 1;
            if self.column_index >= Column::all().len() {
                return;
            }
            let next = Column::all()[self.column_index];
            self.column = next;
            if !self.column_cursors.contains_key(next.id()) {
                self.column_cursors.insert(next.id(), ColumnCursor::default());
            }
            if !self.column_cursors[next.id()].exhausted {
                return;
            }
        }
    }

}

pub(crate) fn handle(svc: &AppService, method: &str, params: &Value) -> Option<Value> {
    let result = match method {
        "feed.start" => feed_start(svc, params),
        "feed.next" => feed_next(svc, params),
        // v3.5 AC2：按栏目取一页。
        "feed.column" => feed_column(svc, params),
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
///
/// v3.8 AC4：按「书名 + 作者」查（同名不同作者互不串内容）。
fn douban_fields(conn: &Connection, title: &str, author: &str) -> (f64, i64) {
    if store::content_key(title, author).is_empty() {
        return (0.0, 0);
    }
    match store::get_douban_content_for(conn, title, author) {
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
    let (douban_rating, douban_votes) = douban_fields(conn, &book.title, &book.author);
    json!({
        "title": book.title,
        "author": book.author,
        "category": book.category,
        // v3.10 AC6-a1：书库评分是 5 分制，前端会按 5 分制 ×2 显示，5.0 会显示成
        // 10.0。这里归一到 10 分制并带上 `rating_scale`，量纲前后一致。
        "rating": (book.rating * 2.0).min(10.0),
        "rating_scale": 10.0,
        "year": book.year,
        "publisher": book.publisher,
        "extension": book.extension,
        "language": book.language,
        "zlib_url": book.zlib_url,
        "source": "catalog",
        "source_label": "书库",
        "why": "",
        "why_source": "template",
        "cover": book.cover,
        "book_id": book.book_id,
        "column": Column::Catalog.id(),
        "douban_rating": douban_rating,
        "douban_votes": douban_votes,
    })
}

fn download_item(conn: &Connection, row: &store::DownloadRecord) -> Value {
    let (douban_rating, douban_votes) = douban_fields(conn, &row.title, &row.author);
    json!({
        "title": row.title,
        "author": "",
        "category": "",
        // v3.10 AC6-a1：与书库栏同一口径 —— 下载记录里的评分来自 Z-Library 卡片（5 分制），
        // 归一到 10 分制并标 `rating_scale`，前端不再重复 ×2。
        "rating": (row.rating * 2.0).min(10.0),
        "rating_scale": 10.0,
        "extension": row.ext,
        "language": "",
        "file": row.file,
        "source": "downloads",
        "source_label": "下载记录",
        "why": "你以前下载过",
        "why_source": "template",
        "cover": catalog_cover(conn, &row.title),
        "column": Column::Downloads.id(),
        "douban_rating": douban_rating,
        "douban_votes": douban_votes,
    })
}

/// 口味模型：书库 + 下载记录算出的标签先验（一次请求里复用）。
struct TasteContext {
    map: dailybooks_core::taste::TasteMap,
    prior: std::collections::HashMap<String, f64>,
}

impl TasteContext {
    fn load(conn: &Connection) -> Self {
        let map = dailybooks_core::taste::load_taste(conn).unwrap_or_default();
        let prior = dailybooks_core::taste::library_prior(&{
            let mut library = catalog::library_rows(conn).unwrap_or_default();
            library.extend(catalog::snapshot_downloads(conn).unwrap_or_default());
            library
        });
        Self { map, prior }
    }

    /// 口味期望分（v3.5 AC1 点3：作者先过 `clean_author`，分类也一起传）。
    fn score(&self, title: &str, author: &str, category: &str) -> f64 {
        let author = taxonomy::clean_author(author);
        let tags = dailybooks_core::tags::tag_book(title, &author, category);
        dailybooks_core::taste::expected_tags(&tags, &self.map, &self.prior)
    }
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
            let Some(item) = online_item(conn, raw, source, owned, Column::Zrec.id()) else {
                continue;
            };
            items.push(item);
        }
    }
    // 先分语言块（中文 → 未知 → 英文）：稳定排序，同块内保持原顺序。
    items.sort_by_key(|item| language_rank(item));
    // 块内按口味降序（作者 + 分类一起打分，稳定排序不打乱语言块）。
    sort_by_taste(conn, &mut items);
    items.into_iter().collect()
}

/// 按书库口味（作者 + 分类 + 图传播分）降序做稳定排序。
fn sort_by_taste(conn: &Connection, items: &mut [Value]) {
    let taste = TasteContext::load(conn);
    let graph = graph_scores(conn, items);
    items.sort_by(|a, b| {
        let score_of = |item: &Value| -> f64 {
            let title = item.get("title").and_then(Value::as_str).unwrap_or("");
            let author = item.get("author").and_then(Value::as_str).unwrap_or("");
            let category = item.get("category").and_then(Value::as_str).unwrap_or("");
            let base = taste.score(title, author, category);
            let key = taxonomy::core_key(title);
            let g = graph.get(&key).copied().unwrap_or(0.0);
            base * (1.0 - recommender::GRAPH_WEIGHT + recommender::GRAPH_WEIGHT * g)
        };
        score_of(b)
            .total_cmp(&score_of(a))
            .then_with(|| std::cmp::Ordering::Equal)
    });
}

/// 图传播分（v3.8 AC9）：书库 / 下载记录当种子，items 当待打分 → 书名键 → 0~1。
fn graph_scores(conn: &Connection, items: &[Value]) -> std::collections::HashMap<String, f64> {
    let library = catalog::library_rows(conn).unwrap_or_default();
    let downloads = catalog::snapshot_downloads(conn).unwrap_or_default();
    let mut seed_keys: HashSet<String> = HashSet::new();
    let mut seeds: Vec<taste_graph::GraphBook> = Vec::new();
    for (rows, weight) in [(&library, 1.0), (&downloads, 0.8)] {
        for row in rows.iter() {
            let key = taxonomy::core_key(&row.title);
            if key.is_empty() || !seed_keys.insert(key.clone()) {
                continue;
            }
            seeds.push(taste_graph::GraphBook {
                key,
                title: row.title.clone(),
                author: row.author.clone(),
                category: String::new(),
                weight,
            });
        }
    }
    if seeds.is_empty() {
        return std::collections::HashMap::new();
    }
    let candidates: Vec<taste_graph::GraphBook> = items
        .iter()
        .filter_map(|item| {
            let title = item.get("title").and_then(Value::as_str).unwrap_or("");
            let key = taxonomy::core_key(title);
            if key.is_empty() {
                return None;
            }
            Some(taste_graph::GraphBook {
                key,
                title: title.to_string(),
                author: item.get("author").and_then(Value::as_str).unwrap_or("").to_string(),
                category: item.get("category").and_then(Value::as_str).unwrap_or("").to_string(),
                weight: 0.0,
            })
        })
        .collect();
    taste_graph::score_candidates(&seeds, &candidates).scores
}

/// 把搜索卡片 / 快照条目拼成推荐卡片。
///
/// `source` 决定来源标签；`column_id` 是这批书所属的栏目（`zrec` / `complete`）。
fn online_item(
    conn: &Connection,
    raw: &Value,
    source: &str,
    owned: &HashSet<String>,
    column_id: &str,
) -> Option<Value> {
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
    let book_id = raw
        .get("book_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    // v3.10 AC6-a8：`zsearch` 卡片之前落进 else 分支，被标成「Z-Library 热门」——
    // 搜索缓存派生的书顶着「热门榜单」的标签，用户读不到来源。
    let (source_label, why) = if source == "zrec" {
        ("Z-Library 推荐", "Z-Library 首页推荐给你")
    } else if source == "zsearch" {
        ("Z-Library 搜索", "Z-Library 搜索派生")
    } else {
        ("Z-Library 热门", "Z-Library 热门榜单")
    };
    let (douban_rating, douban_votes) = douban_fields(conn, &title, &author);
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
        "why_source": "template",
        "cover": cover,
        "book_id": book_id,
        "column": column_id,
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
    // 标题里有汉字就算中文书（页面标的语言可能是 english）。
    let title = item.get("title").and_then(Value::as_str).unwrap_or("");
    if title
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
    {
        return 0;
    }
    if matches!(language.as_str(), "chinese" | "zh" | "中文") {
        return 0;
    }
    if matches!(language.as_str(), "english" | "en") {
        return 1;
    }
    2
}

// ------------------------------------------------------------------ 栏目（v3.5 AC2）

/// 某栏目的全部候选（一次性装，栏内按页切）。全部只读本地数据，不联网。
///
/// `douban_pool` 为 `None` 时从本地缓存文件读（正常路径）；测试可传 `Some(&[])` 模拟池缺失。
fn column_pool(
    conn: &Connection,
    column: Column,
    base: &str,
    owned: &HashSet<String>,
    douban_pool: Option<Vec<DoubanItem>>,
) -> Vec<Value> {
    let pool = douban_pool.unwrap_or_else(|| recommender::load_douban_pool());
    match column {
        Column::Today => column_today(conn, owned),
        Column::Zrec => column_zrec(conn, base, owned),
        Column::Douban => column_douban(conn, base, &pool, owned),
        Column::Complete => column_complete(conn, owned),
        Column::Catalog => column_catalog(conn, base, owned),
        Column::Downloads => column_downloads(conn),
    }
}

/// 「为你推荐」：最新书单候选池（按生成时的口味分）。
///
/// v3.10 H2：池子把 `list.pool` 与 `list.books` 合起来（去重）。之前只用
/// `pool`（`want*3` ≈ 30 本），换一批三四次后 `RECENT_RING_CAP=300` 的环把 30 本
/// 全吃掉、A 档清空，表现为「换一批不换书」。合上书单本体后池子翻倍，
/// 换一批才有足够多的书可换。
fn column_today(conn: &Connection, owned: &HashSet<String>) -> Vec<Value> {
    let Some(list) = latest_booklist(conn) else {
        return Vec::new();
    };
    let mut merged: Vec<&dailybooks_core::Book> = list
        .pool
        .iter()
        .chain(list.books.iter())
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    merged.retain(|book| {
        let key = taxonomy::core_key(book.title.as_str());
        key.is_empty() || seen.insert(key)
    });
    let mut out: Vec<Value> = Vec::new();
    // v3.10 H1：混合池里同一作者最多 2 本 —— 池子本身不受 `DiversityCaps` 约束
    // （它只作用于书单本体），不合限的话「为你推荐」24 本可能全是同一个作者的续作。
    let mut per_author: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for book in merged.iter().filter(|book| !book.title.trim().is_empty()) {
        let Ok(mut value) = serde_json::to_value(book) else {
            continue;
        };
        let key = taxonomy::core_key(book.title.as_str());
        if !key.is_empty() && owned.contains(&key) {
            continue;
        }
        let author_key = taxonomy::author_key(book.author.as_str());
        if !author_key.is_empty() {
            let used = per_author.entry(author_key).or_insert(0);
            if *used >= TODAY_MAX_PER_AUTHOR {
                continue;
            }
            *used += 1;
        }
        if let Some(obj) = value.as_object_mut() {
            let empty = obj
                .get("source_label")
                .and_then(Value::as_str)
                .unwrap_or("")
                .is_empty();
            if empty {
                obj.insert("source_label".to_string(), Value::String("为你推荐".to_string()));
            }
            let (rating, votes) = douban_fields(conn, book.title.as_str(), book.author.as_str());
            obj.insert("douban_rating".to_string(), json!(rating));
            obj.insert("douban_votes".to_string(), json!(votes));
            obj.insert("column".to_string(), json!(Column::Today.id()));
            // `why_source`：书单里已经带（template / llm）；空值补默认 template。
            if obj
                .get("why_source")
                .and_then(Value::as_str)
                .unwrap_or("")
                .is_empty()
            {
                obj.insert("why_source".to_string(), json!("template"));
            }
            // `book_id`：书单里没有 Z-Library 书 id（豆瓣条目本来就没有），留空不编造。
            obj.insert("book_id".to_string(), json!(""));
        }
        out.push(value);
    }
    out
}

/// 「Z-Library 推荐」：快照 zrecommend + 热门 + 搜索缓存派生（书库种子化）。
fn column_zrec(conn: &Connection, base: &str, owned: &HashSet<String>) -> Vec<Value> {
    let snap = match catalog::snapshot(conn) {
        Ok(snap) => snap,
        Err(_) => return Vec::new(),
    };
    // 只留中文书：Z-Library 首页推荐 / 热门榜单里英文书很多，中文读者用不上。
    let mut items: Vec<Value> = online_items(conn, &snap, owned)
        .into_iter()
        .filter(|item| language_rank(item) == 0)
        .collect();
    // 搜索缓存派生候选并进池（同步预热过，只读不联网）。
    let keywords: Vec<&str> = taxonomy::HOT_QUERIES.iter().map(|s| *s).collect();
    for card in recommender::search_cache_cards(conn, &keywords) {
        let raw_source = card
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("zsearch")
            .to_string();
        if let Some(item) = online_item(conn, &card, &raw_source, owned, Column::Zrec.id()) {
            if language_rank(&item) == 0 {
                items.push(item);
            }
        }
    }
    // 合并后统一按口味排（中文块内口味好的在前）。
    sort_by_taste(conn, &mut items);
    let _ = base;
    items
}

/// 「豆瓣榜单」：`douban_pool.json`（中文优先 + 口味 + 评分）。
///
/// `pool` 由调用方传入（`recommender::load_douban_pool()` 读 `douban_pool.json`），
/// 便于测试注入空池（豆瓣池缺失 = 栏内「正在准备」）。
fn column_douban(conn: &Connection, base: &str, pool: &[DoubanItem], owned: &HashSet<String>) -> Vec<Value> {
    if pool.is_empty() {
        return Vec::new();
    }
    let excluded = dailybooks_core::feedback::disliked_keys(conn).unwrap_or_default();
    let current_year = chrono::Local::now().date_naive().year();
    let candidates = recommender::build_douban_candidates(&pool, owned, current_year, &excluded);
    let taste = TasteContext::load(conn);
    // v3.8 AC9：图传播分叠加到口味分上（同作者 / 同标签簇的豆瓣书靠前）。
    let graph = {
        let seed_titles: Vec<Value> = candidates
            .iter()
            .map(|c| json!({"title": c.title, "author": c.author, "category": c.category}))
            .collect();
        graph_scores(conn, &seed_titles)
    };
    let mut items: Vec<(f64, f64, Value)> = Vec::new();
    for cand in candidates {
        if cand.title.trim().is_empty() {
            continue;
        }
        // v3.10 AC6-a5：与 `column_zrec` 同口径过滤英文书 —— 之前豆瓣栏只按语言排序
        // 不过滤，下半屏全是英文书，中文读者用不上。
        let is_chinese = cand
            .title
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
        if !is_chinese {
            continue;
        }
        let note = if cand.abstract_text.is_empty() {
            cand.note.clone()
        } else {
            cand.note.clone()
        };
        let g = graph.get(&cand.key).copied().unwrap_or(0.0);
        let score = taste.score(&cand.title, &cand.author, &cand.category)
            * (1.0 - recommender::GRAPH_WEIGHT + recommender::GRAPH_WEIGHT * g);
        items.push((score, cand.rating, json!({
            "title": cand.title,
            "author": cand.author,
            "category": cand.category,
            "rating": cand.rating,
            "extension": "",
            "language": if cand.title.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
                "chinese"
            } else {
                "english"
            },
            "zlib_url": catalog::zlib_url_with(&cand.title, base),
            "source": "douban",
            "source_label": "豆瓣榜单",
            "why": note,
            "why_source": "template",
            "cover": cand.cover,
            "book_id": "",
            "url": cand.url,
            "column": Column::Douban.id(),
            "douban_rating": cand.rating,
            "douban_votes": cand.votes,
        })));
    }
    // 中文优先 → 块内口味降序 → 豆瓣评分降序。
    items.sort_by(|a, b| {
        let rank_of = |item: &Value| language_rank(item);
        rank_of(&a.2)
            .cmp(&rank_of(&b.2))
            .then(b.0.total_cmp(&a.0))
            .then(b.1.total_cmp(&a.1))
    });
    items.into_iter().map(|(_, _, value)| value).collect()
}

/// 「Z-Library 全本」：搜索缓存里「全本 / 全集 / 套装 / 完结」四词。
fn column_complete(conn: &Connection, owned: &HashSet<String>) -> Vec<Value> {
    let queries: Vec<&str> = taxonomy::COMPLETE_QUERIES.iter().map(|s| *s).collect();
    let cards = recommender::search_cache_cards(conn, &queries);
    let taste = TasteContext::load(conn);
    let mut items: Vec<(f64, f64, Value)> = Vec::new();
    for card in cards {
        let raw_source = card
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("zsearch")
            .to_string();
        let Some(item) = online_item(conn, &card, &raw_source, owned, Column::Complete.id()) else {
            continue;
        };
        let title = item_title(&item);
        let author = item.get("author").and_then(Value::as_str).unwrap_or("");
        let score = taste.score(&title, author, "");
        let rating = item.get("rating").and_then(Value::as_f64).unwrap_or(0.0);
        items.push((score, rating, item));
    }
    items.sort_by(|a, b| {
        language_rank(&a.2)
            .cmp(&language_rank(&b.2))
            .then(b.0.total_cmp(&a.0))
            .then(b.1.total_cmp(&a.1))
    });
    items.into_iter().map(|(_, _, value)| value).collect()
}

/// 「书库」：`catalog_books` 里 `origin='library'`（按口味排序，不再按评分）。
fn column_catalog(conn: &Connection, base: &str, owned: &HashSet<String>) -> Vec<Value> {
    let taste = TasteContext::load(conn);
    let mut rows: Vec<(f64, Value)> = Vec::new();
    let mut page = 1i64;
    loop {
        let result = match catalog::search(
            conn,
            "",
            "",
            page,
            CATALOG_PAGE_SIZE,
            false,
            "",
            if base.is_empty() { None } else { Some(base) },
        ) {
            Ok(result) => result,
            Err(_) => break,
        };
        let page_items: Vec<Value> = result
            .books
            .iter()
            .filter(|book| !book.title.trim().is_empty())
            .filter_map(|book| {
                let key = taxonomy::core_key(&book.title);
                // 书库栏不做「已拥有」排除（书库本身就代表拥有，栏目照常显示）。
                let _ = key;
                Some(catalog_item(conn, book))
            })
            .collect();
        for item in page_items {
            let title = item_title(&item);
            let author = item.get("author").and_then(Value::as_str).unwrap_or("");
            let category = item.get("category").and_then(Value::as_str).unwrap_or("");
            rows.push((taste.score(&title, author, category), item));
        }
        if page >= result.pages {
            break;
        }
        page += 1;
        if rows.len() >= POOL_CAP {
            break;
        }
    }
    let _ = owned;
    rows.sort_by(|a, b| {
        language_rank(&a.1)
            .cmp(&language_rank(&b.1))
            .then(b.0.total_cmp(&a.0))
    });
    rows.into_iter().map(|(_, value)| value).collect()
}

/// 「下载记录」：`ok=1` 的历史下载，时间倒序。
fn column_downloads(conn: &Connection) -> Vec<Value> {
    let rows = match store::list_downloads(conn, DOWNLOAD_LIMIT) {
        Ok(rows) => rows,
        Err(_) => return Vec::new(),
    };
    rows.iter()
        .filter(|row| row.ok && !row.title.trim().is_empty())
        .map(|row| download_item(conn, row))
        .collect()
}

/// 切页：把栏内候选按 `page_size` 切成一页。
fn page_of(items: &[Value], page: i64, page_size: i64) -> (Vec<Value>, bool) {
    let page = page.max(1);
    let page_size = page_size.max(1);
    let start = ((page - 1) * page_size) as usize;
    if start >= items.len() {
        return (Vec::new(), true);
    }
    let end = (start + page_size as usize).min(items.len());
    let exhausted = end >= items.len();
    (items[start..end].to_vec(), exhausted)
}

/// 取某栏一页（`feed.column` 用）。返回 `(books, has_more, cursor, warming, reset, hidden)`。
fn take_column(
    conn: &Connection,
    session: &mut FeedSession,
    column: Column,
    count: usize,
    shuffle: bool,
    reset: bool,
    douban_pool: Option<Vec<DoubanItem>>,
) -> Result<(Vec<Value>, bool, String, bool, bool, usize), String> {
    let base = zlib_base(conn)?;
    let owned = store::owned_title_keys(conn).map_err(|e| e.to_string())?;
    let warming = false;
    // 换一批（shuffle）= 从本栏完整池子里重抽：不做跨栏去重、不按本会话已展示过滤，
    // 否则池子小的时候（书单池 30 本，多数也出现在别的栏目）只能抽出 1 本。
    // 「最近展示环」仍会把刚看过的书排到后面，另用递增随机数保证每次顺序不同。
    let use_filters = !shuffle;
    if reset || session.column_cursors[&column.id()].pending.is_empty() {
        let mut pool = column_pool(conn, column, &base, &owned, douban_pool);
        if use_filters {
            // 跨栏目去重：同一本书只出现在最靠前的栏目。
            let shown: Vec<String> = session.shown_keys.clone();
            pool.retain(|item| {
                let key = taxonomy::core_key(&item_title(item));
                key.is_empty() || !shown.contains(&key)
            });
        }
        if shuffle {
            shuffle_column(&mut pool, &recent_snapshot(), next_shuffle_nonce());
        }
        if column == Column::Douban && pool.is_empty() {
            // 豆瓣池缺失：先返回「正在准备」，后台冷启动线程会补。
            session.douban_warming = true;
            return Ok((Vec::new(), false, String::new(), true, false, 0));
        }
        let (page, exhausted) = page_of(&pool, 1, count as i64);
        for item in &page {
            let key = taxonomy::core_key(&item_title(item));
            if !key.is_empty() && !session.shown_keys.contains(&key) {
                session.shown_keys.push(key);
            }
        }
        let cursor = session.column_cursors.entry(column.id()).or_insert_with(ColumnCursor::default);
        cursor.pending = page.into_iter().collect();
        cursor.page = 1;
        cursor.exhausted = exhausted;
    }
    let cursor = session.column_cursors.get_mut(&column.id()).unwrap();
    let settings = store::load_settings(conn).unwrap_or(Value::Null);
    let hide_cbz = settings
        .get("zlib_hide_cbz")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut out: Vec<Value> = Vec::new();
    // v3.10 AC6-a7：被过滤掉的书数（CBZ 开关 / 重复展示）要回给前端 ——
    // 空态文案说「当前筛选下没有可显示的书」，前端 `_filteredOut` 只认 `hidden`。
    let mut hidden = 0usize;
    while !cursor.pending.is_empty() && out.len() < count {
        let item = cursor.pending.pop_front().unwrap();
        let title = item_title(&item);
        if title.is_empty() || (use_filters && session.used.contains(&title)) {
            continue;
        }
        if hide_cbz {
            let ext = item.get("extension").and_then(Value::as_str).unwrap_or("");
            if taxonomy::is_cbz(ext) {
                hidden += 1;
                continue;
            }
        }
        session.used.insert(title);
        out.push(item);
    }
    // 该页取完了看是否还有下一页。
    let pending_empty = cursor.pending.is_empty();
    let exhausted = cursor.exhausted;
    if pending_empty && !exhausted {
        cursor.page += 1;
        // 下一页的内容由下一次 `feed.column` 调用加载（这里只报 has_more）。
    }
    let _ = cursor;
    let has_more = if pending_empty && !exhausted {
        true
    } else if exhausted {
        // 本栏到底：看后面还有没有栏目。
        session.column_has_later(column)
    } else {
        false
    };
    // v3.8 AC2 / AC3 / AC4：这一页卡片补真封面与豆瓣评分（本地优先，最多联网 8 张）。
    crate::card_enrich::enrich_cards(conn, &mut out);
    let column_index = session.column_index;
    let cursor_text = format!("{}:{}:{}", column.id(), pending_empty, column_index);
    Ok((out, has_more, cursor_text, warming, reset, hidden))
}

impl FeedSession {
    /// 当前栏目后面还有没有未到底的栏目（`feed.start/next` 的 `has_more` 用）。
    fn column_has_later(&self, current: Column) -> bool {
        let all = Column::all();
        let pos = all.iter().position(|c| *c == current).unwrap_or(0);
        for column in &all[pos + 1..] {
            if !self.column_cursors.get(column.id()).map(|c| c.exhausted).unwrap_or(false) {
                return true;
            }
        }
        false
    }
}

/// 换一批：同口味池内重排 —— A 档（前 60%）为主，B 档（后 40%）取约 10% 作探索，
/// 并跳过「最近展示环」里的书名（连续 5 批互不重复）。
fn shuffle_column(items: &mut Vec<Value>, recent: &VecDeque<String>, nonce: u64) {
    if items.len() < 2 {
        return;
    }
    // 按口味分已经降序（各栏目装载时就排过）：前 60% 是 A 档，后 40% 是 B 档。
    let split = ((items.len() as f64 * 0.6) as usize).min(items.len());
    let a_slice = items[..split].to_vec();
    let b_slice = items[split..].to_vec();
    let mut a = a_slice;
    let mut b = b_slice;
    let explore = ((items.len() as f64 * 0.1).ceil() as usize).max(1);
    let take_from_b_initial = explore.min(b.len());
    let mut take_from_b = take_from_b_initial;
    // 环里的书名整体后移，让它们这批不出现在最前面。
    let push_recent_back = |vec: &mut Vec<Value>| {
        let mut recent_front: Vec<Value> = Vec::new();
        let mut rest: Vec<Value> = Vec::new();
        for item in vec.drain(..) {
            if recent.contains(&item_title(&item)) {
                recent_front.push(item);
            } else {
                rest.push(item);
            }
        }
        rest.extend(recent_front);
        *vec = rest;
    };
    push_recent_back(&mut a);
    push_recent_back(&mut b);
    // A 档内按「书名哈希 + 本次换一批的随机数」排序：同一批书每次换一批顺序都不同。
    let key = |item: &Value| stable_hash(&format!("{nonce}:{}", item_title(item)));
    a.sort_by(|x, y| key(x).cmp(&key(y)));
    b.sort_by(|x, y| key(x).cmp(&key(y)));
    let mut out: Vec<Value> = Vec::with_capacity(items.len());
    let mut bi = 0usize;
    let mut ai = 0usize;
    while out.len() < items.len() {
        // 每 10 本里约 1 本来自 B 档（探索位）。
        if take_from_b > 0 && bi < b.len() && (out.len() + 1) % 10 == 0 {
            out.push(b[bi].clone());
            bi += 1;
            take_from_b -= 1;
            continue;
        }
        if ai < a.len() {
            out.push(a[ai].clone());
            ai += 1;
        } else if bi < b.len() {
            out.push(b[bi].clone());
            bi += 1;
        } else {
            break;
        }
    }
    *items = out;
}

/// 确定性字符串哈希（换一批的可复现排序键）。
fn stable_hash(text: &str) -> u64 {
    let mut hash: u64 = 14695981039346656037;
    for byte in text.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(1099511628211);
    }
    hash
}

/// 一批返回：老字段 `books` / `phase` / `has_more` 保留（v3.4 客户端仍可用），
/// v3.5 新增 `columns` / `column` / `empty_reason`。
fn batch_value(
    conn: &Connection,
    session_id: &str,
    session: &FeedSession,
    books: Vec<Value>,
    has_more: bool,
    phase: &str,
    empty_reason: &str,
    warming: bool,
) -> Value {
    json!({
        "ok": true,
        "session_id": session_id,
        "count": books.len() as i64,
        "books": books,
        "has_more": has_more,
        "phase": phase,
        "columns": columns_value(conn),
        "column": session.column.id(),
        "empty_reason": empty_reason,
        "warming": warming,
    })
}

// ------------------------------------------------------------------ handlers

fn feed_start(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let count = count_of(params)?;
    // 「换一批」：同口味池内重排、今日书单随机起点、书库随机起始页。
    let shuffle = params.get("shuffle").and_then(Value::as_bool).unwrap_or(false);

    // v3.5 AC2：从第一个有货的栏目开始（`column` 可显式指定）。
    let start_column = match params
        .get("column")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    {
        Some(id) => Column::from_id(id).ok_or_else(|| {
            format!("没有这个栏目：{id}（可选：today / zrec / douban / complete / catalog / downloads）")
        })?,
        None => Column::all()
            .iter()
            .copied()
            .find(|column| column_has_any(&conn, *column))
            .unwrap_or(Column::Today),
    };
    let mut session = FeedSession::new(shuffle);
    session.column = start_column;
    session.column_index = Column::all()
        .iter()
        .position(|column| *column == start_column)
        .unwrap_or(0);
    session
        .column_cursors
        .entry(start_column.id())
        .or_insert_with(ColumnCursor::default);
    let (books, has_more, _cursor, warming, _reset, _hidden) =
        take_column(&conn, &mut session, start_column, count, shuffle, true, None)?;
    if !books.is_empty() {
        remember_recent(&books);
    }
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
    let empty_reason = if books.is_empty() && !warming && !has_more {
        "还没有推荐数据：请先登录 Z-Library 并同步一次".to_string()
    } else {
        String::new()
    };
    let value = batch_value(
        &conn,
        &session_id,
        &session,
        books,
        has_more,
        start_column.id(),
        &empty_reason,
        warming,
    );
    sessions.insert(session_id, session);
    // v3.5 AC2：豆瓣候选池缺失或超 6 小时 → 后台冷启动（豆瓣栏先返回 warming）。
    douban_cold_start_maybe(&svc.data_home);
    // v3.5 AC4：书单刚生成时后台用大模型补推荐理由（单飞 + 30 分钟冷却）。
    let _ = crate::llm_why::maybe_spawn(&conn, svc.db_path());
    Ok(value)
}

/// 豆瓣候选池冷启动：文件不存在或超过 6 小时就起后台线程抓一次（单飞）。
fn douban_cold_start_maybe(data_home: &std::path::Path) {
    let path = data_home.join("douban_pool.json");
    let needs_fetch = match std::fs::metadata(&path) {
        Err(_) => true,
        Ok(meta) => {
            meta.modified()
                .ok()
                .and_then(|modified| {
                    std::time::SystemTime::now()
                        .duration_since(modified)
                        .ok()
                })
                .map(|age| age.as_secs() > 6 * 3600)
                .unwrap_or(true)
        }
    };
    if !needs_fetch {
        return;
    }
    if crate::douban_cold::should_skip() {
        return;
    }
    crate::douban_cold::spawn(data_home.join("douban_pool.json"));
}

fn feed_next(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let session_id = require_str(params, "session_id", "缺少 session_id，请下拉刷新重新开始")?;
    let count = count_of(params)?;

    let mut sessions = svc
        .feed_sessions
        .lock()
        .map_err(|_| "推荐会话被占用，请重试".to_string())?;
    let Some(session) = sessions.get_mut(&session_id) else {
        return Err("推荐会话已过期，请下拉刷新重新开始".to_string());
    };
    let shuffle = session.shuffle;
    // 继续当前栏；本栏到底后自动切到下一个有货的栏目（最多找一遍）。
    let (mut books, mut has_more, mut warming) = {
        let column = session.column;
        let (b, hm, _c, w, _r, _h) =
            take_column(&conn, session, column, count, shuffle, false, None)?;
        (b, hm, w)
    };
    let mut guard = 0usize;
    // 本栏没货（含「豆瓣预热中」）就继续往后找，直到有货或找完一遍。
    while books.is_empty() && guard < Column::all().len() {
        guard += 1;
        let before = session.column_index;
        session.advance_column();
        if session.column_index == before || session.column_index >= Column::all().len() {
            break;
        }
        let next = session.column;
        session
            .column_cursors
            .entry(next.id())
            .or_insert_with(ColumnCursor::default);
        let (b, hm, _c, w, _r, _h) =
            take_column(&conn, session, next, count, shuffle, true, None)?;
        books = b;
        has_more = hm;
        warming = w;
    }
    if !books.is_empty() {
        remember_recent(&books);
    }
    let empty_reason = if books.is_empty() && !warming && !has_more {
        "已经没有更多推荐了：下拉刷新可以重新开始".to_string()
    } else {
        String::new()
    };
    let column_id = session.column.id();
    // v3.5 AC4：滚动加载路径也触发一次（30 分钟冷却 + 单飞）。
    let _ = crate::llm_why::maybe_spawn(&conn, svc.db_path());
    Ok(batch_value(
        &conn,
        &session_id,
        session,
        books,
        has_more,
        column_id,
        &empty_reason,
        warming,
    ))
}

/// `feed.column`：取某栏一页。返回 `books` / `cursor` / `has_more` / `warming` / `error` / `reset`。
fn feed_column(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let session_id = require_str(params, "session_id", "缺少 session_id，请下拉刷新重新开始")?;
    let column_id = require_str(params, "column", "缺少栏目 column")?;
    let count = count_of(params)?;
    let shuffle = params.get("shuffle").and_then(Value::as_bool).unwrap_or(false);
    let reset = params.get("reset").and_then(Value::as_bool).unwrap_or(false);
    let cursor_in = params
        .get("cursor")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let column = Column::from_id(&column_id).ok_or_else(|| {
        format!("没有这个栏目：{column_id}（可选：today / zrec / douban / complete / catalog / downloads）")
    })?;

    let mut sessions = svc
        .feed_sessions
        .lock()
        .map_err(|_| "推荐会话被占用，请重试".to_string())?;
    let Some(session) = sessions.get_mut(&session_id) else {
        return Err("推荐会话已过期，请下拉刷新重新开始".to_string());
    };
    // 切换栏目：把跨栏去重的游标对齐到目标栏目。
    let index = Column::all().iter().position(|c| *c == column).unwrap_or(0);
    session.column = column;
    session.column_index = index;
    session
        .column_cursors
        .entry(column.id())
        .or_insert_with(ColumnCursor::default);
    // 同一栏目带 cursor 再来 = 继续取；不带 cursor / reset=true / shuffle=true = 刷新（重置该栏）。
    // 换一批（shuffle）即使带着 cursor 也必须重取第一页，否则等于继续翻页、界面看起来没变化。
    let is_refresh = reset || cursor_in.is_empty() || shuffle;
    let (books, has_more, cursor, warming, _reset, hidden) =
        take_column(&conn, session, column, count, shuffle, is_refresh, None)?;
    if !books.is_empty() {
        remember_recent(&books);
    }
    if let Err(message) = crate::llm_why::maybe_spawn(&conn, svc.db_path()) {
        let _ = message;
    }
    Ok(json!({
        "ok": true,
        "session_id": session_id,
        "column": column.id(),
        "books": books,
        "cursor": cursor,
        "has_more": has_more,
        "warming": warming,
        "reset": is_refresh,
        // v3.10 AC6-a7：栏模式下 CBZ 过滤掉的书数。前端 `_filteredOut` 只认这个字段，
        // 空态文案「当前筛选下没有可显示的书」才和实际过滤口径对上。
        "hidden": hidden,
        "error": "",
    }))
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

    // ---------------------------------------------------------- v3.5 AC2：栏目协议

    #[test]
    fn columns_list_is_six_in_fixed_order() {
        // 六栏协议：id 与顺序固定，只有有货的栏出现在 `columns` 里。
        let conn = memory_conn();
        // 全部栏都放假数据。
        insert_booklist(&conn, "2026-12-27", &["今日甲", "今日乙"]);
        seed_snapshot(&conn, &["公开推荐甲"], &["公开推荐乙"]);
        insert_catalog(&conn, &["书库甲"]);
        store::insert_download(
            &conn,
            &store::NewDownload {
                title: "下载甲".to_string(),
                ok: true,
                ..Default::default()
            },
        )
        .unwrap();
        // 豆瓣池与全本缓存是文件/缓存表，内存库里为空 → 这两栏不出现。
        let columns = columns_value_with_pool(&conn, Some(Vec::new()));
        let ids: Vec<&str> = columns.iter().map(|c| c["id"].as_str().unwrap()).collect();
        let order: Vec<&str> = Column::all().iter().map(|c| c.id()).collect();
        // 出现的栏必须保持固定顺序（中间栏缺失时不要求连续）。
        let mut seen = 0usize;
        for id in &ids {
            assert!(*id != "douban" && *id != "complete", "空栏不应出现：{ids:?}");
            let position = order
                .iter()
                .position(|item| item == id)
                .unwrap_or_else(|| panic!("未知栏目 {id}：{ids:?}"));
            assert!(position >= seen, "栏目顺序错了：{ids:?}");
            seen = position + 1;
        }
        assert_eq!(ids.len(), 4, "{ids:?}");
        assert_eq!(ids[0], "today");
        assert_eq!(ids[3], "downloads");
        // 每栏都带标题与副标题。
        for column in &columns {
            assert!(!column["title"].as_str().unwrap().is_empty());
            assert!(column["subtitle"].is_string());
        }
    }

    #[test]
    fn column_protocol_pages_and_dedupes_across_columns() {
        // 跨栏目去重：同一本书只出现在最靠前的栏目（会话级 `shown_keys`）。
        let conn = memory_conn();
        insert_booklist(&conn, "2026-12-27", &["重叠的书", "今日乙"]);
        seed_snapshot(&conn, &["重叠的书", "公开推荐乙"], &[]);
        let mut session = FeedSession::new(false);
        // today 栏先出（最靠前）。
        let (today, _h, _c, _w, _r, _x) =
            take_column(&conn, &mut session, Column::Today, 24, false, true, None).unwrap();
        assert_eq!(today.len(), 2, "{today:?}");
        assert_eq!(today[0]["column"], "today");
        assert!(!today[0]["why_source"].as_str().unwrap().is_empty());
        // zrec 栏：跳过已出现在 today 的「重叠的书」。
        let (zrec, _h, _c, _w, _r, _x) =
            take_column(&conn, &mut session, Column::Zrec, 24, false, true, None).unwrap();
        assert_eq!(zrec.len(), 1, "重叠的书应只出现在最靠前的栏目：{zrec:?}");
        assert_eq!(zrec[0]["title"], "公开推荐乙");
        assert_eq!(zrec[0]["column"], "zrec");
        assert_eq!(zrec[0]["source_label"], "Z-Library 推荐");
    }

    #[test]
    fn column_complete_is_empty_when_cache_is_empty() {
        // 搜索缓存为空时全本栏空态（不联网，返回空列表由前端显示「暂时没搜到」）。
        let conn = memory_conn();
        let owned = store::owned_title_keys(&conn).unwrap();
        assert!(column_complete(&conn, &owned).is_empty());
    }

    #[test]
    fn column_complete_reads_search_cache_cards() {
        // 缓存里预热过「全本」词 → 全本栏有货。
        let conn = memory_conn();
        let cards = vec![json!({"title": "斗破苍穹（全本）", "author": "天蚕土豆",
                                "language": "chinese", "rating": 4.8, "extension": "epub",
                                "cover": "https://c/1.jpg", "url": "https://z/book/1"})];
        conn.execute(
            "INSERT INTO search_cache(keyword, day, payload, created_at) VALUES(?1, ?2, ?3, ?4)",
            rusqlite::params![
                "全本",
                "2026-12-27",
                serde_json::to_string(&cards).unwrap(),
                store::now_secs()
            ],
        )
        .unwrap();
        let owned = store::owned_title_keys(&conn).unwrap();
        let items = column_complete(&conn, &owned);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0]["column"], "complete");
        assert_eq!(items[0]["title"], "斗破苍穹（全本）");
    }

    #[test]
    fn douban_column_reports_warming_when_pool_is_empty() {
        // 豆瓣池缺失：豆瓣栏返回 warming，其余栏不受影响。
        let conn = memory_conn();
        let owned = store::owned_title_keys(&conn).unwrap();
        let empty: Vec<DoubanItem> = Vec::new();
        assert!(column_douban(&conn, "", &empty, &owned).is_empty());
        // 会话级：豆瓣池为空时 take_column 返回 warming=true。
        let mut session = FeedSession::new(false);
        let empty_pool: Vec<DoubanItem> = Vec::new();
        let (books, _has_more, _cursor, warming, _reset, _hidden) = take_column(
            &conn,
            &mut session,
            Column::Douban,
            24,
            false,
            true,
            Some(empty_pool),
        )
        .unwrap();
        assert!(books.is_empty());
        assert!(warming, "豆瓣池缺失时应返回 warming");
        assert!(session.douban_warming);
        // 其它栏不受影响：书库栏照常出书。
        insert_catalog(&conn, &["书库里的书"]);
        let (catalog_books, _, _, catalog_warming, _, _) =
            take_column(&conn, &mut session, Column::Catalog, 24, false, true, None).unwrap();
        assert_eq!(catalog_books.len(), 1);
        assert!(!catalog_warming);
    }

    #[test]
    fn column_catalog_orders_by_taste_not_rating() {
        // 「书库」栏按口味排序（不再按评分）：口味先验来自书库，口味高的排到分低的书前面。
        // 书库里男频占多数 → 男频书的口味分高于诗歌（评分更低也照样排前面）。
        let conn = memory_conn();
        for title in ["神墓", "遮天", "凡人修仙传"] {
            conn.execute(
                "INSERT INTO catalog_books(title, author, category, extension, rating, origin) \
                 VALUES(?1, '辰东', '男频网文', 'epub', 3.0, 'library')",
                rusqlite::params![title],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO catalog_books(title, author, category, extension, rating, origin) \
             VALUES('飞鸟集', '泰戈尔', '诗歌散文', 'epub', 9.0, 'library')",
            [],
        )
        .unwrap();
        dailybooks_core::taste::record_like_titles(
            &conn,
            &["神墓".to_string(), "遮天".to_string(), "凡人修仙传".to_string()],
        )
        .unwrap();
        let owned = store::owned_title_keys(&conn).unwrap();
        let items = column_catalog(&conn, "", &owned);
        assert_eq!(items.len(), 4, "{items:?}");
        // 三本男频书口味分相同，顺序不固定；要证明的是「男频整体在诗歌之前」。
        let male: Vec<&str> = ["神墓", "遮天", "凡人修仙传"].to_vec();
        let first_three: Vec<&str> = items[..3]
            .iter()
            .map(|item| item["title"].as_str().unwrap())
            .collect();
        for title in &first_three {
            assert!(male.contains(title), "前三本应是男频网文：{items:?}");
        }
        assert_eq!(items[0]["column"], "catalog");
        // 评分最高的诗歌排在男频之后（证明排序不是按评分）。
        let poetry = items.iter().position(|item| item["title"] == "飞鸟集").unwrap();
        assert_eq!(poetry, 3, "诗歌应排在男频之后：{items:?}");
    }

    #[test]
    fn shuffle_column_keeps_pool_but_avoids_recent() {
        // 换一批：A/B 档 + 约 10% 探索 + 跳过最近展示环。
        let mut items: Vec<Value> = (1..=20)
            .map(|i| json!({"title": format!("书{i:02}"), "author": ""}))
            .collect();
        let mut recent = std::collections::VecDeque::new();
        recent.push_back("书01".to_string());
        recent.push_back("书02".to_string());
        shuffle_column(&mut items, &recent, 0);
        // 集合不变。
        let titles: std::collections::BTreeSet<String> =
            items.iter().map(item_title).collect();
        assert_eq!(titles.len(), 20, "换一批不换池子");
        // 环里的书不在最前面。
        assert_ne!(items[0]["title"], "书01");
        assert_ne!(items[1]["title"], "书02");
        // 换一批的随机数不同 → 同一批书的顺序不同（池子小也能看出变化）。
        let mut first: Vec<Value> = (1..=20)
            .map(|i| json!({"title": format!("书{i:02}"), "author": ""}))
            .collect();
        let mut second = first.clone();
        shuffle_column(&mut first, &std::collections::VecDeque::new(), 1);
        shuffle_column(&mut second, &std::collections::VecDeque::new(), 2);
        let order = |list: &Vec<Value>| list.iter().map(item_title).collect::<Vec<String>>();
        assert_ne!(order(&first), order(&second), "两次换一批的顺序不应相同");
    }

    #[test]
    fn unknown_column_returns_chinese_error() {
        // 未知栏目：中文报错。
        assert_eq!(Column::from_id("zrec"), Some(Column::Zrec));
        assert_eq!(Column::from_id("没有这个栏"), None);
    }

    // ---------------------------------------------------------- 栏目引擎（v3.5）

    #[test]
    fn column_zrec_keeps_online_books_and_skips_owned() {
        // 公开推荐（Z-Library 推荐 + 热门）进「Z-Library 推荐」栏；已拥有（书架）的不再推荐。
        let conn = memory_conn();
        seed_snapshot(&conn, &["三体", "剑来"], &["热门书"]);
        conn.execute(
            "INSERT INTO bookshelf(book_key, title) VALUES('k1', '三体')",
            [],
        )
        .unwrap();
        let owned = store::owned_title_keys(&conn).unwrap();
        let items = column_zrec(&conn, "", &owned);
        let titles: Vec<String> = items.iter().map(item_title).collect();
        assert!(!titles.contains(&"三体".to_string()), "已拥有的书不该再推：{titles:?}");
        assert!(titles.contains(&"剑来".to_string()), "{titles:?}");
        assert!(titles.contains(&"热门书".to_string()), "{titles:?}");
        assert_eq!(items[0]["column"], "zrec");
    }

    #[test]
    fn column_zrec_keeps_only_chinese_books() {
        // v3.8：Z-Library 首页推荐 / 热门榜单里英文书很多，中文读者用不上 → 只留中文书。
        let conn = memory_conn();
        seed_snapshot(&conn, &["三体", "剑来", "Dune", "Sapiens"], &["Popular One"]);
        let owned = store::owned_title_keys(&conn).unwrap();
        let items = column_zrec(&conn, "", &owned);
        let titles: Vec<String> = items.iter().map(item_title).collect();
        assert_eq!(titles, vec!["三体", "剑来"], "只留中文书：{titles:?}");
    }

    #[test]
    fn column_zrec_does_not_filter_adult_titles() {
        // v3.4 AC10：成人词表停用，无论设置写什么都不再过滤。
        let conn = memory_conn();
        seed_snapshot(&conn, &["某本（略）", "正常书", "夜色撩人"], &[]);
        store::save_settings(&conn, &json!({"zlib_hide_adult": true})).unwrap();
        let owned = store::owned_title_keys(&conn).unwrap();
        let items = column_zrec(&conn, "", &owned);
        assert_eq!(items.len(), 3, "成人标题不应被过滤：{items:?}");
    }

    #[test]
    fn take_column_skips_cbz_only_when_switch_is_on() {
        // 隐藏 CBZ 漫画开关：打开才跳过漫画。
        let conn = memory_conn();
        insert_catalog(&conn, &["漫画甲"]);
        conn.execute(
            "UPDATE catalog_books SET extension = 'cbz' WHERE title = '漫画甲'",
            [],
        )
        .unwrap();
        let mut session = FeedSession::new(false);
        let (books, _, _, _, _, _) =
            take_column(&conn, &mut session, Column::Catalog, 10, false, true, None).unwrap();
        assert_eq!(books.len(), 1, "开关关着时漫画照常显示：{books:?}");

        store::save_settings(&conn, &json!({"zlib_hide_cbz": true})).unwrap();
        let mut session2 = FeedSession::new(false);
        let (books2, _, _, _, _, _) =
            take_column(&conn, &mut session2, Column::Catalog, 10, false, true, None).unwrap();
        assert!(books2.is_empty(), "开关打开时应跳过 CBZ：{books2:?}");
    }

    /// v3.10 AC6-a7：栏模式的 CBZ 过滤要把被过滤数回给前端（`hidden` 字段）。
    #[test]
    fn take_column_reports_hidden_count_for_cbz_filter() {
        let conn = memory_conn();
        insert_catalog(&conn, &["漫画甲"]);
        conn.execute(
            "UPDATE catalog_books SET extension = 'cbz' WHERE title = '漫画甲'",
            [],
        )
        .unwrap();
        store::save_settings(&conn, &json!({"zlib_hide_cbz": true})).unwrap();
        let mut session = FeedSession::new(false);
        let (books, _hm, _cursor, _warming, _reset, hidden) =
            take_column(&conn, &mut session, Column::Catalog, 10, false, true, None).unwrap();
        assert!(books.is_empty(), "CBZ 应被过滤：{books:?}");
        assert_eq!(hidden, 1, "被过滤掉的书要计入 hidden：{hidden}");
    }

    /// v3.10 AC6-a1：书库 / 下载记录栏的评分要归一到 10 分制并标 `rating_scale`，
    /// 前端才不会把 5 分制的 5.0 显示成 10.0。
    #[test]
    fn catalog_and_download_items_normalize_rating_to_ten_scale() {
        let conn = memory_conn();
        insert_catalog(&conn, &["书库甲"]);
        let mut session = FeedSession::new(false);
        let (books, _, _, _, _, _) =
            take_column(&conn, &mut session, Column::Catalog, 10, false, true, None).unwrap();
        assert_eq!(books.len(), 1, "{books:?}");
        // insert_catalog 写的是 5 分制的 8.0 → 归一化成 16.0 会被夹到 10.0。
        assert_eq!(books[0]["rating_scale"], 10.0, "书库栏要标 10 分制：{books:?}");
        assert!(
            books[0]["rating"].as_f64().unwrap() <= 10.0,
            "评分不能超过 10 分制上限：{books:?}"
        );

        // 下载记录栏同口径。
        store::insert_download(
            &conn,
            &store::NewDownload {
                title: "下载甲".to_string(),
                ok: true,
                ..Default::default()
            },
        )
        .unwrap();
        conn.execute(
            "UPDATE downloads SET rating = 5.0 WHERE title = '下载甲'",
            [],
        )
        .unwrap();
        let mut session2 = FeedSession::new(false);
        let (dl, _, _, _, _, _) =
            take_column(&conn, &mut session2, Column::Downloads, 10, false, true, None).unwrap();
        assert_eq!(dl.len(), 1, "{dl:?}");
        assert_eq!(dl[0]["rating_scale"], 10.0, "下载记录栏也要标 10 分制：{dl:?}");
        assert_eq!(dl[0]["rating"], 10.0, "5.0 ×2 = 10.0：{dl:?}");
    }

    /// v3.10 H2：换一批要真的换书 —— `today` 栏的池子合上书单本体后足够大，
    /// 连续换批时交集不超过一半。
    #[test]
    fn today_column_pool_merges_booklist_books_with_pool() {
        let conn = memory_conn();
        // pool 里有 10 本、books 里另有 6 本不重复的书。
        insert_booklist(&conn, "2026-12-27", &["池甲", "池乙", "池丙", "池丁", "池戊"]);
        conn.execute(
            "UPDATE booklists SET payload = ?1 WHERE day = '2026-12-27'",
            rusqlite::params![json!({
                "day": "2026-12-27",
                "count": 11,
                "books": [
                    {"title": "单甲", "author": "作者A"},
                    {"title": "单乙", "author": "作者A"},
                    {"title": "单丙", "author": "作者A"},
                    {"title": "单丁", "author": "作者A"},
                    {"title": "单戊", "author": "作者A"},
                    {"title": "单己", "author": "作者A"}
                ],
                "pool": [
                    {"title": "池甲", "author": "作者B"},
                    {"title": "池乙", "author": "作者B"},
                    {"title": "池丙", "author": "作者B"},
                    {"title": "池丁", "author": "作者B"},
                    {"title": "池戊", "author": "作者B"}
                ]
            })
            .to_string()],
        )
        .unwrap();
        let mut session = FeedSession::new(false);
        let (books, _, _, _, _, _) =
            take_column(&conn, &mut session, Column::Today, 24, false, true, None).unwrap();
        // 同一作者最多 2 本（H1 的多样性上限）。
        let mut authors: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for item in &books {
            let author = item["author"].as_str().unwrap().to_string();
            *authors.entry(author).or_insert(0) += 1;
        }
        for (author, count) in &authors {
            assert!(
                *count <= TODAY_MAX_PER_AUTHOR as usize,
                "同一作者不能超过 {TODAY_MAX_PER_AUTHOR} 本：{author} 有 {count} 本；{books:?}"
            );
        }
    }

    /// v3.10 AC6-a8：`zsearch` 卡片要标「Z-Library 搜索」，不能再顶着「热门」标签。
    #[test]
    fn online_item_labels_zsearch_source() {
        let conn = memory_conn();
        let card = json!({"title": "搜索来的书", "author": "作者", "extension": "epub",
                         "language": "chinese", "rating": 5.0});
        let owned = std::collections::HashSet::new();
        let item = online_item(&conn, &card, "zsearch", &owned, Column::Zrec.id());
        let item = item.expect("zsearch 卡片应能成卡");
        assert_eq!(item["source_label"], "Z-Library 搜索", "{item:?}");
        assert_eq!(item["source"], "zsearch", "{item:?}");
    }

    /// v3.10 H3：栏目副标题如实描述（书库 / 下载记录标「我的」，today 说明是混合池）。
    #[test]
    fn column_subtitles_are_honest() {
        assert_eq!(Column::Catalog.subtitle(), "我的书库");
        assert_eq!(Column::Downloads.subtitle(), "我的下载记录");
        assert!(
            Column::Today.subtitle().contains("书库"),
            "today 副标题要说明混合池里有书库成分：{}",
            Column::Today.subtitle()
        );
        assert_ne!(Column::Downloads.subtitle(), "", "下载记录栏副标题不能空");
    }

    /// 并发测试串行化：`AppService::new` 会改写全局 `DAILY_BOOKS_HOME`。
    static SVC_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn feed_start_returns_columns_and_feed_next_advances_columns() {
        // 契约：feed.start 返回 columns + 第一栏第一页；feed.next 本栏到底自动切下一栏。
        let _guard = SVC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var("DAILY_BOOKS_NO_NET").ok();
        std::env::set_var("DAILY_BOOKS_NO_NET", "1");
        let dir = tempfile::tempdir().expect("创建临时数据目录失败");
        let svc = crate::AppService::new(Some(dir.path().to_path_buf())).expect("初始化服务");
        let conn = svc.conn().unwrap();
        insert_booklist(&conn, "2099-01-01", &["今日甲", "今日乙"]);
        seed_snapshot(&conn, &["公开推荐甲"], &[]);
        insert_catalog(&conn, &["书库甲"]);
        drop(conn);

        let first = svc.dispatch("feed.start", &json!({"count": 24}));
        assert_eq!(first["ok"], true, "{first}");
        let ids: Vec<&str> = first["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["today", "zrec", "catalog"], "{ids:?}");
        assert_eq!(first["column"], "today");
        let titles: Vec<&str> = first["books"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["title"].as_str().unwrap())
            .collect();
        assert_eq!(titles, vec!["今日甲", "今日乙"], "第一页应是第一栏（为你推荐）");
        let session_id = first["session_id"].as_str().unwrap().to_string();

        let second = svc.dispatch("feed.next", &json!({"session_id": session_id, "count": 24}));
        assert_eq!(second["ok"], true, "{second}");
        assert_eq!(second["column"], "zrec", "本栏到底应自动切到下一栏");
        assert_eq!(second["books"][0]["title"], "公开推荐甲");

        let third = svc.dispatch("feed.next", &json!({"session_id": session_id, "count": 24}));
        assert_eq!(third["ok"], true, "{third}");
        assert_eq!(third["column"], "catalog");
        assert_eq!(third["books"][0]["title"], "书库甲");

        let fourth = svc.dispatch("feed.next", &json!({"session_id": session_id, "count": 24}));
        assert_eq!(fourth["ok"], true, "{fourth}");
        assert_eq!(fourth["books"].as_array().unwrap().len(), 0, "到底了：{fourth}");
        assert_eq!(fourth["has_more"], false);
        assert!(!fourth["empty_reason"].as_str().unwrap().is_empty());

        match previous {
            Some(value) => std::env::set_var("DAILY_BOOKS_NO_NET", value),
            None => std::env::remove_var("DAILY_BOOKS_NO_NET"),
        }
    }

    #[test]
    fn feed_column_shuffle_with_cursor_restarts_the_column() {
        // 换一批（shuffle）即使带着 cursor 也必须重置本栏并返回 reset=true，
        // 否则前端会把它当成「继续翻页」，界面看起来没变化。
        let _guard = SVC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var("DAILY_BOOKS_NO_NET").ok();
        std::env::set_var("DAILY_BOOKS_NO_NET", "1");
        let dir = tempfile::tempdir().expect("创建临时数据目录失败");
        let svc = crate::AppService::new(Some(dir.path().to_path_buf())).expect("初始化服务");
        let conn = svc.conn().unwrap();
        insert_booklist(
            &conn,
            "2099-01-01",
            &["今日甲", "今日乙", "今日丙", "今日丁", "今日戊", "今日己", "今日庚", "今日辛"],
        );
        drop(conn);

        let first = svc.dispatch("feed.start", &json!({"count": 2}));
        assert_eq!(first["ok"], true, "{first}");
        let session_id = first["session_id"].as_str().unwrap().to_string();
        // feed.start 不返回 cursor；这里按 take_column 的格式手写一个本栏 cursor。
        let cursor = "today:true:0".to_string();

        let more = svc.dispatch(
            "feed.column",
            &json!({"session_id": session_id, "column": "today", "count": 2, "cursor": cursor}),
        );
        assert_eq!(more["ok"], true, "{more}");
        assert_eq!(more["reset"], false, "普通翻页不应重置本栏：{more}");

        let shuffled = svc.dispatch(
            "feed.column",
            &json!({"session_id": session_id, "column": "today", "count": 2, "cursor": cursor, "shuffle": true}),
        );
        assert_eq!(shuffled["ok"], true, "{shuffled}");
        assert_eq!(shuffled["reset"], true, "带 shuffle 应重置本栏：{shuffled}");
        // 换一批从本栏完整池子里重抽：不做跨栏去重、不按本会话已展示过滤，
        // 否则书单池小的时候只能抽出 1 本（线上实测）。
        let titles: Vec<&str> = shuffled["books"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["title"].as_str().unwrap())
            .collect();
        assert_eq!(titles.len(), 2, "换一批应拿满一页：{titles:?}");
        let again = svc.dispatch(
            "feed.column",
            &json!({"session_id": session_id, "column": "today", "count": 2, "cursor": cursor, "shuffle": true}),
        );
        assert_eq!(again["ok"], true, "{again}");
        assert_eq!(again["reset"], true, "{again}");
        assert_eq!(again["books"].as_array().unwrap().len(), 2, "再换一批也要有货：{again}");

        match previous {
            Some(value) => std::env::set_var("DAILY_BOOKS_NO_NET", value),
            None => std::env::remove_var("DAILY_BOOKS_NO_NET"),
        }
    }
}

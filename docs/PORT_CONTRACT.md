# v3 Rust 移植契约（内部对照表）

> 目的：核心算法与 Python 旧实现（`backend/app/services/*.py`）行为一一对应，旧测试是验收基线。
> 所有模块位于 `crates/dailybooks-core/src/`；模型类型见 `model.rs`。

## 公共约定

- `clean_text`：把连续空白压成一个空格并 `trim`（Rust 用 `split_whitespace().collect::<Vec<_>>().join(" ")`，
  注意 Python `\s+` 还匹配全角空格等 Unicode 空白，Rust 的 `split_whitespace` 同样匹配 Unicode 空白）。
- 所有 `re.I` 正则用 `regex::RegexBuilder::new(pat).case_insensitive(true).build()`，使用 `once_cell`/`std::sync::LazyLock` 缓存。
  不要用 `once_cell` 新依赖，用标准库 `std::sync::OnceLock` 或 `LazyLock`（Rust 1.80+，当前 1.101）。
- 日期：`chrono::Local::now().format("%Y-%m-%d")`。
- 数据库连接由调用方传入；函数开头不调用 `init_db`（测试先跑 `schema::init`）。
- 错误：模块内能用 `thiserror` 定义错误，或用 `rusqlite::Result` / `serde_json::Result`；
  上层 service 统一转 `String`。

## taxonomy.rs

```rust
pub fn clean_text(text: &str) -> String;
pub fn primary_category(text: &str) -> String;      // 10 条 RULES 顺序匹配；NARRATIVE_SENSITIVE 跳过
pub fn family_of(category: &str) -> String;         // 未知 -> "other"
pub fn display_title(title: &str) -> String;
pub fn category_title(title: &str) -> String;
pub fn core_key(title: &str) -> String;
pub fn clean_author(author: &str) -> String;
pub fn is_explicit_adult(title: &str) -> bool;
pub fn family_weight(category: &str) -> f64;
pub fn category_from_tags(tags: &[String], sections: &[String]) -> String;
pub fn douban_category(item: &crate::model::DoubanItem) -> String;
pub fn year_of(text: &str) -> String;               // 匹配 (?:19|20)\d{2} 第一个
pub fn is_hot_banned(title: &str) -> bool;          // HOT_BANNED
pub fn is_big_box(title: &str) -> bool;             // BIG_BOX
pub fn is_bait_title(title: &str) -> bool;          // BAIT_TITLE
pub const HIDDEN_CATEGORIES: &[&str] = &["成人向加料"];
pub const FAMILY_ORDER: &[&str] = &["webnovel","suspense","psychology","history","literature","learning","business","scifi"];
pub const INTEREST_WEIGHTS: &[(&str, f64)] = &[("webnovel",0.46),("suspense",0.14),("psychology",0.13),("history",0.12),("literature",0.11),("business",0.05),("learning",0.06),("scifi",0.04)];
pub const MAX_WEIGHT: f64 = 0.46;
pub const EDITIONS: &[&str] = &[...];               // 与 Python 一致，按长度倒序使用
pub const COLLECTION_AUTHORS: &[&str] = &["余华","东野圭吾","莫言","马伯庸","法医秦明"];
pub const DOUBAN_MIN_RATING: f64 = 8.0;
pub const DOUBAN_MIN_VOTES: u64 = 200;
pub fn family_to_category(family: &str) -> &'static str; // 未知 -> "其他"
pub fn author_hint(title: &str) -> Option<&'static str>;
pub fn hot_query_plan(queries: &std::collections::BTreeMap<String, Vec<serde_json::Value>>) -> Vec<(String, Vec<String>, String)>;
// 先 HOT_QUERIES（玄幻/无限流/悬疑/官场/历史/商业）白名单，再快照里其余在 HOT_RELAXED/HOT_ALLOWED 的词；
// 每项 (query, allowed_categories, label)，label 与 query 相同。
```

`primary_category` 细节：规则顺序严格照 `RULES`；命中 `学习考证`/`商业财会` 且
`NARRATIVE_MARKERS` 命中时**跳过该条继续匹配后面的规则**（Python `continue`）。
`core_key`：去括号内容 → 去卷数范围 → 按 ` = ` / 冒号切首段 → 去标点/空白 → 小写 →
按 `EDITIONS` 长度倒序删除 → 去 `第X卷/册/部/集`。`agent` 直接照 Python 逐行翻译。
`hot_query_plan` 里 `HOT_ALLOWED` / `HOT_RELAXED` 见 Python `taxonomy.py`。

## tags.rs

```rust
pub fn tag_book(title: &str, author: &str, category: &str) -> Vec<TagHit>;
pub fn tag_book_with_note(title: &str, author: &str, category: &str, note: &str) -> Vec<TagHit>;
pub fn tag_keys(title: &str, author: &str, category: &str) -> Vec<String>;
pub fn summarise(tags: &[TagHit]) -> String;
pub const DIMENSIONS: &[(&str, &[(&str, &str)])];     // 6 维，规则与 Python 一致
```

要点：空标题 → `vec![]`；`category` 为空先用 `primary_category(title)`；文本 = `"{title} {author} {note}"`；
每维按规则顺序最多 `MAX_PER_DIM`（genre=2, theme=2, tone=1, pace=1, era=1, audience=1），
权重第一条 1.0、其余 0.6；题材兜底用 `CATEGORY_TO_GENRE`（1.0）；非虚构提示命中且缺 tone/theme 时补
`tone:理性`(1.0)、`theme:知识`(0.8)；受众兜底 `CATEGORY_TO_AUDIENCE`(0.7)（包括 `"其他" -> "大众"`）；
仍不足 5 个时按序补 era（genre→`GENRE_ERA` 默认现代，0.4）、tone（`GENRE_TONE` 默认理性，0.4）、
pace:慢热 0.35、theme:探索 0.35（该维度已有标签就不补）；最终截断 10 个。

## taste.rs

```rust
pub type TasteMap = std::collections::BTreeMap<String, (f64, f64)>;
pub const PRIOR_STRENGTH: f64 = 2.0; pub const BASE_ALPHA: f64 = 1.0; pub const BASE_BETA: f64 = 1.0;
pub const LIKE_WEIGHT: f64 = 1.0; pub const DISLIKE_WEIGHT: f64 = 1.6; pub const DECAY_DAYS: f64 = 90.0;
pub fn load_taste(conn: &Connection) -> rusqlite::Result<TasteMap>;
pub fn prior_for(tag_key: &str, prior: &HashMap<String, f64>) -> (f64, f64);
pub fn score_tags(tags: &[TagHit], taste: &TasteMap, prior: &HashMap<String, f64>, rng: &mut impl rand::Rng) -> f64;
pub fn expected_tags(tags: &[TagHit], taste: &TasteMap, prior: &HashMap<String, f64>) -> f64;
pub fn update_tags(conn: &Connection, tags: &[TagHit], liked: bool) -> rusqlite::Result<usize>;
pub fn bias(conn: &Connection, min_samples: f64) -> rusqlite::Result<BTreeMap<String, f64>>;
pub fn library_prior(library: &[crate::model::BookSeed]) -> HashMap<String, f64>;
pub fn reset_taste(conn: &Connection) -> rusqlite::Result<()>;
pub fn decay(conn: &Connection, days: f64) -> rusqlite::Result<()>;
pub fn composite_score(ratings: &[crate::model::RatingItem]) -> f64;
```

要点：Beta 采样用 Marsaglia-Tsang gamma 法（参考 `mobile/lib/core/taste.dart` 的 `_gamma`/`_betaSample`，
`rand::Rng` 的 `gen_range(0.0..1.0)` / `gen::<f64>()`），`alpha/beta` 下限 0.01；
`score_tags` 空 → 0.5；`update_tags` SQL 与 Python 相同（`ON CONFLICT DO UPDATE SET alpha = alpha + excluded.alpha - 1 ...`），
delta = 反馈权重（1.0/1.6） × 标签权重 w；`composite_score` 只算 score>0 且 source 有权重，四舍五入 2 位；
`bias` 的 `observed = (alpha-1)+(beta-1) < min_samples` 跳过，按 `|v-0.5|` 降序。

## catalog.rs

```rust
pub const DEFAULT_ZLIB_BASE: &str = "https://z-lib.by";
pub const SNAPSHOT_KEY: &str = "catalog_snapshot";
pub fn zlib_url_default(title: &str) -> String;                 // DEFAULT_ZLIB_BASE + /s/{quote}?
pub fn zlib_url_with(title: &str, base: &str) -> String;
#[derive(Debug, Serialize)] pub struct ImportResult { pub imported: usize, pub skipped: usize }
pub fn import_snapshot(conn: &Connection, library: &[Value], downloads: &[Value], snapshot_meta: Option<&Snapshot>) -> rusqlite::Result<ImportResult>;
pub fn save_snapshot_meta(conn: &Connection, snapshot: &Snapshot) -> rusqlite::Result<()>;
pub fn snapshot(conn: &Connection) -> rusqlite::Result<Snapshot>;
pub fn library_rows(conn: &Connection) -> rusqlite::Result<Vec<BookSeed>>;
pub fn snapshot_downloads(conn: &Connection) -> rusqlite::Result<Vec<BookSeed>>;
pub fn tags(conn: &Connection) -> rusqlite::Result<Vec<TagCount>>;
pub fn formats(conn: &Connection, disabled: &[String]) -> rusqlite::Result<Vec<FormatCount>>;
pub fn search(conn: &Connection, tag: &str, q: &str, page: i64, page_size: i64, include_hidden: bool, format: &str, base: Option<&str>) -> rusqlite::Result<CatalogSearchResult>;
pub fn stats(conn: &Connection) -> rusqlite::Result<CatalogStats>;
```

`import_snapshot` 完整照 Python：作者提示合并、按 `core_key` 去重（已有则只补空字段并 UPDATE）、
分类先 `primary_category(category_title(title))` 再用作者兜底、`display_title` 存标题、
`year_of`、入库 origin=library/downloads、最后 `save_snapshot_meta`（None 时用 library/downloads 构造）。
返回的 `CatalogSearchResult.books` 含 `zlib_url`（base 参数或 DEFAULT）。

## feedback.rs

```rust
pub fn set_feedback(conn: &Connection, title: &str, verdict: &str, family: &str, title_key: &str) -> Result<FeedbackRow, String>;
pub fn remove_feedback(conn: &Connection, title_key: &str) -> rusqlite::Result<()>;
pub fn list_feedback(conn: &Connection) -> rusqlite::Result<Vec<FeedbackRow>>;
pub fn disliked_keys(conn: &Connection) -> rusqlite::Result<HashSet<String>>;
pub fn family_bias(conn: &Connection) -> rusqlite::Result<HashMap<String, f64>>;
pub fn liked_authors(conn: &Connection) -> rusqlite::Result<HashSet<String>>;
pub fn family_counts(conn: &Connection) -> rusqlite::Result<HashMap<String, i64>>;
```

## ratings.rs

```rust
pub const SOURCE_ORDER: &[(&str, i32)] = &[("douban",0),("qidian",1),("qq",2),("zlib",3)];
pub fn normalise(raw: f64, scale: f64) -> f64;
pub fn best_score(items: &[RatingItem]) -> f64;
pub fn cache_get(conn: &Connection, source: &str, title: &str) -> Option<RatingItem>;
pub fn cache_put(conn: &Connection, source: &str, title: &str, payload: &Option<RatingItem>);
pub fn douban_from_pool(title: &str, pool: &[DoubanItem]) -> Option<RatingItem>;
pub type RemoteFetcher<'a> = &'a dyn Fn(&str, &str) -> Option<RatingItem>;
pub fn collect(conn: &Connection, title: &str, zlib_rating: f64, douban: Option<&RatingItem>, allow_remote: bool, fetcher: Option<RemoteFetcher>) -> Vec<RatingItem>;
pub fn attach(conn: &Connection, book: &mut Book, pool: &[DoubanItem], allow_remote: bool, fetcher: Option<RemoteFetcher>);
pub fn attach_many(conn: &Connection, books: &mut [Book], pool: &[DoubanItem], allow_remote: bool, fetcher: Option<RemoteFetcher>);
```
`attach_many` 对齐 Python：本地有分（豆瓣池或自身 rating 归一 >0）就不抓外站；外站最多 5 本；
`book["rating"] = best_score(items)`（有 items 时）；`rating_scale` 为 5 时把 `book.rating` 当 zlib 分传入。
远程抓取（起点/QQ 正则）由 net 侧实现并通过 `fetcher` 传入；本地逻辑必须可用。
`_douban_from_pool` 返回 `RatingItem { source:"douban", label:"豆瓣", score: normalise(rating,10), scale:10, raw: rating, votes, url }`。

## recommender.rs

见 Python `services/recommender.py` 全量对照；对外：
```rust
pub fn owned_keys(library: &[BookSeed], downloads: &[BookSeed]) -> HashSet<String>;
pub fn is_owned(title: &str, owned: &HashSet<String>) -> bool;
pub fn build_online_candidates(library: &[BookSeed], zrecommend: &[Value], hot_queries: &BTreeMap<String, Vec<Value>>, downloads: &[BookSeed], owned: Option<&HashSet<String>>, excluded: &HashSet<String>) -> (Vec<Candidate>, Vec<Candidate>);
pub fn search_keywords(library_titles: &[String], liked_authors: &HashSet<String>, wanted_families: &[String], limit: usize) -> Vec<String>;
pub fn build_search_candidates(conn: &Connection, keywords: &[String], owned: &HashSet<String>, excluded: &HashSet<String>, known_keys: &mut HashSet<String>, day: &str, allow_network: bool, searcher: Option<&dyn Fn(&str) -> Vec<Value>>) -> Vec<Candidate>;
pub fn parse_douban_chart(html: &str, section: &str) -> Vec<DoubanItem>;
pub fn parse_douban_tag(html: &str, tag: &str) -> Vec<DoubanItem>;
pub fn merge_douban_pool(pool: Vec<DoubanItem>) -> Vec<DoubanItem>;
pub fn load_douban_pool() -> Vec<DoubanItem>;      // 只读本地缓存（config::douban_cache_path），不联网
pub fn published_year(item: &DoubanItem) -> i32;
pub fn douban_author(item: &DoubanItem) -> String;
pub fn build_douban_candidates(pool: &[DoubanItem], owned: &HashSet<String>, current_year: i32, excluded: &HashSet<String>) -> Vec<Candidate>;
pub fn load_history(conn: &Connection, day: &str, days: i64) -> HashMap<String, Vec<String>>;
pub fn recency_penalty(key: &str, history: &HashMap<String, Vec<String>>, day: &str) -> f64;
pub fn adjusted_score(item: &Candidate, day: &str, history: &HashMap<String, Vec<String>>) -> f64;
pub fn family_weights(bias: &HashMap<String, f64>) -> BTreeMap<String, f64>;
pub fn allocate_family_quota(want: i64, weights: Option<&BTreeMap<String, f64>>, bias: &HashMap<String, f64>, explore: f64, feedback_counts: &HashMap<String, i64>) -> BTreeMap<String, i64>;
pub fn douban_quota(want: i64) -> i64;
pub fn choose_books(personalized: &[Candidate], douban: &[Candidate], history: &HashMap<String, Vec<String>>, day: &str, want: i64, weights: Option<&BTreeMap<String, f64>>, bias: &HashMap<String, f64>, feedback_counts: &HashMap<String, i64>) -> Vec<Candidate>;
pub fn annotate(items: &mut [Candidate], taste: &TasteMap, prior: &HashMap<String, f64>, seed: &str);
pub fn enrich_why_template(books: &mut [Book]);
pub fn fallback_why_candidate(item: &Candidate) -> String;
pub fn buy_links(title: &str, url: &str, base: Option<&str>) -> Vec<BuyLink>;
pub fn meta_line(author: &str, abstract_text: &str) -> String;
pub fn candidate_to_book(item: &Candidate, base: Option<&str>) -> Book;
pub fn parse_llm_reasons(reply: &str, books: &[Book]) -> HashMap<String, String>;

#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    pub count: usize,
    pub allow_network: bool,
    pub explore_ratio: f64,       // 默认 0.2
    pub today: String,            // "YYYY-MM-DD"
    pub current_year: i32,
    pub zlib_base: String,        // 空则用默认
    pub douban_pool: Vec<DoubanItem>,   // 调用方传入（空则内部 load_douban_pool）
    pub searcher: Option<Box<dyn Fn(&str) -> Vec<Value>>>,
}

pub fn build_with_pool(conn: &Connection, opts: &BuildOptions) -> rusqlite::Result<(Vec<Book>, Vec<Book>)>;
pub fn generate(conn: &Connection, opts: &BuildOptions) -> rusqlite::Result<Booklist>;
pub fn save_booklist(conn: &Connection, day: &str, books: &[Book], pool: &[Book]) -> rusqlite::Result<()>;
pub fn get_booklist(conn: &Connection, day: &str) -> rusqlite::Result<Option<Booklist>>;
pub fn today_booklist(conn: &Connection, count: Option<usize>, opts: &BuildOptions) -> rusqlite::Result<Booklist>;
pub fn reshuffle(conn: &Connection, count: Option<usize>, opts: &BuildOptions) -> rusqlite::Result<Booklist>;
pub fn refill(conn: &Connection, day: Option<&str>, only_remove: bool, opts: &BuildOptions) -> rusqlite::Result<Booklist>;
pub fn history(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<Booklist>>;
```
注意：`BuildOptions.count` 与函数参数 `count` 同时存在时，参数优先（None 时用 opts.count）。
`generate` 里不再做 LLM 同步调用（对齐 v2.0.0 热路径语义：`why` 用模板，LLM 由 service 后台补）。
`build_with_pool` 内 `explore_ratio` 夹在 0~0.5；`feedback_counts` 通过 `feedback::family_counts(conn)` 传入。
`_annotate` 的随机种子：用 `(seed, key)` 的哈希初始化 `StdRng`（`rand::SeedableRng::seed_from_u64`），
每个候选独立；`adjusted_score` 的 jitter 用 `(day, source, key)` 哈希初始化 `StdRng`，`gen_range(-0.05..0.05)`，
`zhot` 不加 jitter；`round3` 保留 3 位小数。
`parse_douban_chart` / `parse_douban_tag` 用正则照 Python 移植（含 `连续上榜N个月`）。
`load_douban_pool` 读 `config::douban_cache_path()`；文件不存在/解析失败返回空 vec。
`parse_llm_reasons`：按行匹配 `^\s*(\d{1,2})\s*[.、．)]\s*(.+?)\s*$`，按序号映射回 `core_key(books[i].title)`，理由截断 120 字符。
`enrich_why_template`：未设置 why 的补 `fallback_why_candidate`，`why_source` 默认 `"template"`。
`generate`：保存后返回 `Booklist { ok: None, day, count: books.len(), books, pool, refilled: None }`。

## 旧测试对应

把 `backend/tests/` 里与纯算法/DB 相关的断言翻成 Rust `#[cfg(test)]`：
taxonomy、taste_and_tags、recommender、algo_v130、instant（generate 不发网络、缓存 TTL 等）、ratings、api_catalog 的导入/标签/检索口径。
测试可用 `rusqlite::Connection::open_in_memory()` + `crate::schema::init(&conn)`。
跑 `cargo test -p dailybooks-core`。

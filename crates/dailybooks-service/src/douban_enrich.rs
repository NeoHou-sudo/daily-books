//! 豆瓣评分后台补齐（v3.4 AC6：全量补齐但必须限速）。
//!
//! 一轮最多补 300 本，每本之间间隔 1.5 秒（约 40 本/分钟）；某本失败后 30 分钟内不重试；
//! 连续 5 次失败即停轮。进度写 `door_state.douban_enrich = {at, done, failed, total}`，
//! 失败退避写 `door_state.douban_enrich_backoff = {title_key: 失败时间戳}`。
//!
//! 触发：`zlib.sync` 成功后立即起线程；`feed.start` 时若距上次尝试超过 30 分钟也起线程。
//! 线程自己开数据库连接，不持有 `AppService`。

use dailybooks_core::{catalog, recommender, taxonomy, Booklist};
use dailybooks_net::zlib::NetError;
use dailybooks_store as store;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 进度在 `door_state` 里的键。
pub(crate) const ENRICH_STATE_KEY: &str = "douban_enrich";
/// 失败退避在 `door_state` 里的键。
pub(crate) const ENRICH_BACKOFF_KEY: &str = "douban_enrich_backoff";

/// 一轮最多补多少本。
pub(crate) const MAX_PER_ROUND: usize = 300;
/// 每本之间的间隔（秒）。
pub(crate) const INTERVAL_SECS: f64 = 1.5;
/// 失败后多少秒内不重试。
pub(crate) const RETRY_AFTER_SECS: f64 = 1800.0;
/// 连续失败多少次即停轮。
pub(crate) const MAX_CONSECUTIVE_FAILS: usize = 5;
/// `feed.start` 自动触发的冷却（距上次尝试超过这么久才再起一轮）。
pub(crate) const FEED_TRIGGER_SECS: f64 = 1800.0;
/// 一轮最长跑多久（超时就收工并写进度，避免单飞标志被一轮拖住不放）。
pub(crate) const MAX_ROUND_SECS: u64 = 1200;

/// 单飞：同时只跑一个补齐线程。
static RUNNING: AtomicBool = AtomicBool::new(false);

struct RunningGuard;

impl Drop for RunningGuard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// 一条豆瓣条目解析结果。
#[derive(Debug, Clone)]
pub(crate) struct Subject {
    pub url: String,
    pub rating: f64,
    pub votes: i64,
    pub summary: String,
    pub reviews: Value,
    /// 豆瓣条目作者（联想接口的 `author_name`，可能为空）；用来生成「书名|作者」缓存键。
    pub author: String,
}

/// 一轮补齐的节奏参数（测试里可注入更短的间隔）。
#[derive(Debug, Clone, Copy)]
pub(crate) struct EnrichConfig {
    pub max_per_round: usize,
    pub interval: Duration,
    pub retry_after: f64,
    pub max_consecutive_fails: usize,
    pub max_round: Duration,
}

impl Default for EnrichConfig {
    fn default() -> Self {
        Self {
            max_per_round: MAX_PER_ROUND,
            interval: Duration::from_secs_f64(INTERVAL_SECS),
            retry_after: RETRY_AFTER_SECS,
            max_consecutive_fails: MAX_CONSECUTIVE_FAILS,
            max_round: Duration::from_secs(MAX_ROUND_SECS),
        }
    }
}

/// 一轮补齐的结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct EnrichOutcome {
    pub done: usize,
    pub failed: usize,
    pub total: usize,
    pub stopped_early: bool,
}

/// 最近一天的推荐书单（与 `feed` 阶段口径一致）。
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

/// 收集本轮候选书名：公开推荐 + 今日书单 + 书库 + 下载记录，按 `core_key` 去重。
pub(crate) fn candidate_titles(conn: &Connection) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    let mut add = |title: &str| {
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        let key = taxonomy::core_key(title);
        if key.is_empty() || !seen.insert(key) {
            return;
        }
        out.push(title.to_string());
    };
    if let Ok(snap) = catalog::snapshot(conn) {
        for item in snap
            .zrecommend
            .iter()
            .chain(snap.zlib_hot_queries.values().flatten())
        {
            if let Some(title) = item.get("title").and_then(Value::as_str) {
                add(title);
            }
        }
    }
    if let Some(list) = latest_booklist(conn) {
        for book in list.books.iter().chain(list.pool.iter()) {
            add(&book.title);
        }
    }
    if let Ok(rows) = catalog::library_rows(conn) {
        for row in rows {
            add(&row.title);
        }
    }
    if let Ok(rows) = catalog::snapshot_downloads(conn) {
        for row in rows {
            add(&row.title);
        }
    }
    out
}

fn has_rating(conn: &Connection, title: &str) -> bool {
    store::has_douban_rating(conn, title).unwrap_or(false)
}

fn load_backoff(conn: &Connection) -> HashMap<String, f64> {
    store::get_state(conn, ENRICH_BACKOFF_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.as_object().cloned())
        .map(|m| {
            m.into_iter()
                .filter_map(|(k, v)| v.as_f64().map(|f| (k, f)))
                .collect()
        })
        .unwrap_or_default()
}

fn save_backoff(conn: &Connection, map: &HashMap<String, f64>) {
    let _ = store::set_state(conn, ENRICH_BACKOFF_KEY, &json!(map));
}

/// 执行一轮补齐（时钟、间隔、抓取都注入，测试里不联网）。
///
/// `resolve(title)` 返回该书的豆瓣条目；`Ok(None)` 表示没找到（算一次失败）。
pub(crate) fn run_round<F, N, S>(
    conn: &Connection,
    titles: &[String],
    cfg: &EnrichConfig,
    mut resolve: F,
    now: N,
    mut sleep: S,
) -> EnrichOutcome
where
    F: FnMut(&str) -> Result<Option<Subject>, NetError>,
    N: Fn() -> f64,
    S: FnMut(Duration),
{
    let mut backoff = load_backoff(conn);
    let mut done = 0usize;
    let mut failed = 0usize;
    let mut processed = 0usize;
    let mut consecutive = 0usize;
    let mut stopped_early = false;
    let started_at = now();

    for title in titles {
        if processed >= cfg.max_per_round {
            break;
        }
        if now() - started_at > cfg.max_round.as_secs_f64() {
            // 单轮限时：宁可这一轮少补几本，也不能把单飞标志一直占着。
            stopped_early = true;
            break;
        }
        let key = taxonomy::core_key(title);
        if key.is_empty() || has_rating(conn, title) {
            continue;
        }
        if let Some(ts) = backoff.get(&key) {
            if now() - ts < cfg.retry_after {
                continue;
            }
        }
        processed += 1;
        let outcome = resolve(title);
        let ok = match outcome {
            Ok(Some(subject)) if subject.rating > 0.0 => {
                // v3.8 AC4：知道作者就按「书名|作者」存，同名不同作者互不串内容。
                let save_key = store::content_key(title, &subject.author);
                let saved = store::save_douban_content(
                    conn,
                    &save_key,
                    &subject.url,
                    &subject.summary,
                    &subject.reviews,
                    subject.rating,
                    subject.votes,
                );
                saved.is_ok()
            }
            // 没找到条目 / 没有评分：都算失败（记退避，避免反复重试）。
            Ok(_) => false,
            Err(_) => false,
        };
        if ok {
            done += 1;
            consecutive = 0;
            backoff.remove(&key);
        } else {
            failed += 1;
            consecutive += 1;
            backoff.insert(key, now());
        }
        sleep(cfg.interval);
        if consecutive >= cfg.max_consecutive_fails {
            stopped_early = true;
            break;
        }
    }

    save_backoff(conn, &backoff);
    let total = processed;
    let state = json!({
        "at": now(),
        "done": done,
        "failed": failed,
        "total": total,
    });
    let _ = store::set_state(conn, ENRICH_STATE_KEY, &state);
    EnrichOutcome {
        done,
        failed,
        total,
        stopped_early,
    }
}

/// 真实抓取：书名 → 豆瓣联想地址 → 条目页评分 / 简介 / 短评。
fn real_resolve(title: &str) -> Result<Option<Subject>, NetError> {
    let Some(hit) = dailybooks_net::douban::suggest_book(title, "")? else {
        return Ok(None);
    };
    let url = hit.url;
    let fetched = dailybooks_net::book_detail::fetch_douban(&url, 8.0);
    if let Some(err) = fetched.get("error").and_then(Value::as_str) {
        return Err(NetError::Network(err.to_string()));
    }
    Ok(Some(Subject {
        url,
        rating: fetched.get("rating").and_then(Value::as_f64).unwrap_or(0.0),
        votes: fetched.get("votes").and_then(Value::as_i64).unwrap_or(0),
        summary: fetched
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        reviews: fetched
            .get("reviews")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
        author: hit.author,
    }))
}

/// 离线开关：设置环境变量 `DAILY_BOOKS_NO_NET=1` 时不起联网线程（测试用）。
fn network_disabled() -> bool {
    matches!(std::env::var("DAILY_BOOKS_NO_NET").as_deref(), Ok("1"))
}

/// 起后台线程跑一轮补齐（单飞：已有一轮在跑就直接返回）。
pub(crate) fn spawn(db_path: std::path::PathBuf) {
    if network_disabled() || RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("douban-enrich".to_string())
        .spawn(move || {
            let _guard = RunningGuard;
            let Ok(conn) = store::open(&db_path) else {
                return;
            };
            let titles = candidate_titles(&conn);
            if titles.is_empty() {
                return;
            }
            let cfg = EnrichConfig::default();
            let _ = run_round(&conn, &titles, &cfg, real_resolve, store::now_secs, std::thread::sleep);
        });
    if spawned.is_err() {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// `feed.start` 触发：距上次尝试超过 30 分钟才起一轮（用现有连接读状态，省一次开库）。
pub(crate) fn maybe_spawn(conn: &Connection, db_path: &Path) {
    let last = store::get_state(conn, ENRICH_STATE_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.get("at").and_then(Value::as_f64))
        .unwrap_or(0.0);
    if store::now_secs() - last < FEED_TRIGGER_SECS {
        return;
    }
    spawn(db_path.to_path_buf());
}

#[cfg(test)]
mod tests {
    use super::*;
    use dailybooks_core::schema;
    use std::cell::Cell;

    fn memory_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        conn
    }

    fn subject(rating: f64, votes: i64) -> Subject {
        Subject {
            url: "https://book.douban.com/subject/1/".into(),
            rating,
            votes,
            summary: "简介".into(),
            reviews: json!([]),
            author: String::new(),
        }
    }

    #[test]
    fn rate_limits_one_interval_per_fetch() {
        let conn = memory_conn();
        let titles = vec!["甲".to_string(), "乙".to_string(), "丙".to_string()];
        let cfg = EnrichConfig {
            interval: Duration::from_millis(1500),
            ..EnrichConfig::default()
        };
        let mut calls = 0;
        let mut sleeps: Vec<Duration> = Vec::new();
        let outcome = run_round(
            &conn,
            &titles,
            &cfg,
            |_t| {
                calls += 1;
                Ok(Some(subject(8.9, 100)))
            },
            || 1_000.0,
            |d| sleeps.push(d),
        );
        assert_eq!(calls, 3);
        assert_eq!(outcome.done, 3);
        assert_eq!(outcome.failed, 0);
        assert_eq!(outcome.total, 3);
        assert!(!outcome.stopped_early);
        assert_eq!(sleeps.len(), 3);
        assert!(sleeps.iter().all(|d| *d == Duration::from_millis(1500)));
        // 已写入 douban_content，可读到评分/人数。
        let got = store::get_douban_content(&conn, &taxonomy::core_key("甲"))
            .unwrap()
            .unwrap();
        assert_eq!(got.rating, 8.9);
        assert_eq!(got.votes, 100);
        // 进度写进 door_state。
        let state = store::get_state(&conn, ENRICH_STATE_KEY).unwrap().unwrap();
        assert_eq!(state["done"], 3);
        assert_eq!(state["total"], 3);
    }

    #[test]
    fn stops_after_consecutive_failures() {
        let conn = memory_conn();
        let titles: Vec<String> = (0..10).map(|i| format!("书{i}")).collect();
        let cfg = EnrichConfig {
            max_consecutive_fails: 5,
            interval: Duration::from_millis(1),
            ..EnrichConfig::default()
        };
        let mut calls = 0;
        let outcome = run_round(
            &conn,
            &titles,
            &cfg,
            |_t| {
                calls += 1;
                Err(NetError::Network("模拟失败".into()))
            },
            || 1_000.0,
            |_| {},
        );
        assert_eq!(calls, 5, "连续 5 次失败即停轮");
        assert_eq!(outcome.failed, 5);
        assert!(outcome.stopped_early);
    }

    #[test]
    fn failed_books_back_off_then_retry() {
        let conn = memory_conn();
        let titles = vec!["甲".to_string()];
        let cfg = EnrichConfig {
            retry_after: 1800.0,
            interval: Duration::from_millis(1),
            ..EnrichConfig::default()
        };
        let now = Cell::new(1_000.0);
        let mut calls = 0;
        // 第一次：失败，记退避。
        let out1 = run_round(
            &conn,
            &titles,
            &cfg,
            |_t| {
                calls += 1;
                Err(NetError::Network("失败".into()))
            },
            || now.get(),
            |_| {},
        );
        assert_eq!(out1.failed, 1);
        assert_eq!(calls, 1);
        // 退避期内：不再尝试。
        let out2 = run_round(
            &conn,
            &titles,
            &cfg,
            |_t| {
                calls += 1;
                Ok(Some(subject(8.0, 10)))
            },
            || now.get(),
            |_| {},
        );
        assert_eq!(out2.total, 0);
        assert_eq!(calls, 1, "30 分钟内不重试");
        // 过了退避期：重试成功。
        now.set(1_000.0 + 1801.0);
        let out3 = run_round(
            &conn,
            &titles,
            &cfg,
            |_t| {
                calls += 1;
                Ok(Some(subject(8.0, 10)))
            },
            || now.get(),
            |_| {},
        );
        assert_eq!(out3.done, 1);
        assert_eq!(calls, 2);
    }

    #[test]
    fn skips_books_that_already_have_rating() {
        let conn = memory_conn();
        let key = taxonomy::core_key("已有评分");
        store::save_douban_content(&conn, &key, "u", "s", &json!([]), 9.0, 50).unwrap();
        let titles = vec!["已有评分".to_string(), "缺评分".to_string()];
        let cfg = EnrichConfig {
            interval: Duration::from_millis(1),
            ..EnrichConfig::default()
        };
        let mut seen: Vec<String> = Vec::new();
        let outcome = run_round(
            &conn,
            &titles,
            &cfg,
            |t| {
                seen.push(t.to_string());
                Ok(Some(subject(8.0, 10)))
            },
            || 1_000.0,
            |_| {},
        );
        assert_eq!(seen, vec!["缺评分".to_string()]);
        assert_eq!(outcome.done, 1);
    }

    #[test]
    fn round_stops_at_deadline() {
        let conn = memory_conn();
        let titles: Vec<String> = (0..50).map(|i| format!("书{i}")).collect();
        let cfg = EnrichConfig {
            interval: Duration::from_millis(1),
            max_round: Duration::from_secs(60),
            ..EnrichConfig::default()
        };
        let now = Cell::new(1_000.0);
        let mut calls = 0;
        let outcome = run_round(
            &conn,
            &titles,
            &cfg,
            |_t| {
                calls += 1;
                now.set(now.get() + 30.0); // 每本耗时 30 秒
                Err(NetError::Network("模拟慢请求".into()))
            },
            || now.get(),
            |_| {},
        );
        assert!(calls <= 3, "超过 60 秒就该收工，实际跑了 {calls} 本");
        assert!(outcome.stopped_early);
        // 进度照常落库（下一轮才知道上次什么时候试过）。
        assert!(store::get_state(&conn, ENRICH_STATE_KEY).unwrap().is_some());
    }

    #[test]
    fn candidate_titles_dedupes_across_sources() {
        let conn = memory_conn();
        let snap = json!({
            "zrecommend": [{"title": "三体"}],
            "zlib_hot_queries": {"popular": [{"title": "三体"}, {"title": "活着"}]},
            "downloads": [],
        });
        let payload = snap.to_string();
        conn.execute(
            "INSERT INTO catalog_books(title, origin, dedupe_key) VALUES('三体', 'library', ?1)",
            rusqlite::params![taxonomy::core_key("三体")],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO door_state(key, value) VALUES(?1, ?2)",
            rusqlite::params![catalog::SNAPSHOT_KEY, payload],
        )
        .unwrap();
        let titles = candidate_titles(&conn);
        // 三体在快照与书库里重复，只出现一次。
        assert_eq!(titles.iter().filter(|t| t.as_str() == "三体").count(), 1);
        assert!(titles.contains(&"活着".to_string()));
    }
}

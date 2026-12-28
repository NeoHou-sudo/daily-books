//! 多来源评分。
//!
//! 对应 Python `backend/app/services/ratings.py`：
//! - 把豆瓣 / 起点 / QQ 阅读 / Z-Library 的分数统一归一到 0~10
//! - 按来源可信度排序，最多返回 4 条
//! - 外站结果按天缓存（7 天有效），失败也写空 payload 避免反复重试
//! - 远程抓取本身由调用方通过 `RemoteFetcher` 回调注入（net 侧实现 HTTP 抓取，
//!   缓存与失败兜底由本模块负责），因此本模块的本地逻辑不依赖网络即可完整运行。
//!
//! 抓取失败一律静默跳过，最差情况是只剩 Z-Library 评分，绝不 panic。

use crate::model::{Book, DoubanItem, RatingItem};
use crate::taxonomy::{clean_text, core_key};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::cmp::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 来源可信度排序：数字越小越靠前。
pub const SOURCE_ORDER: &[(&str, i32)] = &[("douban", 0), ("qidian", 1), ("qq", 2), ("zlib", 3)];
/// 最多返回几个来源。
pub const MAX_SOURCES: usize = 4;
/// 缓存有效期（天）。
pub const CACHE_DAYS: i64 = 7;
/// 抓外站的总时间预算（秒）。
pub const RATINGS_TIMEOUT: f64 = 20.0;
/// 一批书里最多对几本去抓外站。
pub const MAX_REMOTE_BOOKS: usize = 5;

const CACHE_TTL_SECS: f64 = CACHE_DAYS as f64 * 86400.0;

/// 远程抓取回调类型：`(source, title) -> Option<RatingItem>`。
/// `source` 只会是 `"qidian"` 或 `"qq"`。
pub type RemoteFetcher<'a> = &'a dyn Fn(&str, &str) -> Option<RatingItem>;

fn source_label(source: &str) -> &'static str {
    match source {
        "douban" => "豆瓣",
        "qidian" => "起点",
        "qq" => "QQ阅读",
        "zlib" => "Z-Library",
        _ => "",
    }
}

fn source_rank(source: &str) -> i32 {
    SOURCE_ORDER
        .iter()
        .find(|(name, _)| *name == source)
        .map(|(_, rank)| *rank)
        .unwrap_or(99)
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

// 与 Python `round(x, n)` 一致：按二进制浮点的精确值做「四舍六入五成双」，
// 而不是 `(x * 10^n).round() / 10^n`（后者在 .5 边界上会与 Python 差一位）。
fn round1(value: f64) -> f64 {
    format!("{value:.1}").parse().unwrap_or(value)
}

fn round2(value: f64) -> f64 {
    format!("{value:.2}").parse().unwrap_or(value)
}

// ------------------------------------------------------------------ 基础换算

/// 把任意满分制的分数归一到 0~10。
///
/// `scale <= 0` 或 `raw <= 0` 都视为「没有评分」，返回 0.0。
pub fn normalise(raw: f64, scale: f64) -> f64 {
    if !(raw > 0.0) || !(scale > 0.0) {
        return 0.0;
    }
    round2((raw / scale * 10.0).min(10.0))
}

/// 从评分列表里挑代表分数（0~10）；优先高可信来源，没有就返回 0.0。
pub fn best_score(items: &[RatingItem]) -> f64 {
    if items.is_empty() {
        return 0.0;
    }
    let mut ordered: Vec<&RatingItem> = items.iter().collect();
    ordered.sort_by(|a, b| {
        source_rank(&a.source)
            .cmp(&source_rank(&b.source))
            .then_with(|| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal))
    });
    for item in ordered {
        if item.score > 0.0 {
            return round2(item.score);
        }
    }
    0.0
}

// ------------------------------------------------------------------ 缓存

/// 缓存查询的三态结果：缺失（含过期/损坏）、失败缓存（空 payload）、命中。
enum CacheLookup {
    Missing,
    Negative,
    Item(RatingItem),
}

fn cache_key(source: &str, title: &str) -> Option<String> {
    let key = core_key(title);
    if key.is_empty() {
        return None;
    }
    Some(format!("{source}|{key}"))
}

fn cache_lookup(conn: &Connection, source: &str, title: &str) -> CacheLookup {
    let Some(key) = cache_key(source, title) else {
        return CacheLookup::Missing;
    };
    let row: Option<(String, f64)> = conn
        .query_row(
            "SELECT payload, created_at FROM rating_cache WHERE cache_key = ?1",
            [&key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((payload, created_at)) = row else {
        return CacheLookup::Missing;
    };
    if now_secs() - created_at > CACHE_TTL_SECS {
        return CacheLookup::Missing;
    }
    let value: Value = match serde_json::from_str(&payload) {
        Ok(v) => v,
        Err(_) => return CacheLookup::Missing,
    };
    match value {
        // 空对象 = 抓取失败也被缓存（Python `{}`）。
        Value::Object(map) if map.is_empty() => CacheLookup::Negative,
        Value::Object(_) => match serde_json::from_value::<RatingItem>(value) {
            Ok(item) => CacheLookup::Item(item),
            Err(_) => CacheLookup::Missing,
        },
        _ => CacheLookup::Missing,
    }
}

/// 读取缓存；命中且未过期时返回 `RatingItem`。
///
/// 注意：用 `cache_put(..., &None)` 写入的「失败缓存」在 `rating_cache` 表里是一条
/// `{}` 记录，本函数返回 `None`（与「没有缓存」对外等价）；`collect` 内部会区分
/// 两者，从而不会重复调用远程 fetcher。
pub fn cache_get(conn: &Connection, source: &str, title: &str) -> Option<RatingItem> {
    match cache_lookup(conn, source, title) {
        CacheLookup::Item(item) => Some(item),
        CacheLookup::Missing | CacheLookup::Negative => None,
    }
}

/// 写入缓存；`None` 写成空对象 `{}`，表示「这本抓过了，没有」，7 天内不再重试。
/// 任何错误都静默忽略（缓存失败不能影响主流程）。
pub fn cache_put(conn: &Connection, source: &str, title: &str, payload: &Option<RatingItem>) {
    let Some(key) = cache_key(source, title) else {
        return;
    };
    let payload_json = match payload {
        Some(item) => match serde_json::to_string(item) {
            Ok(text) => text,
            Err(_) => return,
        },
        None => "{}".to_string(),
    };
    let _ = conn.execute(
        "INSERT INTO rating_cache(cache_key, payload, created_at) VALUES(?1, ?2, ?3) \
         ON CONFLICT(cache_key) DO UPDATE SET payload = excluded.payload, \
         created_at = excluded.created_at",
        params![key, payload_json, now_secs()],
    );
}

// ------------------------------------------------------------------ 豆瓣（本地池）

/// 从豆瓣缓存池里查这本书的评分；找不到/无评分返回 `None`（不现抓）。
///
/// v3.8 AC4：书名相同、作者不同时用作者区分——[`author`] 非空时只认作者对得上的那条；
/// 都对不上就返回 `None`（不张冠李戴）。豆瓣条目没写作者且只有一条同名书时仍接受。
pub fn douban_from_pool(title: &str, author: &str, pool: &[DoubanItem]) -> Option<RatingItem> {
    let key = core_key(title);
    if key.is_empty() {
        return None;
    }
    let candidates: Vec<&DoubanItem> = pool
        .iter()
        .filter(|item| core_key(&item.title) == key)
        .collect();
    let first = *candidates.first()?;
    let chosen: &DoubanItem = if author.trim().is_empty() {
        first
    } else {
        match candidates.iter().find(|item| {
            let item_author = crate::recommender::douban_author(item);
            !item_author.is_empty() && crate::taxonomy::authors_match(author, &item_author)
        }) {
            Some(item) => item,
            None => {
                let only_authorless = candidates.len() == 1
                    && crate::recommender::douban_author(first).is_empty();
                if !only_authorless {
                    return None;
                }
                first
            }
        }
    };
    let rating = chosen.rating;
    if !(rating > 0.0) {
        // 与 Python 一致：命中同名条目但没评分，直接返回 None。
        return None;
    }
    Some(RatingItem {
        source: "douban".to_string(),
        label: source_label("douban").to_string(),
        score: normalise(rating, 10.0),
        scale: 10.0,
        raw: round1(rating),
        votes: chosen.votes,
        url: chosen.url.clone(),
    })
}

// ------------------------------------------------------------------ 对外接口

/// 收集一本书在各来源的评分，按可信度排序，最多 4 条。
///
/// - `zlib_rating`：Z-Library 自带的 5 分制评分
/// - `douban`：调用方已经查到的豆瓣条目（`douban_from_pool` 的结果）
/// - `allow_remote=False`：只返回本地来源，不读远程缓存也不调用 fetcher
/// - `fetcher`：起点 / QQ 阅读的抓取回调；远程结果会写入 `rating_cache`（失败也写空缓存）
///
/// 排序：`douban(0) < qidian(1) < qq(2) < zlib(3)`；同来源按分数降序。
pub fn collect(
    conn: &Connection,
    title: &str,
    zlib_rating: f64,
    douban: Option<&RatingItem>,
    allow_remote: bool,
    fetcher: Option<RemoteFetcher<'_>>,
) -> Vec<RatingItem> {
    let title = clean_text(title);
    if title.is_empty() {
        return Vec::new();
    }

    let mut items: Vec<RatingItem> = Vec::new();

    // 1) Z-Library
    let score = normalise(zlib_rating, 5.0);
    if score > 0.0 {
        items.push(RatingItem {
            source: "zlib".to_string(),
            label: source_label("zlib").to_string(),
            score,
            scale: 5.0,
            raw: round2(zlib_rating),
            votes: 0,
            url: String::new(),
        });
    }

    // 2) 豆瓣（本地池）
    if let Some(douban_item) = douban {
        if douban_item.score > 0.0 {
            items.push(douban_item.clone());
        }
    }

    // 3) 起点 / QQ 阅读（外站，有缓存与总时间预算）
    if allow_remote {
        let deadline = Instant::now() + Duration::from_secs_f64(RATINGS_TIMEOUT);
        for source in ["qidian", "qq"] {
            if Instant::now() > deadline {
                break;
            }
            match cache_lookup(conn, source, &title) {
                CacheLookup::Item(item) => {
                    if item.score > 0.0 {
                        items.push(item);
                    }
                }
                CacheLookup::Negative => {}
                CacheLookup::Missing => {
                    let Some(fetch) = fetcher else {
                        continue;
                    };
                    if Instant::now() > deadline {
                        break;
                    }
                    let remote = fetch(source, &title).filter(|item| item.score > 0.0);
                    match remote {
                        Some(item) => {
                            cache_put(conn, source, &title, &Some(item.clone()));
                            items.push(item);
                        }
                        None => {
                            // 缓存失败结果，避免同一本书反复重试。
                            cache_put(conn, source, &title, &None);
                        }
                    }
                }
            }
        }
    }

    items.sort_by(|a, b| {
        source_rank(&a.source)
            .cmp(&source_rank(&b.source))
            .then_with(|| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal))
    });
    items.truncate(MAX_SOURCES);
    items
}

/// 给单本书补 `ratings` 与代表分数，规则与 `attach_many` 一致。
pub fn attach(
    conn: &Connection,
    book: &mut Book,
    pool: &[DoubanItem],
    allow_remote: bool,
    fetcher: Option<RemoteFetcher<'_>>,
) {
    let deadline = Instant::now() + Duration::from_secs_f64(RATINGS_TIMEOUT);
    let mut remote_used = 0usize;
    attach_one(
        conn,
        book,
        pool,
        allow_remote,
        fetcher,
        deadline,
        &mut remote_used,
    );
}

/// 给一批书补评分。
///
/// 只对「本地查不到任何分数」的书去抓外站，整批共享一个时间预算；
/// 最多 `MAX_REMOTE_BOOKS` 本去抓外站。有豆瓣或 Z-Library 分数的书直接跳过外站。
/// `allow_remote=False` 时不读远程缓存也不调用 fetcher。
pub fn attach_many(
    conn: &Connection,
    books: &mut [Book],
    pool: &[DoubanItem],
    allow_remote: bool,
    fetcher: Option<RemoteFetcher<'_>>,
) {
    let deadline = Instant::now() + Duration::from_secs_f64(RATINGS_TIMEOUT);
    let mut remote_used = 0usize;
    for book in books.iter_mut() {
        attach_one(
            conn,
            book,
            pool,
            allow_remote,
            fetcher,
            deadline,
            &mut remote_used,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn attach_one(
    conn: &Connection,
    book: &mut Book,
    pool: &[DoubanItem],
    allow_remote: bool,
    fetcher: Option<RemoteFetcher<'_>>,
    deadline: Instant,
    remote_used: &mut usize,
) {
    // Python: `float(book.get("rating_scale") or 5)`：0/缺失时按 5 分制。
    let scale = if book.rating_scale != 0.0 {
        book.rating_scale
    } else {
        5.0
    };
    let douban = douban_from_pool(&book.title, &book.author, pool);
    // 本地已有的分数按它自己的制式判断。
    let has_local = douban.is_some() || normalise(book.rating, scale) > 0.0;
    let want_remote = allow_remote
        && !has_local
        && *remote_used < MAX_REMOTE_BOOKS
        && Instant::now() < deadline;
    // rating_scale == 5 时，book.rating 就是 Z-Library 的原始 5 分制评分；
    // 其他制式（如豆瓣 10 分制）不能再塞给 Z-Library 换算。
    let zlib_rating = if scale == 5.0 { book.rating } else { 0.0 };
    let items = collect(
        conn,
        &book.title,
        zlib_rating,
        douban.as_ref(),
        want_remote,
        fetcher,
    );
    if want_remote
        && items
            .iter()
            .any(|it| it.source == "qidian" || it.source == "qq")
    {
        *remote_used += 1;
    }
    let new_rating = if items.is_empty() {
        None
    } else {
        Some(best_score(&items))
    };
    book.ratings = items;
    if let Some(rating) = new_rating {
        book.rating = rating;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema;
    use rusqlite::Connection;
    use std::cell::{Cell, RefCell};
    use std::collections::HashSet;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        conn
    }

    fn item(source: &str, score: f64) -> RatingItem {
        RatingItem {
            source: source.to_string(),
            label: source_label(source).to_string(),
            score,
            scale: 10.0,
            raw: score,
            votes: 0,
            url: String::new(),
        }
    }

    fn douban_item(title: &str, rating: f64, votes: u64) -> DoubanItem {
        DoubanItem {
            title: title.to_string(),
            url: format!("https://book.douban.com/subject/{votes}/"),
            rating,
            votes,
            ..Default::default()
        }
    }

    // ------------------------------------------------------------------ 换算

    #[test]
    fn normalise_five_point_scale() {
        assert_eq!(normalise(4.5, 5.0), 9.0);
        assert_eq!(normalise(5.0, 5.0), 10.0);
        assert_eq!(normalise(4.2, 5.0), 8.4);
    }

    #[test]
    fn normalise_ten_point_scale() {
        assert_eq!(normalise(9.1, 10.0), 9.1);
        assert_eq!(normalise(8.0, 10.0), 8.0);
    }

    #[test]
    fn normalise_zero_negative_and_bad_scale() {
        assert_eq!(normalise(0.0, 5.0), 0.0);
        assert_eq!(normalise(-1.0, 5.0), 0.0);
        assert_eq!(normalise(5.0, 0.0), 0.0);
        assert_eq!(normalise(5.0, -5.0), 0.0);
        assert_eq!(normalise(f64::NAN, 5.0), 0.0);
        assert_eq!(normalise(5.0, f64::NAN), 0.0);
    }

    #[test]
    fn normalise_caps_at_ten() {
        assert_eq!(normalise(20.0, 10.0), 10.0);
        assert_eq!(normalise(9.0, 5.0), 10.0);
    }

    #[test]
    fn rounding_matches_python_half_even() {
        // Python: round(8.125, 2) == 8.12；round(8.85, 1) == 8.8。
        assert_eq!(normalise(8.125, 10.0), 8.12);
        let pool = vec![douban_item("三体", 8.85, 1)];
        assert_eq!(douban_from_pool("三体", "", &pool).unwrap().raw, 8.8);
    }

    // ------------------------------------------------------------------ best_score

    #[test]
    fn best_score_empty() {
        assert_eq!(best_score(&[]), 0.0);
    }

    #[test]
    fn best_score_prefers_douban() {
        let items = vec![item("zlib", 9.5), item("douban", 8.0)];
        assert_eq!(best_score(&items), 8.0);
    }

    #[test]
    fn best_score_prefers_higher_within_same_source() {
        let items = vec![item("qidian", 8.1), item("qidian", 8.9)];
        assert_eq!(best_score(&items), 8.9);
    }

    #[test]
    fn best_score_skips_zero() {
        let items = vec![item("douban", 0.0), item("zlib", 8.0)];
        assert_eq!(best_score(&items), 8.0);
    }

    #[test]
    fn best_score_known_source_before_unknown() {
        let items = vec![item("unknown", 9.9), item("zlib", 7.5)];
        assert_eq!(best_score(&items), 7.5);
        let only_unknown = vec![item("unknown", 9.9)];
        assert_eq!(best_score(&only_unknown), 9.9);
    }

    // ------------------------------------------------------------------ 缓存

    #[test]
    fn cache_roundtrip() {
        let conn = db();
        let payload = RatingItem {
            source: "qidian".into(),
            label: "起点".into(),
            score: 8.0,
            scale: 10.0,
            raw: 8.0,
            votes: 0,
            url: String::new(),
        };
        cache_put(&conn, "qidian", "缓存测试书", &Some(payload.clone()));
        assert_eq!(cache_get(&conn, "qidian", "缓存测试书"), Some(payload));
    }

    #[test]
    fn cache_missing_returns_none() {
        let conn = db();
        assert!(cache_get(&conn, "qidian", "从没缓存过的书").is_none());
    }

    #[test]
    fn cache_key_uses_core_key() {
        let conn = db();
        cache_put(&conn, "qidian", "三体（典藏版）", &Some(item("qidian", 8.5)));
        // 不同版本共用同一个缓存键。
        let hit = cache_get(&conn, "qidian", "三体");
        assert_eq!(hit.unwrap().score, 8.5);
        let key: String = conn
            .query_row("SELECT cache_key FROM rating_cache", [], |r| r.get(0))
            .unwrap();
        assert_eq!(key, format!("qidian|{}", core_key("三体")));
    }

    #[test]
    fn cache_empty_title_is_noop() {
        let conn = db();
        cache_put(&conn, "qidian", "", &Some(item("qidian", 8.5)));
        assert!(cache_get(&conn, "qidian", "").is_none());
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM rating_cache", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn cache_stores_empty_payload_as_negative_result() {
        let conn = db();
        cache_put(&conn, "qidian", "抓不到的书", &None);
        // 对外仍是「没有可用评分」。
        assert!(cache_get(&conn, "qidian", "抓不到的书").is_none());
        // 但库里确实写了一条空 payload，供内部识别失败缓存。
        let (payload, key): (String, String) = conn
            .query_row(
                "SELECT payload, cache_key FROM rating_cache",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(payload, "{}");
        assert_eq!(key, format!("qidian|{}", core_key("抓不到的书")));
        assert!(matches!(
            cache_lookup(&conn, "qidian", "抓不到的书"),
            CacheLookup::Negative
        ));
    }

    #[test]
    fn cache_expires_after_seven_days() {
        let conn = db();
        cache_put(&conn, "qidian", "过期测试书", &Some(item("qidian", 8.5)));
        // 6 天内仍有效。
        conn.execute(
            "UPDATE rating_cache SET created_at = created_at - ?1",
            params![6 * 86400],
        )
        .unwrap();
        assert!(cache_get(&conn, "qidian", "过期测试书").is_some());
        // 超过 7 天失效。
        conn.execute(
            "UPDATE rating_cache SET created_at = created_at - ?1",
            params![2 * 86400],
        )
        .unwrap();
        assert!(cache_get(&conn, "qidian", "过期测试书").is_none());
    }

    #[test]
    fn cache_put_overwrites_existing_entry() {
        let conn = db();
        cache_put(&conn, "qidian", "覆盖测试书", &Some(item("qidian", 8.0)));
        cache_put(&conn, "qidian", "覆盖测试书", &Some(item("qidian", 9.2)));
        assert_eq!(cache_get(&conn, "qidian", "覆盖测试书").unwrap().score, 9.2);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM rating_cache", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    // ------------------------------------------------------------------ 豆瓣池

    #[test]
    fn douban_from_pool_matches_core_key() {
        let pool = vec![
            douban_item("别的书", 7.5, 10),
            douban_item("三体（典藏版）", 9.0, 1234),
        ];
        let found = douban_from_pool("三体", "", &pool).unwrap();
        assert_eq!(found.source, "douban");
        assert_eq!(found.label, "豆瓣");
        assert_eq!(found.score, 9.0);
        assert_eq!(found.scale, 10.0);
        assert_eq!(found.raw, 9.0);
        assert_eq!(found.votes, 1234);
        assert!(found.url.contains("1234"));
    }

    #[test]
    fn douban_from_pool_none_cases() {
        let pool = vec![douban_item("三体", 9.0, 10)];
        assert!(douban_from_pool("", "", &pool).is_none());
        assert!(douban_from_pool("不存在", "", &pool).is_none());
        assert!(douban_from_pool("三体", "", &[]).is_none());
        // 命中同名但无评分 -> None（不继续往后找）。
        let no_rating = vec![
            douban_item("三体", 0.0, 0),
            douban_item("三体", 9.0, 10),
        ];
        assert!(douban_from_pool("三体", "", &no_rating).is_none());
    }

    #[test]
    fn douban_from_pool_uses_author_when_titles_repeat() {
        let with_author = |title: &str, author: &str, rating: f64, votes: u64| {
            let mut item = douban_item(title, rating, votes);
            item.abstract_ = format!("{author} / 出版社 / 2020 / 45");
            item
        };
        let pool = vec![
            with_author("活着", "余华", 9.4, 100),
            with_author("活着", "张三", 6.1, 5),
        ];
        // 作者对得上：取对的那本。
        assert_eq!(douban_from_pool("活着", "余华", &pool).unwrap().raw, 9.4);
        assert_eq!(douban_from_pool("活着", "张三 著", &pool).unwrap().raw, 6.1);
        // 作者对不上：不张冠李戴。
        assert!(douban_from_pool("活着", "李四", &pool).is_none());
        // 库里没有作者：退回第一条（老行为）。
        assert_eq!(douban_from_pool("活着", "", &pool).unwrap().raw, 9.4);
    }

    // ------------------------------------------------------------------ collect

    #[test]
    fn collect_empty_title() {
        let conn = db();
        assert!(collect(&conn, "", 4.0, None, true, None).is_empty());
        assert!(collect(&conn, "   ", 4.0, None, true, None).is_empty());
    }

    #[test]
    fn collect_returns_zlib_only() {
        let conn = db();
        let items = collect(&conn, "某本书", 4.2, None, false, None);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].source, "zlib");
        assert_eq!(items[0].score, 8.4);
        assert_eq!(items[0].scale, 5.0);
        assert_eq!(items[0].raw, 4.2);
        assert_eq!(items[0].label, "Z-Library");
    }

    #[test]
    fn collect_merges_douban_and_zlib_in_order() {
        let conn = db();
        let douban = item("douban", 9.0);
        let items = collect(&conn, "某本书", 4.0, Some(&douban), false, None);
        let sources: Vec<&str> = items.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(sources, vec!["douban", "zlib"]);
        assert_eq!(items[0].score, 9.0);
        assert_eq!(items[1].score, 8.0);
    }

    #[test]
    fn collect_ignores_zero_douban() {
        let conn = db();
        let douban = item("douban", 0.0);
        let items = collect(&conn, "某本书", 4.0, Some(&douban), false, None);
        let sources: Vec<&str> = items.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(sources, vec!["zlib"]);
    }

    #[test]
    fn collect_remote_merges_sources_in_order() {
        let conn = db();
        let douban = item("douban", 9.0);
        let fetcher = |source: &str, _title: &str| -> Option<RatingItem> {
            Some(item(source, 8.7))
        };
        let items = collect(&conn, "某本书", 4.0, Some(&douban), true, Some(&fetcher));
        let sources: Vec<&str> = items.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(sources, vec!["douban", "qidian", "qq", "zlib"]);
        assert_eq!(items.len(), MAX_SOURCES);
        // 同一来源不能重复。
        let unique: HashSet<&str> = items.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(unique.len(), sources.len());
    }

    #[test]
    fn collect_remote_not_called_when_disallowed() {
        let conn = db();
        let calls = Cell::new(0);
        let fetcher = |source: &str, _title: &str| -> Option<RatingItem> {
            calls.set(calls.get() + 1);
            Some(item(source, 8.7))
        };
        let items = collect(&conn, "某本书", 4.2, None, false, Some(&fetcher));
        assert_eq!(calls.get(), 0);
        let sources: Vec<&str> = items.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(sources, vec!["zlib"]);
    }

    #[test]
    fn collect_remote_uses_cache_on_second_call() {
        let conn = db();
        let calls = RefCell::new(Vec::<(String, String)>::new());
        let fetcher = |source: &str, title: &str| -> Option<RatingItem> {
            calls.borrow_mut().push((source.to_string(), title.to_string()));
            Some(item(source, 8.7))
        };
        let first = collect(&conn, "缓存命中书", 4.0, None, true, Some(&fetcher));
        assert_eq!(calls.borrow().len(), 2); // qidian + qq
        assert_eq!(
            calls.borrow().clone(),
            vec![
                ("qidian".to_string(), "缓存命中书".to_string()),
                ("qq".to_string(), "缓存命中书".to_string())
            ]
        );
        let second = collect(&conn, "缓存命中书", 4.0, None, true, Some(&fetcher));
        assert_eq!(calls.borrow().len(), 2, "第二次应命中缓存，不再调用 fetcher");
        assert_eq!(first, second);
        let sources: Vec<&str> = second.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(sources, vec!["qidian", "qq", "zlib"]);
    }

    #[test]
    fn collect_remote_caches_failure() {
        let conn = db();
        let calls = Cell::new(0);
        let fetcher = |_source: &str, _title: &str| -> Option<RatingItem> {
            calls.set(calls.get() + 1);
            None
        };
        let first = collect(&conn, "抓不到的书", 0.0, None, true, Some(&fetcher));
        assert!(first.is_empty());
        assert_eq!(calls.get(), 2);
        let second = collect(&conn, "抓不到的书", 0.0, None, true, Some(&fetcher));
        assert!(second.is_empty());
        assert_eq!(calls.get(), 2, "失败结果也应缓存，第二次不再重试");
    }

    #[test]
    fn collect_remote_none_fetcher_stays_local() {
        let conn = db();
        let items = collect(&conn, "某本书", 4.2, None, true, None);
        let sources: Vec<&str> = items.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(sources, vec!["zlib"]);
    }

    #[test]
    fn collect_never_exceeds_max_sources() {
        let conn = db();
        let douban = item("douban", 9.0);
        let fetcher = |source: &str, _title: &str| -> Option<RatingItem> {
            Some(item(source, 8.0))
        };
        let items = collect(&conn, "书", 4.0, Some(&douban), true, Some(&fetcher));
        assert!(items.len() <= MAX_SOURCES);
        assert_eq!(items.len(), 4);
    }

    // ------------------------------------------------------------------ attach / attach_many

    #[test]
    fn attach_many_sets_ratings_from_local_zlib() {
        let conn = db();
        let calls = Cell::new(0);
        let fetcher = |_source: &str, _title: &str| -> Option<RatingItem> {
            calls.set(calls.get() + 1);
            Some(item("qidian", 9.5))
        };
        let mut books = vec![
            Book {
                title: "书A".into(),
                rating: 4.0,
                rating_scale: 5.0,
                ..Default::default()
            },
            Book {
                title: "书B".into(),
                rating: 0.0,
                rating_scale: 5.0,
                ..Default::default()
            },
        ];
        // 书A 本地有分 -> 不抓外站；书B 无分 -> 抓外站。
        attach_many(&conn, &mut books, &[], true, Some(&fetcher));
        assert!(books.iter().all(|b| !b.ratings.is_empty()));
        assert_eq!(books[0].rating, 8.0);
        assert_eq!(books[0].ratings.len(), 1);
        assert_eq!(books[0].ratings[0].source, "zlib");
        // 书B 唯一一次外站抓取（两个来源 qidian + qq），不包含书A。
        assert_eq!(calls.get(), 2);
        assert_eq!(books[1].rating, 9.5);
        assert_eq!(books[1].ratings.len(), 2);
    }

    #[test]
    fn attach_many_local_rated_never_calls_fetcher() {
        let conn = db();
        let calls = Cell::new(0);
        let fetcher = |source: &str, _title: &str| -> Option<RatingItem> {
            calls.set(calls.get() + 1);
            Some(item(source, 9.9))
        };
        let mut books = vec![Book {
            title: "本地有分".into(),
            rating: 4.0,
            rating_scale: 5.0,
            ..Default::default()
        }];
        attach_many(&conn, &mut books, &[], true, Some(&fetcher));
        assert_eq!(calls.get(), 0);
        assert_eq!(books[0].rating, 8.0);
    }

    #[test]
    fn attach_many_douban_pool_counts_as_local() {
        let conn = db();
        let calls = Cell::new(0);
        let fetcher = |source: &str, _title: &str| -> Option<RatingItem> {
            calls.set(calls.get() + 1);
            Some(item(source, 9.9))
        };
        let pool = vec![douban_item("三体", 9.0, 100)];
        let mut books = vec![Book {
            title: "三体".into(),
            rating: 0.0,
            rating_scale: 5.0,
            ..Default::default()
        }];
        attach_many(&conn, &mut books, &pool, true, Some(&fetcher));
        assert_eq!(calls.get(), 0);
        assert_eq!(books[0].ratings.len(), 1);
        assert_eq!(books[0].ratings[0].source, "douban");
        assert_eq!(books[0].rating, 9.0);
    }

    #[test]
    fn attach_many_remote_disallowed_does_not_call_fetcher() {
        let conn = db();
        let calls = Cell::new(0);
        let fetcher = |source: &str, _title: &str| -> Option<RatingItem> {
            calls.set(calls.get() + 1);
            Some(item(source, 9.9))
        };
        let mut books = vec![Book {
            title: "没分的书".into(),
            rating: 0.0,
            rating_scale: 5.0,
            ..Default::default()
        }];
        attach_many(&conn, &mut books, &[], false, Some(&fetcher));
        assert_eq!(calls.get(), 0);
        assert!(books[0].ratings.is_empty());
        assert_eq!(books[0].rating, 0.0);
    }

    #[test]
    fn attach_many_ten_point_rating_is_not_zlib_raw() {
        let conn = db();
        let calls = Cell::new(0);
        let fetcher = |source: &str, _title: &str| -> Option<RatingItem> {
            calls.set(calls.get() + 1);
            Some(item(source, 9.9))
        };
        let mut books = vec![Book {
            title: "豆瓣来的书".into(),
            rating: 8.5,
            rating_scale: 10.0,
            ..Default::default()
        }];
        attach_many(&conn, &mut books, &[], true, Some(&fetcher));
        // 10 分制的 8.5 不能当 5 分制传给 Z-Library：既没有 zlib 条目，也算本地有分不抓外站。
        assert_eq!(calls.get(), 0);
        assert!(books[0].ratings.is_empty());
        assert_eq!(books[0].rating, 8.5);
    }

    #[test]
    fn attach_many_default_scale_treats_rating_as_five_point() {
        let conn = db();
        let mut books = vec![Book {
            title: "默认制式".into(),
            rating: 4.0,
            rating_scale: 0.0,
            ..Default::default()
        }];
        attach_many(&conn, &mut books, &[], false, None);
        assert_eq!(books[0].ratings.len(), 1);
        assert_eq!(books[0].ratings[0].source, "zlib");
        assert_eq!(books[0].rating, 8.0);
    }

    #[test]
    fn attach_many_max_five_remote_books() {
        let conn = db();
        let fetched_titles = RefCell::new(Vec::<String>::new());
        let fetcher = |source: &str, title: &str| -> Option<RatingItem> {
            fetched_titles.borrow_mut().push(title.to_string());
            Some(item(source, 8.0))
        };
        let mut books: Vec<Book> = (0..7)
            .map(|i| Book {
                title: format!("无分书{i}"),
                rating: 0.0,
                rating_scale: 5.0,
                ..Default::default()
            })
            .collect();
        attach_many(&conn, &mut books, &[], true, Some(&fetcher));
        let unique: HashSet<String> = fetched_titles.borrow().iter().cloned().collect();
        assert_eq!(unique.len(), MAX_REMOTE_BOOKS);
        for book in &books[..5] {
            assert!(!book.ratings.is_empty());
            assert_eq!(book.rating, 8.0);
        }
        for book in &books[5..] {
            assert!(book.ratings.is_empty());
            assert_eq!(book.rating, 0.0);
        }
    }

    #[test]
    fn attach_many_handles_bad_books() {
        let conn = db();
        let mut books = vec![
            Book {
                title: String::new(),
                ..Default::default()
            },
            Book::default(),
        ];
        attach_many(&conn, &mut books, &[], true, None);
        assert!(books.iter().all(|b| b.ratings.is_empty()));
    }

    #[test]
    fn attach_single_local_rated_skips_fetcher() {
        let conn = db();
        let calls = Cell::new(0);
        let fetcher = |source: &str, _title: &str| -> Option<RatingItem> {
            calls.set(calls.get() + 1);
            Some(item(source, 9.9))
        };
        let mut book = Book {
            title: "单本有分".into(),
            rating: 4.0,
            rating_scale: 5.0,
            ..Default::default()
        };
        attach(&conn, &mut book, &[], true, Some(&fetcher));
        assert_eq!(calls.get(), 0);
        assert_eq!(book.rating, 8.0);
        assert_eq!(book.ratings.len(), 1);
    }

    #[test]
    fn attach_single_unrated_fetches_remote() {
        let conn = db();
        let fetcher = |source: &str, _title: &str| -> Option<RatingItem> {
            Some(item(source, 8.7))
        };
        let mut book = Book {
            title: "单本无分".into(),
            rating: 0.0,
            rating_scale: 5.0,
            ..Default::default()
        };
        attach(&conn, &mut book, &[], true, Some(&fetcher));
        let sources: Vec<&str> = book.ratings.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(sources, vec!["qidian", "qq"]);
        assert_eq!(book.rating, 8.7);
    }

    #[test]
    fn attach_single_respects_allow_remote_false() {
        let conn = db();
        let calls = Cell::new(0);
        let fetcher = |source: &str, _title: &str| -> Option<RatingItem> {
            calls.set(calls.get() + 1);
            Some(item(source, 9.0))
        };
        let mut book = Book {
            title: "单本无分".into(),
            ..Default::default()
        };
        attach(&conn, &mut book, &[], false, Some(&fetcher));
        assert_eq!(calls.get(), 0);
        assert!(book.ratings.is_empty());
    }
}

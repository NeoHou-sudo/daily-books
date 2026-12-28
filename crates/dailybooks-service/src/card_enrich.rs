//! v3.8 AC2 / AC3 / AC4：推荐卡片补「真封面 + 豆瓣评分」，按「书名 + 作者」匹配。
//!
//! 本地优先：豆瓣池 → 卡片缓存 → 书库已有封面；都没有时才联网（豆瓣联想 + 条目页），
//! 每次最多联网 [`MAX_NETWORK_CARDS`] 张卡片，结果写进 `card_cache` 与 `douban_content`
//! （30 天有效）。没网 / 失败就保持原样，不编造。

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use dailybooks_core::{recommender, taxonomy, DoubanItem};
use dailybooks_store as store;

/// 缓存有效期（秒）。
const CACHE_TTL: f64 = 30.0 * 24.0 * 3600.0;
/// 每次最多联网多少张卡片。
const MAX_NETWORK_CARDS: usize = 8;

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 一张卡片缓存。
struct CachedCard {
    cover: String,
    rating: f64,
    votes: i64,
    url: String,
    author: String,
    fetched_at: f64,
}

fn read_cache(conn: &Connection, key: &str) -> Option<CachedCard> {
    conn.query_row(
        "SELECT cover, rating, votes, url, author, fetched_at FROM card_cache WHERE key = ?1",
        params![key],
        |r| {
            Ok(CachedCard {
                cover: r.get(0)?,
                rating: r.get(1)?,
                votes: r.get(2)?,
                url: r.get(3)?,
                author: r.get(4)?,
                fetched_at: r.get(5)?,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

fn write_cache(conn: &Connection, key: &str, card: &CachedCard) {
    let _ = conn.execute(
        "INSERT INTO card_cache(key, cover, rating, votes, url, author, fetched_at) \
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7) \
         ON CONFLICT(key) DO UPDATE SET cover = excluded.cover, rating = excluded.rating, \
         votes = excluded.votes, url = excluded.url, author = excluded.author, \
         fetched_at = excluded.fetched_at",
        params![
            key,
            card.cover,
            card.rating,
            card.votes,
            card.url,
            card.author,
            card.fetched_at
        ],
    );
}

/// 豆瓣池里按「书名 + 作者」找条目（同名不同作者用作者区分）。
fn pool_item<'a>(pool: &'a [DoubanItem], title: &str, author: &str) -> Option<&'a DoubanItem> {
    let key = taxonomy::core_key(title);
    if key.is_empty() {
        return None;
    }
    let same: Vec<&DoubanItem> = pool
        .iter()
        .filter(|item| taxonomy::core_key(&item.title) == key)
        .collect();
    let first = *same.first()?;
    if author.trim().is_empty() {
        return Some(first);
    }
    if let Some(item) = same.iter().find(|item| {
        let a = recommender::douban_author(item);
        !a.is_empty() && taxonomy::authors_match(author, &a)
    }) {
        return Some(item);
    }
    if same.len() == 1 && recommender::douban_author(first).is_empty() {
        return Some(first);
    }
    None
}

fn text_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn num_of(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

/// 书库（目录）里按书名键找已有封面。
fn catalog_cover(conn: &Connection, title: &str) -> String {
    let key = taxonomy::core_key(title);
    if key.is_empty() {
        return String::new();
    }
    conn.query_row(
        "SELECT cover FROM catalog_books WHERE dedupe_key = ?1 AND cover <> '' LIMIT 1",
        params![key],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or_default()
}

/// 一张卡片需要的补全工作（本地做不了的部分）。
struct Need {
    index: usize,
    key: String,
    title: String,
    author: String,
    want_cover: bool,
    want_rating: bool,
}

/// 联网结果。
struct NetHit {
    cover: String,
    rating: f64,
    votes: i64,
    url: String,
    author: String,
    summary: String,
    reviews: Value,
}

/// 给推荐卡片补真封面、豆瓣评分（优先显示豆瓣）。就地修改 [cards]。
pub(crate) fn enrich_cards(conn: &Connection, cards: &mut [Value]) {
    let pool = recommender::load_douban_pool();
    enrich_cards_with_pool(conn, cards, &pool);
}

/// 同 [`enrich_cards`]，豆瓣池由调用方传入（测试用，不读本地池文件）。
pub(crate) fn enrich_cards_with_pool(conn: &Connection, cards: &mut [Value], pool: &[DoubanItem]) {
    if cards.is_empty() {
        return;
    }
    let mut needs: Vec<Need> = Vec::new();
    for (index, card) in cards.iter_mut().enumerate() {
        if !card.is_object() {
            continue;
        }
        let title = text_of(card, "title");
        let author = text_of(card, "author");
        if title.is_empty() {
            continue;
        }
        let source = text_of(card, "source");
        let key = store::content_key(&title, &author);
        if key.is_empty() {
            continue;
        }
        let mut cover = text_of(card, "cover");
        let mut rating = num_of(card, "douban_rating");
        let mut votes = num_of(card, "douban_votes") as i64;
        // 豆瓣榜单栏自带豆瓣封面和评分，不用再补。
        let is_douban_card = source == "douban";
        // 豆瓣来源的卡片（今日书单里的豆瓣候选）：评分本来就在 `rating` 字段（10 分制），
        // 不补进 `douban_rating` 的话前端会把它当成 zlib 的 5 分制 ×2，显示成 10.0。
        if is_douban_card && rating <= 0.0 {
            let own = num_of(card, "rating");
            let scale = num_of(card, "rating_scale");
            if own > 0.0 && (scale == 0.0 || scale >= 10.0) {
                rating = own;
                if votes <= 0 {
                    votes = num_of(card, "votes") as i64;
                }
            }
        }
        let mut douban_cover = String::new();
        let mut douban_rating = 0.0f64;
        let mut douban_votes = 0i64;

        // 1) 豆瓣池（本地）。
        if let Some(item) = pool_item(pool, &title, &author) {
            if !item.cover.trim().is_empty() {
                douban_cover = item.cover.clone();
            }
            if item.rating > 0.0 {
                douban_rating = item.rating;
                douban_votes = item.votes as i64;
            }
        }
        // 2) 卡片缓存（本地）。
        let cached = read_cache(conn, &key);
        let cache_fresh = cached
            .as_ref()
            .map(|c| c.fetched_at > 0.0 && now_secs() - c.fetched_at < CACHE_TTL)
            .unwrap_or(false);
        if cache_fresh {
            let c = cached.as_ref().unwrap();
            if douban_cover.is_empty() {
                douban_cover = c.cover.clone();
            }
            if douban_rating <= 0.0 && c.rating > 0.0 {
                douban_rating = c.rating;
                douban_votes = c.votes;
            }
        }
        // 3) 书库已有封面（本地兜底）。
        if cover.is_empty() && douban_cover.is_empty() {
            cover = catalog_cover(conn, &title);
        }
        // 非豆瓣栏的卡片：查到豆瓣封面就换成豆瓣封面（Z-Library 占位图不是真封面）。
        if !is_douban_card && !douban_cover.is_empty() {
            cover = douban_cover.clone();
        }
        if !is_douban_card && douban_rating > 0.0 {
            rating = douban_rating;
            votes = douban_votes;
        }
        if let Some(obj) = card.as_object_mut() {
            obj.insert("cover".to_string(), Value::String(cover.clone()));
            obj.insert("douban_rating".to_string(), json!(rating));
            obj.insert("douban_votes".to_string(), json!(votes));
        }

        // 4) 还缺封面或评分，且缓存里没有「查过没有」的记录 → 排队联网。
        let need_network =
            !is_douban_card && !cache_fresh && (cover.is_empty() || rating <= 0.0);
        if need_network {
            needs.push(Need {
                index,
                key,
                title,
                author,
                want_cover: cover.is_empty(),
                want_rating: rating <= 0.0,
            });
        }
    }
    needs.truncate(MAX_NETWORK_CARDS);
    if needs.is_empty() {
        return;
    }
    // 联网部分并行跑：联想接口拿封面 / 地址，条目页拿评分 / 简介。
    let results: Vec<(usize, Option<NetHit>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = needs
            .iter()
            .map(|need| {
                let title = need.title.clone();
                let author = need.author.clone();
                scope.spawn(move || (need.index, fetch_network(&title, &author)))
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .collect()
    });
    for (index, hit) in results {
        let Some(need) = needs.iter().find(|n| n.index == index) else {
            continue;
        };
        let Some(card) = cards.get_mut(index) else {
            continue;
        };
        let Some(obj) = card.as_object_mut() else {
            continue;
        };
        match hit {
            Some(hit) => {
                if need.want_cover && !hit.cover.is_empty() {
                    obj.insert("cover".to_string(), Value::String(hit.cover.clone()));
                }
                if need.want_rating && hit.rating > 0.0 {
                    obj.insert("douban_rating".to_string(), json!(hit.rating));
                    obj.insert("douban_votes".to_string(), json!(hit.votes));
                }
                // 简介 / 短评也写进缓存，详情页不用再联网。
                if !hit.url.is_empty() {
                    let _ = store::save_douban_content(
                        conn,
                        &need.key,
                        &hit.url,
                        &hit.summary,
                        &hit.reviews,
                        hit.rating,
                        hit.votes,
                    );
                }
                write_cache(
                    conn,
                    &need.key,
                    &CachedCard {
                        cover: hit.cover,
                        rating: hit.rating,
                        votes: hit.votes,
                        url: hit.url,
                        author: hit.author,
                        fetched_at: now_secs(),
                    },
                );
            }
            None => {
                // 没查到也记一笔（负缓存），30 天内不再为这张卡片联网。
                write_cache(
                    conn,
                    &need.key,
                    &CachedCard {
                        cover: String::new(),
                        rating: 0.0,
                        votes: 0,
                        url: String::new(),
                        author: String::new(),
                        fetched_at: now_secs(),
                    },
                );
            }
        }
    }
}

/// 联网补全一张卡片：豆瓣联想（书名 + 作者）→ 条目页（评分 / 简介 / 短评）。
fn fetch_network(title: &str, author: &str) -> Option<NetHit> {
    // 单元测试默认不联网（要真联网设 DAILY_BOOKS_NET_TESTS=1）。
    if cfg!(test) && std::env::var("DAILY_BOOKS_NET_TESTS").ok().as_deref() != Some("1") {
        return None;
    }
    let hit = match dailybooks_net::douban::suggest_book(title, author) {
        Ok(Some(hit)) => hit,
        _ => return None,
    };
    if hit.url.is_empty() {
        return None;
    }
    let fetched = dailybooks_net::book_detail::fetch_douban(&hit.url, 6.0);
    if fetched.get("error").is_some() {
        // 条目页没抓到：至少封面和作者还能用。
        return Some(NetHit {
            cover: hit.cover,
            rating: 0.0,
            votes: 0,
            url: String::new(),
            author: hit.author,
            summary: String::new(),
            reviews: Value::Array(Vec::new()),
        });
    }
    Some(NetHit {
        cover: if hit.cover.is_empty() {
            String::new()
        } else {
            hit.cover
        },
        rating: fetched.get("rating").and_then(Value::as_f64).unwrap_or(0.0),
        votes: fetched.get("votes").and_then(Value::as_i64).unwrap_or(0),
        url: hit.url,
        author: hit.author,
        summary: fetched
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        reviews: fetched
            .get("reviews")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool_item_with(title: &str, author: &str, rating: f64, cover: &str) -> DoubanItem {
        DoubanItem {
            title: title.to_string(),
            cover: cover.to_string(),
            abstract_: format!("{author} / 出版社 / 2020 / 45"),
            rating,
            votes: 100,
            ..Default::default()
        }
    }

    #[test]
    fn pool_item_matches_author_when_titles_repeat() {
        let pool = vec![
            pool_item_with("活着", "余华", 9.4, "https://img/a.jpg"),
            pool_item_with("活着", "张三", 6.1, "https://img/b.jpg"),
        ];
        let hit = pool_item(&pool, "活着", "余华 著").unwrap();
        assert_eq!(hit.cover, "https://img/a.jpg");
        let hit2 = pool_item(&pool, "活着", "张三").unwrap();
        assert_eq!(hit2.cover, "https://img/b.jpg");
        assert!(pool_item(&pool, "活着", "李四").is_none());
    }

    #[test]
    fn enrich_cards_uses_local_pool_without_network() {
        let dir = std::env::temp_dir().join(format!("dailybooks-card-enrich-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = dailybooks_store::open(dir.join("t.db")).unwrap();
        let pool = vec![pool_item_with("活着", "余华", 9.4, "https://img/cover.jpg")];
        let mut cards = vec![json!({
            "title": "活着",
            "author": "余华",
            "cover": "",
            "source": "zsearch",
            "douban_rating": 0.0,
            "douban_votes": 0,
        })];
        enrich_cards_with_pool(&conn, &mut cards, &pool);
        assert_eq!(cards[0]["cover"], "https://img/cover.jpg");
        assert_eq!(cards[0]["douban_rating"], 9.4);
        assert_eq!(cards[0]["douban_votes"], 100);

        // 豆瓣榜单栏自带豆瓣封面和评分，原样保留。
        let mut douban_cards = vec![json!({
            "title": "活着",
            "author": "余华",
            "cover": "https://img/douban.jpg",
            "source": "douban",
            "douban_rating": 9.1,
            "douban_votes": 200,
        })];
        enrich_cards_with_pool(&conn, &mut douban_cards, &pool);
        assert_eq!(douban_cards[0]["cover"], "https://img/douban.jpg");
        assert_eq!(douban_cards[0]["douban_rating"], 9.1);

        // 今日书单里的豆瓣候选：评分只在 `rating`（10 分制）里 → 补进 douban_rating，
        // 否则前端按 zlib 5 分制 ×2 显示成 10.0。
        let mut today_cards = vec![json!({
            "title": "清代地方政府",
            "author": "瞿同祖",
            "cover": "https://img/douban.jpg",
            "source": "douban",
            "rating": 9.3,
            "rating_scale": 10.0,
            "votes": 2282,
            "douban_rating": 0.0,
            "douban_votes": 0,
        })];
        enrich_cards_with_pool(&conn, &mut today_cards, &pool);
        assert_eq!(today_cards[0]["douban_rating"], 9.3);
        assert_eq!(today_cards[0]["douban_votes"], 2282);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

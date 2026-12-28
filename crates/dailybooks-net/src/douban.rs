//! 豆瓣候选池抓取：榜单（chart）+ 标签页（tag）。
//!
//! HTML 解析与合并复用 `dailybooks_core::recommender`（与离线推荐口径完全一致），
//! 本模块只负责抓取调度：单页失败跳过，全部失败才返回错误；部分成功返回已抓到的内容。

use dailybooks_core::model::DoubanItem;
use dailybooks_core::recommender::{merge_douban_pool as core_merge_douban_pool, parse_douban_chart, parse_douban_tag};

/// 默认每个页面请求的超时（秒），与 Python `HTTP_TIMEOUT` 一致。
pub const HTTP_TIMEOUT: f64 = 10.0;

/// 豆瓣榜单栏目（与 Python `DOUBAN_SECTIONS` 一致）。
pub const DOUBAN_SECTIONS: &[(&str, &str)] = &[
    ("全部", "https://book.douban.com/chart"),
    ("历史文化", "https://book.douban.com/chart?subcat=history"),
    ("社会纪实", "https://book.douban.com/chart?subcat=social"),
    ("小说", "https://book.douban.com/chart?subcat=novel"),
    ("文学", "https://book.douban.com/chart?subcat=literary"),
];

/// 豆瓣标签（与 Python `DOUBAN_TAGS` 一致）。
pub const DOUBAN_TAGS: &[&str] = &["心理学", "历史", "中国史", "小说", "推理", "文学"];

/// 标签页地址。
pub fn tag_url(tag: &str) -> String {
    format!("https://book.douban.com/tag/{}", urlencoding::encode(tag))
}

/// 合并同一本书（按 `core_key` 去重），委托核心模块实现以保持与离线推荐一致。
pub fn merge_douban_pool(pool: Vec<DoubanItem>) -> Vec<DoubanItem> {
    core_merge_douban_pool(pool)
}

fn collect_pool<F>(
    sections: &[(&str, &str)],
    tags: &[&str],
    mut fetch: F,
) -> Result<Vec<DoubanItem>, String>
where
    F: FnMut(&str) -> Result<String, String>,
{
    let mut pool: Vec<DoubanItem> = Vec::new();
    let mut ok_pages = 0usize;
    let mut last_error = String::new();

    for (section, url) in sections {
        match fetch(url) {
            Ok(html) => {
                ok_pages += 1;
                pool.extend(parse_douban_chart(&html, section));
            }
            Err(err) => {
                last_error = err;
            }
        }
    }
    for tag in tags {
        let url = tag_url(tag);
        match fetch(&url) {
            Ok(html) => {
                ok_pages += 1;
                pool.extend(parse_douban_tag(&html, tag));
            }
            Err(err) => {
                last_error = err;
            }
        }
    }

    if ok_pages == 0 && (!sections.is_empty() || !tags.is_empty()) {
        // 全部页面都失败：返回错误；调用方通常会回退到本地缓存。
        let detail = if last_error.is_empty() {
            "网络请求全部失败".to_string()
        } else {
            last_error
        };
        return Err(format!("豆瓣抓取失败：{detail}"));
    }
    Ok(merge_douban_pool(pool))
}

/// 抓取豆瓣榜单与标签页并合并候选池。
///
/// - 单页失败只跳过该页；
/// - 只要有一页抓取成功就返回合并后的结果（即使解析为空也返回空向量）；
/// - 所有页面都失败时返回 `Err`。
pub fn fetch_douban_pool(timeout_secs: f64) -> Result<Vec<DoubanItem>, String> {
    let timeout = if timeout_secs.is_finite() && timeout_secs > 0.0 {
        timeout_secs
    } else {
        HTTP_TIMEOUT
    };
    collect_pool(DOUBAN_SECTIONS, DOUBAN_TAGS, |url| {
        crate::http::get_text(url, timeout)
    })
}

/// 豆瓣站点根地址（联想接口用）。
const DOUBAN_BASE: &str = "https://book.douban.com";

/// 用书名找豆瓣条目地址（`/j/subject_suggest`，带 `Referer` 与桌面 UA）。
///
/// 返回第一条 `/subject/<id>/` 地址；没有结果或接口异常返回 `Ok(None)` / `Err`。
pub fn suggest_url(title: &str) -> Result<Option<String>, crate::zlib::NetError> {
    suggest_url_at(DOUBAN_BASE, title)
}

/// 豆瓣联想接口返回的一条结果（v3.8 AC2 / AC4）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SuggestHit {
    pub url: String,
    pub title: String,
    /// 联想接口给的作者（`author_name`，可能为空）。
    pub author: String,
    /// 封面图地址（`pic`）。
    pub cover: String,
}

/// 用书名 + 作者找豆瓣条目：联想接口按书名查，结果里挑作者对得上的那条。
///
/// 作者为空时取第一条；作者对不上且只有一条没写作者的结果时仍接受，否则返回 `None`（不张冠李戴）。
pub fn suggest_book(title: &str, author: &str) -> Result<Option<SuggestHit>, crate::zlib::NetError> {
    let hits = suggest_items_at(DOUBAN_BASE, title)?;
    Ok(pick_suggest_hit(&hits, author))
}

fn pick_suggest_hit(hits: &[SuggestHit], author: &str) -> Option<SuggestHit> {
    let books: Vec<&SuggestHit> = hits
        .iter()
        .filter(|h| !h.url.is_empty() && h.url.contains("/subject/"))
        .collect();
    if author.trim().is_empty() {
        return books.first().map(|h| (*h).clone());
    }
    if let Some(hit) = books
        .iter()
        .find(|h| !h.author.trim().is_empty() && dailybooks_core::taxonomy::authors_match(author, &h.author))
    {
        return Some((*hit).clone());
    }
    if books.len() == 1 && books[0].author.trim().is_empty() {
        return Some(books[0].clone());
    }
    None
}

/// `suggest_url` 的可指定站点版本（测试用本地 mock 服务器）。
fn suggest_url_at(base: &str, title: &str) -> Result<Option<String>, crate::zlib::NetError> {
    let hits = suggest_items_at(base, title)?;
    Ok(parse_suggest_subject(&hits))
}

/// 请求联想接口并解析成条目列表（`suggest_url_at` 与 `suggest_book` 共用）。
fn suggest_items_at(base: &str, title: &str) -> Result<Vec<SuggestHit>, crate::zlib::NetError> {
    use crate::zlib::NetError;
    let q = title.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!("{base}/j/subject_suggest?q={}", urlencoding::encode(q));
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .user_agent(crate::http::UA)
        .build()
        .map_err(|e| NetError::Network(e.to_string()))?;
    let resp = client
        .get(&url)
        .header("Referer", format!("{DOUBAN_BASE}/"))
        .header("Accept", "application/json, text/javascript, */*; q=0.01")
        .send()
        .map_err(|e| NetError::Network(e.to_string()))?;
    let status = resp.status();
    let body = resp.text().map_err(|e| NetError::Network(e.to_string()))?;
    if !status.is_success() {
        return Err(NetError::HttpStatus {
            status: status.as_u16(),
            message: "豆瓣联想接口失败".to_string(),
        });
    }
    Ok(parse_suggest_items(&body))
}

/// 解析联想接口的 JSON 数组。
fn parse_suggest_items(body: &str) -> Vec<SuggestHit> {
    let Ok(items) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let text_of = |item: &serde_json::Value, key: &str| -> String {
        item.get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    items
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|item| SuggestHit {
                    url: text_of(item, "url"),
                    title: text_of(item, "title"),
                    author: text_of(item, "author_name"),
                    cover: text_of(item, "pic"),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 从解析好的联想结果里取第一条 `/subject/` 地址。
fn parse_suggest_subject(hits: &[SuggestHit]) -> Option<String> {
    hits.iter()
        .map(|h| h.url.clone())
        .find(|u| u.contains("/subject/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    const CHART_FIXTURE: &str = r#"
<html><body>
<ul class="chart-dashed-list">
<li class="media clearfix">
  <div class="media__body">
    <h2 class="clearfix"><a href="https://book.douban.com/subject/1001/" class="">三体</a></h2>
    <p class="subject-abstract color-gray">刘慈欣 / 重庆出版社 / 2008-1</p>
    <div class="rating"><span class="font-small fleft"> 9.3 </span><span class="pl">(12345人评价)</span></div>
    <div class="tags"><span class="tag">科幻</span><span class="tag">连续上榜12个月</span><span class="tag">中国文学</span></div>
  </div>
</li>
<li class="media clearfix">
  <h2 class="clearfix"><a href="https://book.douban.com/subject/1002/">活着</a></h2>
  <p class="subject-abstract color-gray">余华 / 作家出版社 / 2012-8</p>
  <span class="font-small fleft">9.4</span>
  <span>(800000人评价)</span>
  <span class="tag">小说</span>
</li>
</ul>
</body></html>
"#;

    const TAG_FIXTURE: &str = r#"
<html><body>
<div class="grid-16-8 clearfix">
<li class="subject-item">
  <h2><a href="https://book.douban.com/subject/2001/" title="三体">三体 : 地球往事</a></h2>
  <div class="pub">刘慈欣 / 重庆出版社 / 2008-1 / 23.00元</div>
  <span class="rating_nums">9.3</span>
  <span class="pl">(500000人评价)</span>
</li>
<li class="subject-item">
  <h2><a href="https://book.douban.com/subject/2002/">活着</a></h2>
  <div class="pub">余华 / 作家出版社</div>
  <span class="rating_nums">9.4</span>
  <span class="pl">(100人评价)</span>
</li>
</div>
</body></html>
"#;

    #[test]
    fn chart_and_tag_fixtures_parse_through_core_and_merge() {
        let mut pool = parse_douban_chart(CHART_FIXTURE, "全部");
        assert_eq!(pool.len(), 2);
        assert_eq!(pool[0].title, "三体");
        assert_eq!(pool[0].rating, 9.3);
        assert_eq!(pool[0].votes, 12345);
        assert_eq!(pool[0].streak, 12);
        assert_eq!(pool[0].tags, vec!["科幻", "中国文学"]);
        assert_eq!(pool[0].sections, vec!["全部"]);
        assert_eq!(pool[0].source, "douban");

        let tags = parse_douban_tag(TAG_FIXTURE, "小说");
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].title, "三体");
        assert_eq!(tags[0].rating, 9.3);
        assert_eq!(tags[0].votes, 500000);
        assert_eq!(tags[0].tags, vec!["小说"]);
        assert_eq!(tags[0].sections, vec!["标签·小说"]);

        pool.extend(tags);
        let merged = merge_douban_pool(pool);
        assert_eq!(merged.len(), 2, "三体在两个来源里应合并为一条");
        let santi = merged.iter().find(|i| i.title == "三体").unwrap();
        assert_eq!(santi.votes, 500000);
        assert_eq!(santi.rating, 9.3);
        assert_eq!(santi.tags, vec!["科幻", "中国文学", "小说"]);
        assert_eq!(santi.sections, vec!["全部", "标签·小说"]);
        assert_eq!(santi.streak, 12);
        assert!(santi.abstract_.contains("刘慈欣"));
    }

    #[test]
    fn merge_keeps_longer_abstract_and_max_values() {
        let base = DoubanItem {
            title: "三体".into(),
            rating: 9.0,
            votes: 100,
            streak: 2,
            abstract_: "短".into(),
            tags: vec!["科幻".into()],
            sections: vec!["全部".into()],
            source: "douban".into(),
            ..Default::default()
        };
        let other = DoubanItem {
            title: "三体（全集）".into(),
            rating: 9.5,
            votes: 300,
            streak: 5,
            abstract_: "更长的出版信息".into(),
            tags: vec!["科幻".into(), "小说".into()],
            sections: vec!["标签·小说".into()],
            source: "douban".into(),
            ..Default::default()
        };
        let merged = merge_douban_pool(vec![base, other]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].rating, 9.5);
        assert_eq!(merged[0].votes, 300);
        assert_eq!(merged[0].streak, 5);
        assert_eq!(merged[0].abstract_, "更长的出版信息");
        assert_eq!(merged[0].tags, vec!["科幻", "小说"]);
    }

    #[test]
    fn collect_skips_failed_pages_and_keeps_fetched_items() {
        let mut calls = 0;
        let pool = collect_pool(DOUBAN_SECTIONS, DOUBAN_TAGS, |url| {
            calls += 1;
            if url.ends_with("/chart") {
                Ok(CHART_FIXTURE.to_string())
            } else if url.contains("/tag/") {
                Err("模拟标签页超时".to_string())
            } else {
                Err("模拟榜单页失败".to_string())
            }
        })
        .unwrap();
        assert_eq!(calls, DOUBAN_SECTIONS.len() + DOUBAN_TAGS.len());
        assert_eq!(pool.len(), 2);
        assert_eq!(pool[0].title, "三体");
    }

    #[test]
    fn collect_returns_err_only_when_every_page_fails() {
        let err = collect_pool(DOUBAN_SECTIONS, DOUBAN_TAGS, |_| {
            Err("HTTP 403".to_string())
        })
        .unwrap_err();
        assert!(err.contains("豆瓣抓取失败"), "err={err}");
        assert!(err.contains("HTTP 403"));

        // 全部页面请求成功但解析不到条目：返回空列表而不是报错。
        let empty = collect_pool(DOUBAN_SECTIONS, DOUBAN_TAGS, |_| Ok("<html></html>".to_string()))
            .unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn constants_match_python() {
        assert_eq!(DOUBAN_SECTIONS.len(), 5);
        assert_eq!(DOUBAN_SECTIONS[0].1, "https://book.douban.com/chart");
        assert_eq!(DOUBAN_TAGS, &["心理学", "历史", "中国史", "小说", "推理", "文学"]);
        assert_eq!(tag_url("推理"), "https://book.douban.com/tag/%E6%8E%A8%E7%90%86");
    }

    // ------------------------------------------------------------ 联想接口

    struct MockServer {
        base: String,
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl MockServer {
        fn start<F>(handler: F) -> Self
        where
            F: Fn(tiny_http::Request) + Send + Sync + 'static,
        {
            let server = tiny_http::Server::http("127.0.0.1:0").expect("启动 mock 服务失败");
            let base = match server.server_addr() {
                tiny_http::ListenAddr::IP(addr) => format!("http://{addr}"),
                _ => panic!("unexpected listen addr"),
            };
            let stop = Arc::new(AtomicBool::new(false));
            let stop_thread = stop.clone();
            let handle = std::thread::spawn(move || {
                while !stop_thread.load(Ordering::SeqCst) {
                    match server.recv_timeout(Duration::from_millis(30)) {
                        Ok(Some(request)) => handler(request),
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
            });
            Self {
                base,
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn respond_json(req: tiny_http::Request, body: &str) {
        let header = tiny_http::Header::from_bytes(
            &b"Content-Type"[..],
            &b"application/json; charset=utf-8"[..],
        )
        .unwrap();
        let resp = tiny_http::Response::from_string(body.to_string())
            .with_status_code(200)
            .with_header(header);
        let _ = req.respond(resp);
    }

    #[test]
    fn suggest_url_parses_first_subject_and_sends_referer() {
        let seen: Arc<std::sync::Mutex<Vec<(String, String)>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = seen.clone();
        let server = MockServer::start(move |req| {
            let url = req.url().to_string();
            let referer = req
                .headers()
                .iter()
                .find(|h| h.field.equiv("Referer"))
                .map(|h| h.value.as_str().to_string())
                .unwrap_or_default();
            captured.lock().unwrap().push((url, referer));
            respond_json(
                req,
                r#"[{"title":"三体","url":"https://book.douban.com/subject/2567698/","type":"b","id":"2567698"}]"#,
            );
        });
        let got = suggest_url_at(&server.base, "三体").unwrap();
        assert_eq!(
            got.as_deref(),
            Some("https://book.douban.com/subject/2567698/")
        );
        let logs = seen.lock().unwrap();
        assert_eq!(logs.len(), 1);
        assert!(
            logs[0].0.starts_with("/j/subject_suggest?q="),
            "{}",
            logs[0].0
        );
        assert_eq!(logs[0].1, "https://book.douban.com/");
    }

    #[test]
    fn suggest_book_picks_the_author_matched_entry() {
        let hits = parse_suggest_items(
            r#"[
              {"title":"活着","url":"https://book.douban.com/subject/1/","author_name":"张三","pic":"https://img3.doubanio.com/a.jpg"},
              {"title":"活着","url":"https://book.douban.com/subject/2/","author_name":"余华","pic":"https://img3.doubanio.com/b.jpg"}
            ]"#,
        );
        assert_eq!(hits.len(), 2);
        let hit = pick_suggest_hit(&hits, "余华 著").unwrap();
        assert_eq!(hit.url, "https://book.douban.com/subject/2/");
        assert_eq!(hit.cover, "https://img3.doubanio.com/b.jpg");
        // 作者对不上：不张冠李戴。
        assert!(pick_suggest_hit(&hits, "李四").is_none());
        // 没给作者：取第一条。
        assert_eq!(pick_suggest_hit(&hits, "").unwrap().url, "https://book.douban.com/subject/1/");
        // 只有一条且没写作者：接受。
        let authorless = parse_suggest_items(
            r#"[{"title":"活着","url":"https://book.douban.com/subject/3/","pic":"https://img3.doubanio.com/c.jpg"}]"#,
        );
        assert_eq!(pick_suggest_hit(&authorless, "余华").unwrap().url, "https://book.douban.com/subject/3/");
    }

    #[test]
    fn suggest_url_returns_none_when_no_subject() {
        let server = MockServer::start(|req| respond_json(req, "[]"));
        assert_eq!(suggest_url_at(&server.base, "没有结果").unwrap(), None);
        // 空白书名直接返回 None，不发请求。
        assert_eq!(suggest_url_at(&server.base, "   ").unwrap(), None);
    }

    #[test]
    fn suggest_url_reports_http_error() {
        let server = MockServer::start(|req| {
            let resp = tiny_http::Response::from_string("blocked").with_status_code(403);
            let _ = req.respond(resp);
        });
        let err = suggest_url_at(&server.base, "三体").unwrap_err();
        assert!(
            matches!(err, crate::zlib::NetError::HttpStatus { status: 403, .. }),
            "{err:?}"
        );
    }

    // ---------------------------------------------------------- v3.10 AC7
    // 同名不同作者：《茶馆》老舍 1036613（9.2）vs 王笛 37393903（7.7），
    // 按作者匹配时不能张冠李戴；两条的缓存键也必须不同。

    /// 豆瓣联想接口对《茶馆》的真实返回（3 条：老舍两版 + 王笛一版）。
    const SUGGEST_PAIR: &str =
        include_str!("../tests/fixtures/suggest_pair.json");

    #[test]
    fn suggest_pair_same_title_different_author_do_not_mix() {
        let hits = parse_suggest_items(SUGGEST_PAIR);
        assert_eq!(hits.len(), 3, "《茶馆》联想接口给了 3 条");
        // id / 作者与真实页面一致。
        assert_eq!(hits[0].url, "https://book.douban.com/subject/1036613/");
        assert_eq!(hits[0].author, "老舍");
        assert_eq!(hits[1].url, "https://book.douban.com/subject/4275058/");
        assert_eq!(hits[2].url, "https://book.douban.com/subject/37393903/");
        assert_eq!(hits[2].author, "王笛");

        // 按作者挑：老舍命中 1036613（不是 4275058，更不是王笛那本）。
        let laoshe = pick_suggest_hit(&hits, "老舍").unwrap();
        assert_eq!(
            laoshe.url,
            "https://book.douban.com/subject/1036613/",
            "老舍的《茶馆》应是 1036613"
        );
        let wangdi = pick_suggest_hit(&hits, "王笛").unwrap();
        assert_eq!(
            wangdi.url,
            "https://book.douban.com/subject/37393903/",
            "王笛的《茶馆》应是 37393903"
        );
        // 作者对不上：不张冠李戴。
        assert!(
            pick_suggest_hit(&hits, "余华").is_none(),
            "作者对不上时应返回 None"
        );
        // 没给作者：取第一条（不猜）。
        assert_eq!(
            pick_suggest_hit(&hits, "").unwrap().url,
            "https://book.douban.com/subject/1036613/"
        );
        // 「著」这类后缀不影响作者匹配。
        assert_eq!(
            pick_suggest_hit(&hits, "老舍 著")
                .unwrap()
                .url,
            "https://book.douban.com/subject/1036613/"
        );
    }

    #[test]
    fn suggest_pair_douban_pages_have_different_ratings() {
        // 两本《茶馆》的豆瓣条目页：评分 / 作者不同，说明确实是两本不同的书，
        // 匹配时按作者区分后拿到的评分也不会串。
        let laoshe = crate::book_detail::parse_douban_subject(
            include_str!("../tests/fixtures/douban_chaguan_1036613.html"),
        );
        let wangdi = crate::book_detail::parse_douban_subject(
            include_str!("../tests/fixtures/douban_chaguan_37393903.html"),
        );
        assert_eq!(laoshe["title"], "茶馆");
        assert_eq!(wangdi["title"], "茶馆");
        assert_eq!(laoshe["rating"], 9.2, "老舍《茶馆》评分");
        assert_eq!(wangdi["rating"], 7.7, "王笛《茶馆》评分");
        assert_ne!(
            laoshe["rating"], wangdi["rating"],
            "同名不同作者的评分必须不同"
        );
    }

    #[test]
    fn suggest_pair_cache_keys_differ_by_author() {
        // 缓存键 = core_key(title) + '|' + core_key(author)：同名不同作者必须不同键，
        // 否则《茶馆》老舍的简介会串到王笛那本上。
        use dailybooks_core::taxonomy::core_key;
        let key_of = |title: &str, author: &str| {
            let base = core_key(title);
            let a = core_key(author);
            if base.is_empty() {
                String::new()
            } else if a.is_empty() {
                base
            } else {
                format!("{base}|{a}")
            }
        };
        let laoshe = key_of("茶馆", "老舍");
        let wangdi = key_of("茶馆", "王笛");
        assert_eq!(laoshe, "茶馆|老舍");
        assert_eq!(wangdi, "茶馆|王笛");
        assert_ne!(laoshe, wangdi, "同名不同作者的缓存键必须不同");
    }
}

//! 书籍详情：豆瓣条目页（简介 / 出版信息 / 评分）+ 当当搜索（价格）。
//!
//! 都是「尽力而为」：任一来源失败不影响其它来源，返回的 JSON 里对应字段为空/缺失。

use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;

use crate::http;

/// `summary` 最长字符数；`reviews` 最多条数。
const SUMMARY_MAX_CHARS: usize = 1500;
const MAX_REVIEWS: usize = 3;

static TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<span[^>]*property="v:itemreviewed"[^>]*>(.*?)</span>"#).unwrap()
});
static RATING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)property="v:average"[^>]*>\s*([\d.]+)"#).unwrap());
// 「N 人评价」：真实页面数字与「人评价」之间常隔一个 `</span>`
// （`<span property="v:votes">123456</span>人评价`），这里允许中间夹标签/空白。
static VOTES_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)(\d+)(?:<[^>]*>|\s)*人评价"#).unwrap());
static INTRO_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<div class="intro">\s*(.*?)\s*</div>"#).unwrap());
static INFO_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<div id="info"[^>]*>(.*?)</div>\s*<div"#).unwrap());
static TAGS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<a href="/tag/[^"]*"[^>]*>([^<]+)</a>"#).unwrap());
static DD_PRICE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)class="search_now_price"[^>]*>(?:&yen;|¥)\s*([\d.]+)"#).unwrap()
});
static DD_LINK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<p class="name"[^>]*>\s*<a[^>]*href="([^"]+)"[^>]*title="([^"]*)""#).unwrap()
});
static TAG_STRIP_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<[^>]+>").unwrap());
// 「热门短评」：一条 <li class="comment-item">…</li>（含有用数 / 作者 / 星级 / 时间 / 正文）。
static REVIEW_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<li[^>]*class="comment-item"[^>]*>(.*?)</li>"#).unwrap());
static REVIEW_VOTES_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)class="vote-count">\s*(\d+)"#).unwrap());
static REVIEW_AUTHOR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)class="comment-info">.*?<a[^>]*href="[^"]*"[^>]*>([^<]+)</a>"#).unwrap()
});
static REVIEW_STARS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)class="user-stars allstar(\d+) rating""#).unwrap());
static REVIEW_TIME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<a[^>]*class="comment-time"[^>]*href="([^"]*)"[^>]*>([^<]*)<"#).unwrap()
});
static REVIEW_TEXT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<span class="short">(.*?)</span>"#).unwrap());
static REVIEW_DATE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d{4}-\d{2}-\d{2})").unwrap());

/// 星级：豆瓣用 `allstar{N}0` 表示 N 星（allstar10=1 … allstar50=5），
/// 也兼容个别页面上直接写一位数的情况。解析不到返回 0。
fn stars_to_rating(allstar: &str) -> i64 {
    match allstar.parse::<i64>() {
        Ok(n) if (10..=50).contains(&n) => n / 10,
        Ok(n) if (1..=5).contains(&n) => n,
        _ => 0,
    }
}

/// 豆瓣「热门短评」，最多取 `max` 条；页面上没有短评时返回空数组。
fn parse_reviews(html: &str, max: usize) -> Vec<Value> {
    REVIEW_RE
        .captures_iter(html)
        .take(max)
        .map(|c| {
            let item = &c[1];
            let votes = REVIEW_VOTES_RE
                .captures(item)
                .and_then(|m| m[1].parse::<i64>().ok())
                .unwrap_or(0);
            let author = REVIEW_AUTHOR_RE
                .captures(item)
                .map(|m| strip_tags(&m[1]))
                .unwrap_or_default();
            let rating = REVIEW_STARS_RE
                .captures(item)
                .map(|m| stars_to_rating(&m[1]))
                .unwrap_or(0);
            let (url, date) = match REVIEW_TIME_RE.captures(item) {
                Some(m) => {
                    let rel = m[1].trim_start_matches('/');
                    let url = if rel.is_empty() {
                        String::new()
                    } else {
                        format!("https://book.douban.com/{rel}")
                    };
                    let date = REVIEW_DATE_RE
                        .captures(&m[2])
                        .map(|d| d[1].to_string())
                        .unwrap_or_default();
                    (url, date)
                }
                None => (String::new(), String::new()),
            };
            let text = REVIEW_TEXT_RE
                .captures(item)
                .map(|m| strip_tags(&m[1]))
                .unwrap_or_default();
            json!({
                "author": author,
                "rating": rating,
                "votes": votes,
                "date": date,
                "url": url,
                "text": text,
            })
        })
        .collect()
}

fn strip_tags(s: &str) -> String {
    let text = TAG_STRIP_RE.replace_all(s, "");
    let text = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 简介：页面上可能有多个 `<div class="intro">`（第一个常是空的或被折叠的版本），
/// 取有内容且最长的那一段（v3.8 AC5）。
fn extract_intro(html: &str) -> String {
    INTRO_RE
        .captures_iter(html)
        .map(|c| strip_tags(&c[1]))
        .filter(|t| !t.is_empty())
        .max_by_key(|t| t.chars().count())
        .unwrap_or_default()
}

/// 从「标签: 值」的信息块里取一个字段。
fn info_field(info: &str, label: &str) -> String {
    let pat = format!(r#"(?is){label}[:：]?\s*</span>\s*(?:<[^>]+>\s*)*([^<]+)"#);
    Regex::new(&pat)
        .ok()
        .and_then(|re| re.captures(info))
        .map(|c| strip_tags(&c[1]))
        .unwrap_or_default()
}

/// 解析豆瓣条目页 HTML。
pub fn parse_douban_subject(html: &str) -> Value {
    let title = TITLE_RE
        .captures(html)
        .map(|c| strip_tags(&c[1]))
        .unwrap_or_default();
    let rating = RATING_RE
        .captures(html)
        .and_then(|c| c[1].parse::<f64>().ok());
    let votes = VOTES_RE
        .captures(html)
        .and_then(|c| c[1].parse::<i64>().ok())
        .unwrap_or(0);
    let intro = extract_intro(html);
    let info = INFO_RE
        .captures(html)
        .map(|c| c[1].to_string())
        .unwrap_or_default();
    let tags: Vec<String> = TAGS_RE
        .captures_iter(html)
        .map(|c| strip_tags(&c[1]))
        .filter(|t| !t.is_empty())
        .collect();
    // 完整简介：按字符边界截到 1500 字（不切断多字节字符）。
    let summary: String = intro.chars().take(SUMMARY_MAX_CHARS).collect();
    json!({
        "title": title,
        "rating": rating,
        "votes": votes,
        "intro": intro,
        "summary": summary,
        "publisher": info_field(&info, "出版社"),
        "pubdate": info_field(&info, "出版年"),
        "pages": info_field(&info, "页数"),
        "isbn": info_field(&info, "ISBN"),
        "price": info_field(&info, "定价"),
        "tags": tags,
        "reviews": parse_reviews(html, MAX_REVIEWS),
    })
}

/// 解析当当搜索结果页，取第一本书的价格与链接。
pub fn parse_dangdang(html: &str) -> Value {
    let price = DD_PRICE_RE
        .captures(html)
        .map(|c| format!("¥{}", &c[1]))
        .unwrap_or_default();
    let (url, title) = DD_LINK_RE
        .captures(html)
        .map(|c| (c[1].to_string(), strip_tags(&c[2])))
        .unwrap_or_default();
    json!({ "price": price, "url": url, "title": title })
}

/// 抓豆瓣条目页（`url` 需为 book.douban.com/subject/...）。
pub fn fetch_douban(url: &str, timeout_secs: f64) -> Value {
    match http::get_text(url, timeout_secs) {
        Ok(html) => parse_douban_subject(&html),
        Err(e) => json!({ "error": e }),
    }
}

/// 抓当当搜索页，取第一本书的价格。
pub fn fetch_dangdang(title: &str, timeout_secs: f64) -> Value {
    let url = format!(
        "https://search.dangdang.com/?key={}",
        urlencoding::encode(title.trim())
    );
    match http::get_text(&url, timeout_secs) {
        Ok(html) => parse_dangdang(&html),
        Err(e) => json!({ "error": e }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 豆瓣《三体》条目页真实片段（含 3 条热门短评）。
    const DOUBAN_FIXTURE: &str = include_str!("../tests/fixtures/douban_subject_2567698.html");
    const DOUBAN_VOTES_FIXTURE: &str =
        include_str!("../tests/fixtures/douban_subject_with_votes.html");

    #[test]
    fn parses_douban_votes() {
        // v3.4 AC6：`(\\d+)人评价` → votes；没有标记时为 0。
        let v = parse_douban_subject(DOUBAN_VOTES_FIXTURE);
        assert_eq!(v["votes"], 123456);
        assert_eq!(v["rating"], 8.9);
        let v2 = parse_douban_subject(r#"<span property="v:itemreviewed">无人数</span>"#);
        assert_eq!(v2["votes"], 0);
    }

    #[test]
    fn intro_picks_the_longest_non_empty_block() {
        let html = r#"
        <div class="intro"> </div>
        <div class="intro"><p>短的简介。</p></div>
        <div class="intro"><p>这是完整的简介，内容比前一段更长一些。</p></div>
        "#;
        let v = parse_douban_subject(html);
        assert_eq!(v["intro"], "这是完整的简介，内容比前一段更长一些。");
        assert_eq!(v["summary"], "这是完整的简介，内容比前一段更长一些。");
    }

    #[test]
    fn parses_douban_subject() {
        let html = r#"
        <span property="v:itemreviewed">三体</span>
        <strong class="ll rating_num" property="v:average"> 8.9 </strong>
        <div id="info">
          <span>作者</span>: <a href="/author/1">刘慈欣</a><br/>
          <span class="pl">出版社:</span> 重庆出版社<br/>
          <span class="pl">出版年:</span> 2008-1<br/>
          <span class="pl">页数:</span> 302<br/>
          <span class="pl">定价:</span> 23.00元<br/>
          <span class="pl">ISBN:</span> 9787536692930<br/>
        </div>
        <div>
        <div class="intro">
          <p>文化大革命如火如荼进行的同时，军方探寻外星文明的绝秘计划“红岸工程”取得了突破性进展。</p>
        </div>
        <a href="/tag/科幻">科幻</a>
        "#;
        let v = parse_douban_subject(html);
        assert_eq!(v["title"], "三体");
        assert_eq!(v["rating"], 8.9);
        assert_eq!(v["publisher"], "重庆出版社");
        assert_eq!(v["pubdate"], "2008-1");
        assert_eq!(v["pages"], "302");
        assert_eq!(v["isbn"], "9787536692930");
        assert!(v["intro"].as_str().unwrap().contains("红岸工程"));
        assert_eq!(v["tags"][0], "科幻");
        // 没有短评块 → 空数组，不 panic
        assert!(v["reviews"].as_array().unwrap().is_empty());
        assert!(!v["summary"].as_str().unwrap().is_empty());
    }

    #[test]
    fn parses_douban_summary() {
        let v = parse_douban_subject(DOUBAN_FIXTURE);
        let summary = v["summary"].as_str().unwrap();
        assert!(!summary.is_empty());
        assert!(summary.chars().count() <= SUMMARY_MAX_CHARS);
        assert_eq!(summary, v["intro"].as_str().unwrap());
        assert!(summary.contains("红岸工程"));
    }

    #[test]
    fn parses_douban_reviews() {
        let v = parse_douban_subject(DOUBAN_FIXTURE);
        let reviews = v["reviews"].as_array().unwrap();
        assert_eq!(reviews.len(), 3);

        let first = &reviews[0];
        assert_eq!(first["author"], "姨妈的鸭");
        assert_eq!(first["rating"], 3);
        assert_eq!(first["votes"], 1269);
        assert_eq!(first["date"], "2014-12-01");
        assert_eq!(
            first["url"],
            "https://book.douban.com/comment/868014468/?_spm_id=Mjc0MDUzMjc"
        );
        assert_eq!(
            first["text"],
            "我看之前接收到了很多关于【神作】【中国第一科幻作品】之类的信息，所以可能让我怀抱的希望太大。这个作品的部分主干的逻辑我是很同意的，但是抛弃掉这些主干逻辑和科幻的外表以后，主要人物和描写手法，都有点像【一点点】非常大流的玄幻文。ps男性科幻作者假如能放弃描写女性，放弃描写科幻爱情的话，那才是中国科幻的春天。"
        );

        // 第 2、3 条与真实页面一致
        assert_eq!(reviews[1]["author"], "赫尔西");
        assert_eq!(reviews[1]["rating"], 4);
        assert_eq!(reviews[1]["votes"], 760);
        assert_eq!(reviews[1]["date"], "2014-12-21");
        assert_eq!(reviews[2]["author"], "同温层轰炸机");
        assert_eq!(reviews[2]["rating"], 4);
        assert_eq!(reviews[2]["votes"], 606);
        assert_eq!(reviews[2]["date"], "2013-04-08");
    }

    #[test]
    fn reviews_empty_when_no_comments() {
        let html = r#"<div id="info"><span class="pl">出版社:</span> 重庆出版社</div>
        <div>
        <div class="intro"><p>没有任何热门短评的页面。</p></div>"#;
        let v = parse_douban_subject(html);
        assert!(v["reviews"].as_array().unwrap().is_empty());
        assert!(!v["summary"].as_str().unwrap().is_empty());
    }

    #[test]
    fn reviews_tolerate_missing_parts() {
        // 缺有用数 / 缺星级 / 缺时间 → 对应字段取 0 或空串
        let html = r#"<li class="comment-item"><div class="comment"><h3>
        <span class="comment-info"><a href="https://www.douban.com/people/x/">某人</a></span>
        </h3><p class="comment-content"><span class="short">一句话。</span></p></div></li>"#;
        let v = parse_douban_subject(html);
        let r = v["reviews"].as_array().unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0]["author"], "某人");
        assert_eq!(r[0]["rating"], 0);
        assert_eq!(r[0]["votes"], 0);
        assert_eq!(r[0]["date"], "");
        assert_eq!(r[0]["url"], "");
        assert_eq!(r[0]["text"], "一句话。");
    }

    #[test]
    fn parses_dangdang_first_price() {
        let html = r#"
        <p class="name"><a href="http://product.dangdang.com/123.html" title="三体" >三体</a></p>
        <span class="search_now_price">&yen;23.00</span>
        <p class="name"><a href="http://product.dangdang.com/456.html" title="三体2" >三体2</a></p>
        <span class="search_now_price">&yen;43.10</span>
        "#;
        let v = parse_dangdang(html);
        assert_eq!(v["price"], "¥23.00");
        assert_eq!(v["url"], "http://product.dangdang.com/123.html");
        assert_eq!(v["title"], "三体");
    }
}

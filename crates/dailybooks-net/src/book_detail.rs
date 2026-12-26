//! 书籍详情：豆瓣条目页（简介 / 出版信息 / 评分）+ 当当搜索（价格）。
//!
//! 都是「尽力而为」：任一来源失败不影响其它来源，返回的 JSON 里对应字段为空/缺失。

use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;

use crate::http;

static TITLE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<span[^>]*property="v:itemreviewed"[^>]*>(.*?)</span>"#).unwrap());
static RATING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)property="v:average"[^>]*>\s*([\d.]+)"#).unwrap());
static INTRO_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<div class="intro">\s*(.*?)\s*</div>"#).unwrap());
static INFO_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<div id="info"[^>]*>(.*?)</div>\s*<div"#).unwrap());
static TAGS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<a href="/tag/[^"]*"[^>]*>([^<]+)</a>"#).unwrap());
static DD_PRICE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)class="search_now_price"[^>]*>(?:&yen;|¥)\s*([\d.]+)"#).unwrap());
static DD_LINK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<p class="name"[^>]*>\s*<a[^>]*href="([^"]+)"[^>]*title="([^"]*)""#).unwrap()
});
static TAG_STRIP_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<[^>]+>").unwrap());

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

/// 从「标签: 值」的信息块里取一个字段。
fn info_field(info: &str, label: &str) -> String {
    let pat = format!(
        r#"(?is){label}[:：]?\s*</span>\s*(?:<[^>]+>\s*)*([^<]+)"#
    );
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
    let intro = INTRO_RE
        .captures(html)
        .map(|c| strip_tags(&c[1]))
        .unwrap_or_default();
    let info = INFO_RE
        .captures(html)
        .map(|c| c[1].to_string())
        .unwrap_or_default();
    let tags: Vec<String> = TAGS_RE
        .captures_iter(html)
        .map(|c| strip_tags(&c[1]))
        .filter(|t| !t.is_empty())
        .collect();
    json!({
        "title": title,
        "rating": rating,
        "intro": intro,
        "publisher": info_field(&info, "出版社"),
        "pubdate": info_field(&info, "出版年"),
        "pages": info_field(&info, "页数"),
        "isbn": info_field(&info, "ISBN"),
        "price": info_field(&info, "定价"),
        "tags": tags,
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

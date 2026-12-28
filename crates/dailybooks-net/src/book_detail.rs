//! 书籍详情：豆瓣条目页（简介 / 出版信息 / 评分）+ 当当搜索（价格）。
//!
//! 都是「尽力而为」：任一来源失败不影响其它来源，返回的 JSON 里对应字段为空/缺失。

use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;

use crate::http;

/// `summary` 最长字符数；`reviews` 最多条数。
const SUMMARY_MAX_CHARS: usize = 1500;
// 豆瓣条目页的「热门短评」一屏最多 6 条；只取 3 条会让 4 条短评的书少一条（v3.10 AC3）。
const MAX_REVIEWS: usize = 6;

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


// ================================================================== v3.10 AC2
// Z-Library 兜底：书页简介（`#bookDescriptionBox`，id 不是 class，且有的书没有）
// + 评论接口（`/papi/comments/book/{id}`）+ 在线试读链接（`reader-link`，
// `href` 可能没有引号，取不到就返回空串，不编造）。

/// 书页上的简介块。真实标记是 `div id="bookDescriptionBox"`（**id** 选择器）。
static ZLIB_DESC_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<div\b[^>]*\bid="bookDescriptionBox"[^>]*>(.*?)</div>"#).unwrap()
});

/// ld+json 里的 `description`（书页上 `bookDescriptionBox` 缺失时的兜底）。
static ZLIB_LDJSON_DESC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)"description"\s*:\s*"([^"]*)""#).unwrap());

/// 在线试读链接：`<a class="... reader-link ..." href=<url> data-book_id="...">`。
///
/// 注意：真实页面上 `href` **没有引号**（`href=https://reader.z-lib.by/...`），
/// `href="([^"]+)"` 会直接匹配失败；这里两种写法都认，并在 ` data-` 处截断。
static ZLIB_READER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r###"(?is)<a\b[^>]*\bclass="[^"]*\breader-link\b[^"]*"[^>]*\bhref="?(https?://[^"\x27>]+)"?\s*(?:data-|/?>)"###,
    )
    .unwrap()
});

/// 书页上的 `data-book_id`（搜索结果页没有这个属性）。
static ZLIB_BOOK_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)data-book_id="(\d+)""#).unwrap());

/// Z-Library 评论最多取几条（接口返回全量，前端只展示前 20）。
pub const ZLIB_MAX_COMMENTS: usize = 20;

/// 从 Z-Library 书页 HTML 取简介；该 `div` 缺失时返回空串（不编造）。
///
/// 优先 `#bookDescriptionBox`，缺失时用 ld+json 的 `description` 兜底。
pub fn parse_zlib_description(html: &str) -> String {
    if let Some(c) = ZLIB_DESC_RE.captures(html) {
        let text = strip_tags(&c[1]);
        if !text.is_empty() {
            return text;
        }
    }
    let from_ldjson = ZLIB_LDJSON_DESC_RE
        .captures(html)
        .map(|c| c[1].replace("\\u003C", "<").replace("\\u003E", ">"))
        .unwrap_or_default();
    let from_ldjson = from_ldjson.replace("\\/", "/");
    from_ldjson.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 从书页 HTML 取在线试读链接（7 天有效的签名 URL，每次现取）。
///
/// 取不到（没有 `reader-link`、或 `href` 被截断后为空）时返回空串。
pub fn parse_zlib_reader_url(html: &str) -> String {
    let mut raw = match ZLIB_READER_RE.captures(html) {
        Some(c) => c[1].to_string(),
        None => String::new(),
    };
    // 双保险：任何情况下都不允许把 ` data-*` 粘进来。
    for marker in [" data-", " ", "\n", "\r", "\t", "\"", "'", ">"] {
        if let Some(i) = raw.find(marker) {
            raw.truncate(i);
            break;
        }
    }
    raw.trim().to_string()
}

/// 从书页 HTML 取 `data-book_id`。
pub fn parse_zlib_book_id(html: &str) -> String {
    ZLIB_BOOK_ID_RE
        .captures(html)
        .map(|c| c[1].to_string())
        .unwrap_or_default()
}

/// 解析评论接口返回的 JSON（`/papi/comments/book/{id}`）。
///
/// 结构：`{"success":1,"comments":[{id,parent_id,text,date,user:{name,...}}]}`。
/// 跳过 `parent_id` 非空的回复（避免评论区串进二级回复），最多取前
/// [`ZLIB_MAX_COMMENTS`] 条，字段收敛成 `{user, date, text}`。
pub fn parse_zlib_comments(value: &Value) -> Vec<Value> {
    let Some(list) = value.get("comments").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Vec<Value> = Vec::new();
    for item in list.iter().take(ZLIB_MAX_COMMENTS) {
        // 二级回复（`parent_id` 非空）不展示。
        if item
            .get("parent_id")
            .is_some_and(|v| !v.is_null() && v != &json!(0))
        {
            continue;
        }
        let text = item
            .get("text")
            .and_then(Value::as_str)
            .map(|t| t.trim().to_string())
            .unwrap_or_default();
        if text.is_empty() {
            continue;
        }
        let user = item
            .pointer("/user/name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        // 接口给的是 `2024-11-23 05:13:08`，展示只要日期。
        let date = item
            .get("date")
            .and_then(Value::as_str)
            .and_then(|d| d.split_whitespace().next())
            .unwrap_or("");
        out.push(json!({
            "user": user,
            "date": date,
            "text": text,
        }));
    }
    out
}


// ------------------------------------------------------------------ v3.10 AC2 测试

#[cfg(test)]
mod tests_zlib {
    use super::*;

    /// 《地煞七十二变》真实豆瓣页：0 个 `intro` div、4 条 `comment-item`、无评分。
    const DOUBAN_DISHA: &str = include_str!("../tests/fixtures/douban_disha.html");
    /// 《茶馆》书页：有 `#bookDescriptionBox`。
    const ZL_CHAGUAN: &str = include_str!("../tests/fixtures/zl_chaguan.html");
    /// 《地煞七十二变》书页：**没有** `#bookDescriptionBox`。
    const ZL_DISHA: &str = include_str!("../tests/fixtures/zl_disha.html");
    const ZL_DISHA_COMMENTS: &str =
        include_str!("../tests/fixtures/zl_disha_comments.json");

    // ------------------------------------------------------------ AC3：豆瓣页短评

    #[test]
    fn douban_disha_page_yields_four_reviews() {
        // v3.10 AC3：《地煞七十二变》豆瓣页有 4 条 `comment-item`，
        // 解析器必须把它们带出来（以前 `parseDoubanHtml` 的返回值里没有 `reviews`）。
        let v = parse_douban_subject(DOUBAN_DISHA);
        let reviews = v["reviews"].as_array().unwrap();
        assert_eq!(reviews.len(), 4, "豆瓣页上的 4 条短评都要解析出来");
        // 首条带 5 星与作者名。
        assert_eq!(reviews[0]["author"], "战场原怜");
        assert_eq!(reviews[0]["rating"], 5);
        assert!(reviews[0]["text"].as_str().unwrap().contains("作者脑洞不小"));
        // 后三条没有星级 → 星级为 0，不能编造成 5 星。
        assert_eq!(reviews[1]["author"], "炳");
        assert_eq!(reviews[1]["rating"], 0);
        assert_eq!(reviews[2]["author"], "白学家");
        assert_eq!(reviews[2]["rating"], 0);
        assert_eq!(reviews[3]["author"], "栗子有毒");
        assert_eq!(reviews[3]["rating"], 0);
        // 这本书确实没有简介，也没有评分。
        assert_eq!(v["intro"].as_str().unwrap(), "");
        assert_eq!(v["rating"], Value::Null);
    }

    // ------------------------------------------------------------ AC2：Z-Library 简介

    #[test]
    fn zlib_description_from_book_page() {
        let text = parse_zlib_description(ZL_CHAGUAN);
        assert!(
            !text.is_empty(),
            "《茶馆》书页有 `#bookDescriptionBox`，简介不能为空"
        );
        assert!(text.contains("三幕话剧"), "actual: {text:?}");
    }

    #[test]
    fn zlib_description_missing_box_is_empty() {
        // 《地煞七十二变》书页没有这个 div，ld+json 的 description 也是空的
        // → 必须返回空串，不 panic、不编造。
        assert_eq!(parse_zlib_description(ZL_DISHA), "");
    }

    #[test]
    fn zlib_reader_url_handles_unquoted_href() {
        // 真实页面上 `href` 没有引号，后面紧跟着 ` data-book_id=`。
        let url = parse_zlib_reader_url(ZL_DISHA);
        assert!(
            url.starts_with("https://reader.z-lib.by/read/"),
            "actual: {url:?}"
        );
        assert!(
            !url.contains("data-book_id"),
            "取到的链接不能粘上 data-book_id：{url:?}"
        );
        // 带引号的写法同样要认。
        let quoted = parse_zlib_reader_url(
            r#"<a class="btn dlButton reader-link" href="https://reader.z-lib.by/read/x/book/y.html?sig=1" data-book_id="9">"#,
        );
        assert_eq!(quoted, "https://reader.z-lib.by/read/x/book/y.html?sig=1");
        // 没有 reader-link 时返回空串。
        assert_eq!(parse_zlib_reader_url("<html></html>"), "");
    }

    #[test]
    fn zlib_book_id_from_page() {
        assert_eq!(parse_zlib_book_id(ZL_DISHA), "28147214");
    }

    // ------------------------------------------------------------ AC2：评论

    #[test]
    fn zlib_comments_parsed_from_fixture() {
        let value: Value = serde_json::from_str(ZL_DISHA_COMMENTS).unwrap();
        let comments = parse_zlib_comments(&value);
        // 接口回了 5 条，其中第 4 条是二级回复（`parent_id` 非空），按设计跳过 → 4 条。
        assert_eq!(comments.len(), 4, "5 条里有 1 条是二级回复，跳过");
        assert_eq!(comments[0]["user"], "popopop525");
        assert_eq!(comments[0]["date"], "2024-11-23");
        assert_eq!(comments[0]["text"], "不错，是没有删减的");
    }

    #[test]
    fn zlib_comments_capped_at_twenty() {
        // 构造 25 条 → 只回前 20 条。
        let items: Vec<Value> = (0..25)
            .map(|i| {
                json!({
                    "id": i,
                    "parent_id": null,
                    "text": format!("评论{i}"),
                    "date": "2024-01-01 00:00:00",
                    "user": { "name": format!("用户{i}") },
                })
            })
            .collect();
        let value = json!({ "success": 1, "comments": items });
        let comments = parse_zlib_comments(&value);
        assert_eq!(comments.len(), ZLIB_MAX_COMMENTS);
        assert_eq!(comments[0]["user"], "用户0");
        assert_eq!(comments.last().unwrap()["user"], "用户19");
    }

    #[test]
    fn zlib_comments_skip_replies_and_empty() {
        let value = json!({
            "success": 1,
            "comments": [
                { "id": 1, "parent_id": 99, "text": "二级回复",
                  "user": { "name": "某人" } },
                { "id": 2, "parent_id": null, "text": "  ",
                  "user": { "name": "空评论" } },
                { "id": 3, "parent_id": null, "text": "  真正的内容  ",
                  "date": "2024-05-05 08:00:00",
                  "user": { "name": "读者" } },
            ],
        });
        let comments = parse_zlib_comments(&value);
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0]["text"], "真正的内容");
        assert_eq!(comments[0]["date"], "2024-05-05");
        assert_eq!(comments[0]["user"], "读者");
    }

    #[test]
    fn zlib_comments_tolerate_bad_payload() {
        assert!(parse_zlib_comments(&json!({"success": 1})).is_empty());
        assert!(parse_zlib_comments(&json!("oops")).is_empty());
        assert!(parse_zlib_comments(&Value::Null).is_empty());
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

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
}

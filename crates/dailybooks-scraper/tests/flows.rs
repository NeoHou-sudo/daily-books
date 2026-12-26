//! 离线端到端流程测试：用内置 fixture 页面 + MockFetcher 覆盖
//! 搜索、详情、目录、正文分页合并、GBK 编码、CSS/正则/JSON 规则、相对链接、净化与 JS 钩子。
//! 全部不访问外网。

use dailybooks_scraper::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

// ---------------------------------------------------------------------------
// MockFetcher
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum Body {
    Html(String),
    Raw {
        bytes: Vec<u8>,
        content_type: Option<String>,
    },
}

#[derive(Clone)]
struct MockPage {
    final_url: Option<String>,
    body: Body,
}

#[derive(Default)]
struct MockFetcher {
    pages: HashMap<String, MockPage>,
    calls: RefCell<Vec<(String, BTreeMap<String, String>)>>,
}

impl MockFetcher {
    fn new() -> Self {
        Self::default()
    }

    fn add(&mut self, url: &str, html: &str) -> &mut Self {
        self.pages.insert(
            url.to_string(),
            MockPage {
                final_url: None,
                body: Body::Html(html.to_string()),
            },
        );
        self
    }

    fn add_final(&mut self, url: &str, final_url: &str, html: &str) -> &mut Self {
        self.pages.insert(
            url.to_string(),
            MockPage {
                final_url: Some(final_url.to_string()),
                body: Body::Html(html.to_string()),
            },
        );
        self
    }

    fn add_raw(&mut self, url: &str, bytes: Vec<u8>, content_type: Option<&str>) -> &mut Self {
        self.pages.insert(
            url.to_string(),
            MockPage {
                final_url: None,
                body: Body::Raw {
                    bytes,
                    content_type: content_type.map(|s| s.to_string()),
                },
            },
        );
        self
    }

    fn call_urls(&self) -> Vec<String> {
        self.calls.borrow().iter().map(|(u, _)| u.clone()).collect()
    }
}

impl Fetcher for MockFetcher {
    fn fetch(
        &self,
        source: &BookSource,
        url: &str,
        _timeout: Duration,
    ) -> Result<FetchedPage, ScrapeError> {
        let Some(page) = self.pages.get(url) else {
            return Err(ScrapeError::Request(format!("fixture 缺失: {url}")));
        };
        self.calls
            .borrow_mut()
            .push((url.to_string(), source.headers.clone()));
        let final_url = page.final_url.clone().unwrap_or_else(|| url.to_string());
        let (html, charset) = match &page.body {
            Body::Html(h) => (h.clone(), "UTF-8".to_string()),
            Body::Raw {
                bytes,
                content_type,
            } => decode_html(bytes, Some(source.charset.as_str()), content_type.as_deref()),
        };
        Ok(FetchedPage {
            url: url.to_string(),
            final_url,
            status: 200,
            html,
            charset,
        })
    }
}

// ---------------------------------------------------------------------------
// Source / fixture 辅助
// ---------------------------------------------------------------------------

fn base_source_json() -> Value {
    json!({
        "id": "demo",
        "name": "示例书源",
        "group": "测试",
        "enabled": true,
        "base_url": "https://example.com/",
        "charset": "utf-8",
        "headers": {"User-Agent": "TestUA/1.0", "X-Token": "abc"},
        "search": {
            "url": "{{base}}/search?q={{key}}&page={{page}}",
            "method": "GET",
            "list": "css:.book-list li",
            "name": "css:h3 a@text",
            "author": "css:.author@text",
            "cover": "css:img@data-src",
            "intro": "css:.intro@text",
            "kind": "css:.tag@text",
            "last_chapter": "css:.latest@text",
            "book_url": "css:h3 a@href"
        },
        "book": {
            "name": "css:h1@text",
            "author": "css:.author@text",
            "cover": "css:.cover@src",
            "intro": "css:.intro@text",
            "kind": "css:.kind@text",
            "last_chapter": "css:.latest@text"
        },
        "toc": {
            "url": "{{base}}{{book_url}}",
            "list": "css:#list dd a, #list dt",
            "chapter_name": "css:@text",
            "chapter_url": "css:@href",
            "is_volume": "css:.volume@text"
        },
        "content": {
            "url": "{{base}}{{chapter_url}}",
            "content": "css:#content@html",
            "title": "css:h1@text",
            "next_url": "css:a.next@href",
            "replace_regex": ["广告.*?请收藏", "请记住本站域名"],
            "purify": true
        }
    })
}

fn make_source(v: Value) -> BookSource {
    validate_source(&v.to_string())
        .unwrap_or_else(|errors| panic!("fixture 书源未通过校验: {errors:#?}"))
}

const SEARCH_HTML: &str = r#"
<html><head><title>搜索</title></head><body>
<ul class="book-list">
  <li class="ad"><span>广告位</span></li>
  <li>
    <h3><a href="/book/1">斗破 &amp;  苍穹</a></h3>
    <img data-src="/img/1.jpg" src="/placeholder.gif">
    <span class="author"> 天蚕土豆 </span>
    <p class="intro"> 少年 逆袭 </p>
    <span class="tag">玄幻</span>
    <span class="latest">第100章 新章</span>
  </li>
  <li>
    <h3><a href="/book/2">诡秘之主</a></h3>
    <img data-src="//cdn.example.com/2.jpg">
    <span class="author">爱潜水的乌贼</span>
    <p class="intro">蒸汽朋克</p>
    <span class="tag">奇幻</span>
    <span class="latest">第10章</span>
  </li>
</ul>
</body></html>
"#;

const BOOK_HTML: &str = r#"
<html><head><title>斗破苍穹</title></head><body>
<div class="book">
  <img class="cover" src="../cover/1.jpg">
  <h1> 斗破苍穹 </h1>
  <span class="author">天蚕土豆</span>
  <span class="kind">玄幻</span>
  <span class="latest">第100章</span>
  <div class="intro">少年 逆袭 <b>传奇</b></div>
</div>
</body></html>
"#;

const BOOK_PAGE_WITH_TOC: &str = r#"
<html><body>
<dl id="list">
  <dt class="volume">第一卷 少年</dt>
  <dd><a href="/read/1">第一章 开篇</a></dd>
  <dd><a href="read/2">第二章 风起</a></dd>
</dl>
</body></html>
"#;

const CONTENT_PAGE_1: &str = r#"
<html><head><title>第一章 开篇 - 示例站</title></head><body>
<h1>第一章 开篇</h1>
<div id="content">
  <p>正文第一段。</p>
  <p>正文广告请收藏第二段<br/>换行内容。</p>
  <p>请记住本站域名</p>
  <script>alert('x')</script>
  <style>.ad{display:none}</style>
  <p>第三段 &amp; 结束。</p>
</div>
<a class="next" href="1_2">下一页</a>
</body></html>
"#;

const CONTENT_PAGE_2: &str = r#"
<html><body>
<h1>第一章 开篇</h1>
<div id="content"><p>第二页第一段</p><p>第二页<strong>第二段</strong></p></div>
<a class="next" href="1_2">下一页</a>
</body></html>
"#;

// ---------------------------------------------------------------------------
// 搜索
// ---------------------------------------------------------------------------

#[test]
fn search_css_relative_links_headers_and_page() {
    let source = make_source(base_source_json());
    let mut fetcher = MockFetcher::new();
    fetcher.add(
        "https://example.com/search?q=%E6%96%97%E7%A0%B4%20%E8%8B%8D%E7%A9%B9&page=1",
        SEARCH_HTML,
    );
    fetcher.add(
        "https://example.com/search?q=%E6%96%97%E7%A0%B4%20%E8%8B%8D%E7%A9%B9&page=2",
        SEARCH_HTML,
    );

    let results = search_with(&source, "斗破 苍穹", 1, &fetcher).unwrap();
    assert_eq!(results.len(), 2, "广告 li 应被过滤: {results:#?}");

    let first = &results[0];
    assert_eq!(first.title, "斗破 & 苍穹");
    assert_eq!(first.author, "天蚕土豆");
    assert_eq!(first.cover, "https://example.com/img/1.jpg");
    assert_eq!(first.intro, "少年 逆袭");
    assert_eq!(first.kind, "玄幻");
    assert_eq!(first.last_chapter, "第100章 新章");
    assert_eq!(first.book_url, "https://example.com/book/1");
    assert_eq!(first.source_id, "demo");

    let second = &results[1];
    assert_eq!(second.title, "诡秘之主");
    assert_eq!(second.cover, "https://cdn.example.com/2.jpg");
    assert_eq!(second.book_url, "https://example.com/book/2");
    assert_eq!(second.source_id, "demo");

    // 第 2 页模板变量 & headers 透传
    let page2 = search_with(&source, "斗破 苍穹", 2, &fetcher).unwrap();
    assert_eq!(page2.len(), 2);
    let calls = fetcher.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].0.ends_with("&page=2"), "url={}", calls[1].0);
    assert_eq!(calls[0].1.get("User-Agent").unwrap(), "TestUA/1.0");
    assert_eq!(calls[0].1.get("X-Token").unwrap(), "abc");
}

#[test]
fn search_regex_list_and_field_fallback() {
    let mut v = base_source_json();
    v["search"]["url"] = json!("{{base}}/s/{{key}}/{{page}}");
    v["search"]["list"] = json!(r#"regex:<div class="result">([\s\S]*?)</div>"#);
    v["search"]["name"] = json!("regex:<h4>(.*?)</h4>");
    v["search"]["author"] = json!(r"regex:作者：(\S+?)< || css:.author@text");
    v["search"]["cover"] = json!("css:img@src");
    v["search"]["intro"] = json!("");
    v["search"]["kind"] = json!("");
    v["search"]["last_chapter"] = json!("");
    v["search"]["book_url"] = json!(r#"regex:<a href="([^"]+)""#);
    let source = make_source(v);

    let html = r#"
    <html><body>
      <div class="result">
        <h4>书一</h4>
        <span class="author">甲</span>
        <a href="/b/1">详情</a>
      </div>
      <div class="result">
        <h4>书二</h4>
        <p>作者：乙</p>
        <a href="/b/2">详情</a>
      </div>
    </body></html>"#;
    let search_url = "https://example.com/s/%E6%96%97%E7%A0%B4/1";
    let mut fetcher = MockFetcher::new();
    fetcher.add(search_url, html);

    let results = search_with(&source, "斗破", 1, &fetcher).unwrap();
    assert_eq!(results.len(), 2, "{results:#?}");
    assert_eq!(results[0].title, "书一");
    assert_eq!(results[0].author, "甲"); // 第一个候选未命中 -> 回落 CSS
    assert_eq!(results[0].book_url, "https://example.com/b/1");
    assert_eq!(results[0].cover, "");
    assert_eq!(results[1].title, "书二");
    assert_eq!(results[1].author, "乙"); // 第一个候选命中
    assert_eq!(results[1].book_url, "https://example.com/b/2");
}

#[test]
fn search_json_api_with_fallback_list_and_bare_fields() {
    let mut v = base_source_json();
    v["search"]["url"] = json!("{{base}}/api/search?kw={{key}}&p={{page}}");
    v["search"]["list"] = json!("css:.not-found || json:data.items");
    v["search"]["name"] = json!("name");
    v["search"]["author"] = json!("css:.author@text || json:author");
    v["search"]["cover"] = json!("json:cover");
    v["search"]["intro"] = json!("json:intro");
    v["search"]["kind"] = json!("json:tags");
    v["search"]["last_chapter"] = json!("");
    v["search"]["book_url"] = json!("json:url");
    let source = make_source(v);

    let body = r#"{
      "code": 0,
      "data": {
        "items": [
          {"name": "甲书", "author": "作者A", "url": "/j/1", "cover": "//cdn.example.com/1.jpg", "intro": "简介A", "tags": ["玄幻", "热血"]},
          {"name": "乙书", "author": "作者B", "url": "https://other.example.com/j/2", "cover": "https://img.example.com/2.jpg", "intro": "简介B"}
        ]
      },
      "total": 2
    }"#;
    let api_url = "https://example.com/api/search?kw=%E6%96%97%E7%A0%B4&p=1";
    let mut fetcher = MockFetcher::new();
    fetcher.add(api_url, body);

    let results = search_with(&source, "斗破", 1, &fetcher).unwrap();
    assert_eq!(results.len(), 2, "{results:#?}");
    assert_eq!(results[0].title, "甲书");
    assert_eq!(results[0].author, "作者A");
    assert_eq!(results[0].book_url, "https://example.com/j/1");
    assert_eq!(results[0].cover, "https://cdn.example.com/1.jpg");
    assert_eq!(results[0].intro, "简介A");
    assert_eq!(results[0].kind, r#"["玄幻","热血"]"#);
    assert_eq!(results[0].source_id, "demo");
    assert_eq!(results[1].title, "乙书");
    assert_eq!(results[1].book_url, "https://other.example.com/j/2");
    assert_eq!(results[1].cover, "https://img.example.com/2.jpg");
}

#[test]
fn disabled_source_is_rejected() {
    let mut v = base_source_json();
    v["enabled"] = json!(false);
    let source = make_source(v);
    let fetcher = MockFetcher::new();
    let err = search_with(&source, "x", 1, &fetcher).unwrap_err();
    assert!(matches!(err, ScrapeError::Disabled(_)));
    assert_eq!(err.user_message(), "书源已停用: demo");
}

// ---------------------------------------------------------------------------
// 详情
// ---------------------------------------------------------------------------

#[test]
fn book_info_resolves_relative_cover_against_final_url() {
    let source = make_source(base_source_json());
    let mut fetcher = MockFetcher::new();
    fetcher.add_final(
        "https://example.com/book/1",
        "https://example.com/book/1/",
        BOOK_HTML,
    );

    let info = book_info_with(&source, "/book/1", &fetcher).unwrap();
    assert_eq!(info.title, "斗破苍穹");
    assert_eq!(info.author, "天蚕土豆");
    assert_eq!(info.cover, "https://example.com/book/cover/1.jpg");
    assert_eq!(info.intro, "少年 逆袭 传奇");
    assert_eq!(info.kind, "玄幻");
    assert_eq!(info.last_chapter, "第100章");
    assert_eq!(info.book_url, "https://example.com/book/1");
    assert_eq!(
        fetcher.call_urls(),
        vec!["https://example.com/book/1".to_string()]
    );
}

// ---------------------------------------------------------------------------
// 目录
// ---------------------------------------------------------------------------

#[test]
fn toc_volume_and_relative_chapter_urls() {
    let source = make_source(base_source_json());
    let mut fetcher = MockFetcher::new();
    // toc.url = {{base}}{{book_url}}，book_url 已是绝对地址，不应重复拼接 base
    fetcher.add("https://example.com/book/1/", BOOK_PAGE_WITH_TOC);

    let chapters = toc_with(&source, "/book/1/", &fetcher).unwrap();
    assert_eq!(chapters.len(), 3, "{chapters:#?}");

    assert_eq!(chapters[0].index, 0);
    assert_eq!(chapters[0].title, "第一卷 少年");
    assert_eq!(chapters[0].url, "");
    assert!(chapters[0].is_volume);

    assert_eq!(chapters[1].index, 1);
    assert_eq!(chapters[1].title, "第一章 开篇");
    assert_eq!(chapters[1].url, "https://example.com/read/1");
    assert!(!chapters[1].is_volume);

    assert_eq!(chapters[2].index, 2);
    assert_eq!(chapters[2].title, "第二章 风起");
    assert_eq!(chapters[2].url, "https://example.com/book/1/read/2");
    assert!(!chapters[2].is_volume);
    assert_eq!(
        fetcher.call_urls(),
        vec!["https://example.com/book/1/".to_string()]
    );
}

#[test]
fn toc_defaults_chapter_name_and_url() {
    let mut v = base_source_json();
    v["toc"] = json!({"url": "", "list": "css:#list dd a"});
    let source = make_source(v);
    let mut fetcher = MockFetcher::new();
    fetcher.add("https://example.com/book/1", BOOK_PAGE_WITH_TOC);
    let chapters = toc_with(&source, "https://example.com/book/1", &fetcher).unwrap();
    assert_eq!(chapters.len(), 2);
    assert_eq!(chapters[0].title, "第一章 开篇");
    assert_eq!(chapters[0].url, "https://example.com/read/1");
    assert_eq!(chapters[1].title, "第二章 风起");
    assert_eq!(chapters[1].url, "https://example.com/book/read/2");
}

// ---------------------------------------------------------------------------
// 正文
// ---------------------------------------------------------------------------

#[test]
fn content_merges_next_pages_purifies_and_stops_on_loop() {
    let source = make_source(base_source_json());
    let mut fetcher = MockFetcher::new();
    fetcher.add("https://example.com/read/1", CONTENT_PAGE_1);
    fetcher.add("https://example.com/read/1_2", CONTENT_PAGE_2);

    let out = content_with(&source, "/read/1", "/book/1/", &fetcher).unwrap();
    assert_eq!(out.title, "第一章 开篇");
    assert_eq!(
        out.content,
        "正文第一段。\n正文第二段\n换行内容。\n第三段 & 结束。\n第二页第一段\n第二页第二段"
    );
    // 第 2 页 next 指向自己 -> 防重复停止
    assert_eq!(out.next_url, "");
    assert_eq!(
        fetcher.call_urls(),
        vec![
            "https://example.com/read/1".to_string(),
            "https://example.com/read/1_2".to_string()
        ]
    );
}

#[test]
fn content_stops_on_cycle_between_two_pages() {
    let mut v = base_source_json();
    v["content"]["replace_regex"] = json!([]);
    v["content"]["title"] = json!("");
    let source = make_source(v);
    let mut fetcher = MockFetcher::new();
    fetcher.add(
        "https://example.com/cycle/a",
        r#"<div id="content">A</div><a class="next" href="b">n</a>"#,
    );
    fetcher.add(
        "https://example.com/cycle/b",
        r#"<div id="content">B</div><a class="next" href="a">n</a>"#,
    );
    let out = content_with(&source, "https://example.com/cycle/a", "", &fetcher).unwrap();
    assert_eq!(out.content, "A\nB");
    assert_eq!(out.next_url, "");
    assert_eq!(fetcher.call_urls().len(), 2);
}

#[test]
fn content_merges_at_most_eight_pages_and_exposes_next() {
    let mut v = base_source_json();
    v["content"]["replace_regex"] = json!([]);
    v["content"]["title"] = json!("");
    let source = make_source(v);
    let mut fetcher = MockFetcher::new();
    let base = "https://example.com/read/many";
    fetcher.add(base, &page_html(1));
    for p in 2..=10 {
        fetcher.add(&format!("{base}?p={p}"), &page_html(p));
    }
    let out = content_with(&source, base, "", &fetcher).unwrap();
    let expected = (1..=8)
        .map(|p| format!("页{p}正文"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(out.content, expected);
    assert_eq!(out.next_url, "https://example.com/read/many?p=9");
    let urls = fetcher.call_urls();
    assert_eq!(urls.len(), 8, "最多 8 页，实际: {urls:#?}");
    assert_eq!(urls[0], base);
    assert_eq!(urls[7], "https://example.com/read/many?p=8");
}

fn page_html(p: usize) -> String {
    format!(
        r#"<div id="content">页{p}正文</div><a class="next" href="?p={}">下一页</a>"#,
        p + 1
    )
}

#[test]
fn content_multipage_fetch_failure_keeps_collected_pages() {
    let mut v = base_source_json();
    v["content"]["replace_regex"] = json!([]);
    v["content"]["title"] = json!("");
    let source = make_source(v);
    let mut fetcher = MockFetcher::new();
    fetcher.add(
        "https://example.com/read/fail",
        r#"<div id="content">第一页</div><a class="next" href="/read/missing">下一页</a>"#,
    );
    let out = content_with(&source, "https://example.com/read/fail", "", &fetcher).unwrap();
    assert_eq!(out.content, "第一页");
    assert_eq!(out.next_url, "");
}

#[test]
fn content_gbk_page_with_header_and_default_charset() {
    let mut v = base_source_json();
    // 删除 charset 字段：走默认 auto，按响应头 GBK 解码
    v.as_object_mut().unwrap().remove("charset");
    v["content"]["replace_regex"] = json!([]);
    v["content"]["title"] = json!(""); // 回落到 <title>
    v["content"]["next_url"] = json!("");
    let source = make_source(v);
    assert_eq!(source.charset, DEFAULT_CHARSET);

    let page = r#"<html><head><title>中文标题</title><meta charset="gbk"></head><body>
        <div id="content">中文正文第一段<br>第二段 &amp; 符号</div>
    </body></html>"#;
    let (bytes, _, _) = encoding_rs::GBK.encode(page);
    let mut fetcher = MockFetcher::new();
    fetcher.add_raw(
        "https://example.com/gbk/1",
        bytes.into_owned(),
        Some("text/html; charset=gbk"),
    );

    let out = content_with(&source, "https://example.com/gbk/1", "", &fetcher).unwrap();
    assert_eq!(out.title, "中文标题");
    assert_eq!(out.content, "中文正文第一段\n第二段 & 符号");
    assert_eq!(out.next_url, "");
}

// ---------------------------------------------------------------------------
// 可选 JS 扩展
// ---------------------------------------------------------------------------

#[cfg(feature = "js")]
#[test]
fn js_script_hooks_in_search_and_content() {
    let mut v = base_source_json();
    v["script"] = json!({
        "search": {
            "before": "ctx.url += '&js=1';",
            "after": "ctx.results = ctx.results.filter(function (r) { return r.title.indexOf('诡秘') >= 0; });"
        },
        "content": {
            "after": "function afterContent(ctx) { ctx.title = 'JS:' + ctx.title; ctx.content = ctx.content.replace(/正文/g, '文本'); return ctx; }"
        }
    });
    let source = make_source(v);
    let mut fetcher = MockFetcher::new();
    fetcher.add(
        "https://example.com/search?q=%E6%96%97%E7%A0%B4&page=1&js=1",
        SEARCH_HTML,
    );
    fetcher.add(
        "https://example.com/read/js",
        r#"<h1>第一章</h1><div id="content"><p>正文内容</p></div>"#,
    );

    let results = search_with(&source, "斗破", 1, &fetcher).unwrap();
    assert_eq!(results.len(), 1, "afterSearch 应过滤到只剩诡秘之主: {results:#?}");
    assert_eq!(results[0].title, "诡秘之主");

    let out = content_with(
        &source,
        "https://example.com/read/js",
        "https://example.com/book/2",
        &fetcher,
    )
    .unwrap();
    assert_eq!(out.title, "JS:第一章");
    assert_eq!(out.content, "文本内容");
}

#[cfg(not(feature = "js"))]
#[test]
fn script_is_ignored_when_feature_off() {
    let mut v = base_source_json();
    v["script"] = json!({"search": {"before": "ctx.url += '&js=1';"}});
    let source = make_source(v);
    let mut fetcher = MockFetcher::new();
    fetcher.add("https://example.com/search?q=%E6%96%97%E7%A0%B4&page=1", SEARCH_HTML);
    let results = search_with(&source, "斗破", 1, &fetcher).unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(
        fetcher.call_urls(),
        vec!["https://example.com/search?q=%E6%96%97%E7%A0%B4&page=1".to_string()],
        "关闭 js feature 时 script 必须被忽略"
    );
}

// ---------------------------------------------------------------------------
// 校验 + 模型补充
// ---------------------------------------------------------------------------

#[test]
fn validate_rejects_and_accepts_fixture() {
    assert!(validate_source(&base_source_json().to_string()).is_ok());

    let mut bad = base_source_json();
    bad["base_url"] = json!("not a url");
    let errs = validate_source(&bad.to_string()).unwrap_err();
    assert!(errs.iter().any(|e| e.contains("base_url")), "{errs:#?}");
}

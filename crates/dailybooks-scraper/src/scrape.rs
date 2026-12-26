//! 高层抓取流程：搜索、书籍详情、目录、正文（含 `next_url` 翻页合并与 JS 钩子）。
//!
//! 所有 `_with` 版本接受自定义 [`Fetcher`]，用于离线 fixture 测试；不带后缀的版本使用
//! [`HttpFetcher`] 走真实网络与默认超时。

use crate::engine::{
    build_url, clean_text, eval_field, extract_items, resolve_url, EvalDoc, TEMPLATE_VARS,
};
use crate::error::ScrapeError;
use crate::fetch::{Fetcher, HttpFetcher, DEFAULT_TIMEOUT};
use crate::js::{js_enabled, run_script_hook};
use crate::model::{
    BookInfo, BookSource, Chapter, ContentResult, FetchedPage, SearchResult,
};
use crate::purify::process_content;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};

/// 正文分页最多合并的页数。
pub const MAX_CONTENT_PAGES: usize = 8;

// ---------------------------------------------------------------------------
// 内部小工具
// ---------------------------------------------------------------------------

fn ensure_enabled(source: &BookSource) -> Result<(), ScrapeError> {
    if source.enabled {
        Ok(())
    } else {
        Err(ScrapeError::Disabled(if source.id.is_empty() {
            source.name.clone()
        } else {
            source.id.clone()
        }))
    }
}

fn template_vars(
    source: &BookSource,
    keyword: &str,
    page: u64,
    book_url: &str,
    chapter_url: &str,
    url: &str,
) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    vars.insert("base".to_string(), source.base_url.trim().to_string());
    vars.insert("key".to_string(), keyword.to_string());
    vars.insert("page".to_string(), page.to_string());
    vars.insert("book_url".to_string(), book_url.to_string());
    vars.insert("chapter_url".to_string(), chapter_url.to_string());
    vars.insert("url".to_string(), url.to_string());
    debug_assert_eq!(vars.len(), TEMPLATE_VARS.len());
    vars
}

fn headers_value(source: &BookSource) -> Value {
    let mut map = Map::new();
    for (k, v) in &source.headers {
        map.insert(k.clone(), Value::String(v.clone()));
    }
    Value::Object(map)
}

fn resolve_if_nonempty(anchor: &str, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        String::new()
    } else {
        resolve_url(anchor, raw)
    }
}

fn is_http_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn url_key(url: &str) -> String {
    url.split('#').next().unwrap_or(url).trim().to_string()
}

/// 处理 before 钩子：可修改 `url`（相对地址按 `anchor` 解析）与 `headers`（合并覆盖）。
fn apply_before_hook(
    source: &BookSource,
    stage: &str,
    ctx: Value,
    anchor: &str,
) -> Result<(BookSource, String), ScrapeError> {
    let original_url = ctx
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let Some(script) = source.script.as_ref() else {
        return Ok((source.clone(), original_url));
    };
    if !js_enabled() {
        return Ok((source.clone(), original_url));
    }
    let out = run_script_hook(Some(script), stage, "before", ctx)?;
    let mut effective = source.clone();
    let mut new_url = original_url.clone();
    if let Some(obj) = out.as_object() {
        if let Some(u) = obj.get("url").and_then(|v| v.as_str()) {
            let u = u.trim();
            if !u.is_empty() {
                new_url = resolve_url(if anchor.is_empty() { &original_url } else { anchor }, u);
            }
        }
        if let Some(headers) = obj.get("headers").and_then(|v| v.as_object()) {
            for (k, v) in headers {
                if let Some(s) = v.as_str() {
                    effective.headers.insert(k.clone(), s.to_string());
                }
            }
        }
    }
    Ok((effective, new_url))
}

fn normalize_search_result(source: &BookSource, result: &mut SearchResult, page_url: &str) {
    result.title = clean_text(&result.title);
    result.author = clean_text(&result.author);
    result.intro = clean_text(&result.intro);
    result.kind = clean_text(&result.kind);
    result.last_chapter = clean_text(&result.last_chapter);
    if result.source_id.trim().is_empty() {
        result.source_id = source.id.clone();
    }
    if !result.book_url.trim().is_empty() {
        result.book_url = resolve_url(page_url, &result.book_url);
    }
    if !result.cover.trim().is_empty() {
        result.cover = resolve_url(page_url, &result.cover);
    }
}

// ---------------------------------------------------------------------------
// 搜索
// ---------------------------------------------------------------------------

/// 用网络抓取搜索页并解析搜索结果（`page` 从 1 开始）。
pub fn search(
    source: &BookSource,
    keyword: &str,
    page: u64,
) -> Result<Vec<SearchResult>, ScrapeError> {
    search_with(source, keyword, page, &HttpFetcher)
}

/// 用自定义 [`Fetcher`] 执行搜索（离线测试入口）。
pub fn search_with<F: Fetcher>(
    source: &BookSource,
    keyword: &str,
    page: u64,
    fetcher: &F,
) -> Result<Vec<SearchResult>, ScrapeError> {
    ensure_enabled(source)?;
    let rule = source
        .search
        .as_ref()
        .ok_or_else(|| ScrapeError::Rule("书源未配置 search 规则".to_string()))?;
    if rule.url.trim().is_empty() {
        return Err(ScrapeError::Rule("search.url 为空".to_string()));
    }
    if rule.list.trim().is_empty() {
        return Err(ScrapeError::Rule("search.list 为空".to_string()));
    }
    let page = page.max(1);
    let vars = template_vars(source, keyword, page, "", "", source.base_url.trim());
    let url = build_url(&rule.url, source.base_url.trim(), &vars);
    if url.is_empty() {
        return Err(ScrapeError::Url("搜索结果地址为空".to_string()));
    }
    if !is_http_url(&url) {
        return Err(ScrapeError::Url(format!("搜索地址不是 http(s): {url}")));
    }

    let ctx = json!({
        "baseUrl": source.base_url.trim(),
        "url": url,
        "keyword": keyword,
        "page": page,
        "headers": headers_value(source),
    });
    let (effective, url) = apply_before_hook(source, "search", ctx, &url)?;
    if !is_http_url(&url) {
        return Err(ScrapeError::Url(format!("搜索地址不是 http(s): {url}")));
    }

    let fetched = fetcher.fetch(&effective, &url, DEFAULT_TIMEOUT)?;
    let final_url = if fetched.final_url.trim().is_empty() {
        url.clone()
    } else {
        fetched.final_url.clone()
    };
    let mut results = parse_search_page(source, &fetched.html, &final_url)?;
    results = apply_search_after_hook(source, &fetched.html, &final_url, results)?;
    Ok(results)
}

/// 从搜索页 HTML 解析搜索结果（纯函数，离线测试用）。
pub fn parse_search_page(
    source: &BookSource,
    html: &str,
    page_url: &str,
) -> Result<Vec<SearchResult>, ScrapeError> {
    let rule = source
        .search
        .as_ref()
        .ok_or_else(|| ScrapeError::Rule("书源未配置 search 规则".to_string()))?;
    if rule.list.trim().is_empty() {
        return Err(ScrapeError::Rule("search.list 为空".to_string()));
    }
    let doc = EvalDoc::document(html, page_url);
    let items = extract_items(&rule.list, &doc)?;
    let mut results = Vec::with_capacity(items.len());
    for raw in items {
        let item = EvalDoc::item(&raw.html, raw.json.clone(), page_url);
        let title = eval_field(&rule.name, &item)?;
        let book_url_raw = eval_field(&rule.book_url, &item)?;
        let mut result = SearchResult {
            title: clean_text(&title),
            author: clean_text(&eval_field(&rule.author, &item)?),
            cover: resolve_if_nonempty(page_url, &eval_field(&rule.cover, &item)?),
            intro: eval_field(&rule.intro, &item)?,
            kind: clean_text(&eval_field(&rule.kind, &item)?),
            last_chapter: clean_text(&eval_field(&rule.last_chapter, &item)?),
            book_url: resolve_if_nonempty(page_url, &book_url_raw),
            source_id: source.id.clone(),
        };
        normalize_search_result(source, &mut result, page_url);
        // 过滤明显的广告/空节点：连标题都拿不到就跳过
        if result.title.is_empty() {
            continue;
        }
        results.push(result);
    }
    Ok(results)
}

fn apply_search_after_hook(
    source: &BookSource,
    fetched_html: &str,
    final_url: &str,
    results: Vec<SearchResult>,
) -> Result<Vec<SearchResult>, ScrapeError> {
    let Some(script) = source.script.as_ref() else {
        return Ok(results);
    };
    if !js_enabled() {
        return Ok(results);
    }
    let ctx = json!({
        "baseUrl": source.base_url.trim(),
        "url": final_url,
        "html": fetched_html,
        "results": results,
    });
    let out = run_script_hook(Some(script), "search", "after", ctx)?;
    let Some(obj) = out.as_object() else {
        return Ok(results);
    };
    // 改 html 优先触发重新解析
    if let Some(html) = obj.get("html").and_then(|v| v.as_str()) {
        if html != fetched_html {
            return parse_search_page(source, html, final_url);
        }
    }
    if let Some(arr) = obj.get("results").and_then(|v| v.as_array()) {
        let mut parsed = Vec::with_capacity(arr.len());
        for v in arr {
            let mut r: SearchResult = serde_json::from_value(v.clone())
                .map_err(|e| ScrapeError::Js(format!("afterSearch 返回的 results 项不合法: {e}")))?;
            normalize_search_result(source, &mut r, final_url);
            if r.title.is_empty() {
                continue;
            }
            parsed.push(r);
        }
        return Ok(parsed);
    }
    Ok(results)
}

// ---------------------------------------------------------------------------
// 书籍详情
// ---------------------------------------------------------------------------

/// 抓取并解析书籍详情页。
pub fn book_info(source: &BookSource, book_url: &str) -> Result<BookInfo, ScrapeError> {
    book_info_with(source, book_url, &HttpFetcher)
}

/// 用自定义 [`Fetcher`] 抓取书籍详情（离线测试入口）。
pub fn book_info_with<F: Fetcher>(
    source: &BookSource,
    book_url: &str,
    fetcher: &F,
) -> Result<BookInfo, ScrapeError> {
    ensure_enabled(source)?;
    let rule = source
        .book
        .as_ref()
        .ok_or_else(|| ScrapeError::Rule("书源未配置 book 规则".to_string()))?;
    let book_url_abs = resolve_if_nonempty(source.base_url.trim(), book_url);
    if book_url_abs.is_empty() {
        return Err(ScrapeError::Url("book_url 为空".to_string()));
    }
    let vars = template_vars(source, "", 1, &book_url_abs, "", &book_url_abs);
    let url = if rule.url.trim().is_empty() {
        book_url_abs.clone()
    } else {
        let built = build_url(&rule.url, source.base_url.trim(), &vars);
        if built.is_empty() {
            book_url_abs.clone()
        } else {
            built
        }
    };
    if !is_http_url(&url) {
        return Err(ScrapeError::Url(format!("详情页地址不是 http(s): {url}")));
    }

    let ctx = json!({
        "baseUrl": source.base_url.trim(),
        "bookUrl": book_url_abs,
        "url": url,
        "headers": headers_value(source),
    });
    let (effective, url) = apply_before_hook(source, "book", ctx, &url)?;
    if !is_http_url(&url) {
        return Err(ScrapeError::Url(format!("详情页地址不是 http(s): {url}")));
    }

    let fetched = fetcher.fetch(&effective, &url, DEFAULT_TIMEOUT)?;
    let final_url = if fetched.final_url.trim().is_empty() {
        url.clone()
    } else {
        fetched.final_url.clone()
    };
    let info = parse_book_page(source, &fetched.html, &final_url, &book_url_abs)?;
    apply_book_after_hook(source, &fetched.html, &final_url, &book_url_abs, info)
}

/// 从详情页 HTML 解析书籍信息（纯函数，离线测试用）。
pub fn parse_book_page(
    source: &BookSource,
    html: &str,
    page_url: &str,
    book_url: &str,
) -> Result<BookInfo, ScrapeError> {
    let rule = source
        .book
        .as_ref()
        .ok_or_else(|| ScrapeError::Rule("书源未配置 book 规则".to_string()))?;
    let doc = EvalDoc::document(html, page_url);
    let cover_raw = eval_field(&rule.cover, &doc)?;
    Ok(BookInfo {
        title: clean_text(&eval_field(&rule.name, &doc)?),
        author: clean_text(&eval_field(&rule.author, &doc)?),
        cover: resolve_if_nonempty(page_url, &cover_raw),
        intro: eval_field(&rule.intro, &doc)?,
        kind: clean_text(&eval_field(&rule.kind, &doc)?),
        last_chapter: clean_text(&eval_field(&rule.last_chapter, &doc)?),
        book_url: book_url.to_string(),
    })
}

fn normalize_book_info(info: &mut BookInfo, page_url: &str, book_url: &str) {
    info.title = clean_text(&info.title);
    info.author = clean_text(&info.author);
    info.intro = clean_text(&info.intro);
    info.kind = clean_text(&info.kind);
    info.last_chapter = clean_text(&info.last_chapter);
    if info.book_url.trim().is_empty() {
        info.book_url = book_url.to_string();
    }
    if !info.cover.trim().is_empty() {
        info.cover = resolve_url(page_url, &info.cover);
    }
}

fn apply_book_after_hook(
    source: &BookSource,
    fetched_html: &str,
    final_url: &str,
    book_url: &str,
    info: BookInfo,
) -> Result<BookInfo, ScrapeError> {
    let Some(script) = source.script.as_ref() else {
        return Ok(info);
    };
    if !js_enabled() {
        return Ok(info);
    }
    let ctx = json!({
        "baseUrl": source.base_url.trim(),
        "bookUrl": book_url,
        "url": final_url,
        "html": fetched_html,
        "book": info,
    });
    let out = run_script_hook(Some(script), "book", "after", ctx)?;
    let Some(obj) = out.as_object() else {
        return Ok(info);
    };
    if let Some(html) = obj.get("html").and_then(|v| v.as_str()) {
        if html != fetched_html {
            return parse_book_page(source, html, final_url, book_url);
        }
    }
    if let Some(book_val) = obj.get("book") {
        let mut updated: BookInfo = serde_json::from_value(book_val.clone())
            .map_err(|e| ScrapeError::Js(format!("afterBook 返回的 book 不合法: {e}")))?;
        normalize_book_info(&mut updated, final_url, book_url);
        return Ok(updated);
    }
    Ok(info)
}

// ---------------------------------------------------------------------------
// 目录
// ---------------------------------------------------------------------------

/// 抓取并解析目录页。
pub fn toc(source: &BookSource, book_url: &str) -> Result<Vec<Chapter>, ScrapeError> {
    toc_with(source, book_url, &HttpFetcher)
}

/// 用自定义 [`Fetcher`] 抓取目录（离线测试入口）。
pub fn toc_with<F: Fetcher>(
    source: &BookSource,
    book_url: &str,
    fetcher: &F,
) -> Result<Vec<Chapter>, ScrapeError> {
    ensure_enabled(source)?;
    let rule = source
        .toc
        .as_ref()
        .ok_or_else(|| ScrapeError::Rule("书源未配置 toc 规则".to_string()))?;
    if rule.list.trim().is_empty() {
        return Err(ScrapeError::Rule("toc.list 为空".to_string()));
    }
    let book_url_abs = resolve_if_nonempty(source.base_url.trim(), book_url);
    if book_url_abs.is_empty() {
        return Err(ScrapeError::Url("book_url 为空".to_string()));
    }
    let vars = template_vars(source, "", 1, &book_url_abs, "", &book_url_abs);
    let url = if rule.url.trim().is_empty() {
        book_url_abs.clone()
    } else {
        let built = build_url(&rule.url, &book_url_abs, &vars);
        if built.is_empty() {
            book_url_abs.clone()
        } else {
            built
        }
    };
    if !is_http_url(&url) {
        return Err(ScrapeError::Url(format!("目录页地址不是 http(s): {url}")));
    }

    let ctx = json!({
        "baseUrl": source.base_url.trim(),
        "bookUrl": book_url_abs,
        "url": url,
        "headers": headers_value(source),
    });
    let (effective, url) = apply_before_hook(source, "toc", ctx, &url)?;
    if !is_http_url(&url) {
        return Err(ScrapeError::Url(format!("目录页地址不是 http(s): {url}")));
    }

    let fetched = fetcher.fetch(&effective, &url, DEFAULT_TIMEOUT)?;
    let final_url = if fetched.final_url.trim().is_empty() {
        url.clone()
    } else {
        fetched.final_url.clone()
    };
    let chapters = parse_toc_page(source, &fetched.html, &final_url, &book_url_abs)?;
    apply_toc_after_hook(source, &fetched.html, &final_url, &book_url_abs, chapters)
}

/// 从目录页 HTML 解析章节（纯函数，离线测试用）。
pub fn parse_toc_page(
    source: &BookSource,
    html: &str,
    page_url: &str,
    book_url: &str,
) -> Result<Vec<Chapter>, ScrapeError> {
    let rule = source
        .toc
        .as_ref()
        .ok_or_else(|| ScrapeError::Rule("书源未配置 toc 规则".to_string()))?;
    if rule.list.trim().is_empty() {
        return Err(ScrapeError::Rule("toc.list 为空".to_string()));
    }
    let name_rule = if rule.chapter_name.trim().is_empty() {
        "@text"
    } else {
        rule.chapter_name.as_str()
    };
    let url_rule = if rule.chapter_url.trim().is_empty() {
        "@href"
    } else {
        rule.chapter_url.as_str()
    };
    let doc = EvalDoc::document(html, page_url);
    let items = extract_items(&rule.list, &doc)?;
    let mut chapters = Vec::with_capacity(items.len());
    for raw in items {
        let item = EvalDoc::item(&raw.html, raw.json.clone(), page_url);
        let title = clean_text(&eval_field(name_rule, &item)?);
        let url_raw = eval_field(url_rule, &item)?;
        let url = resolve_if_nonempty(page_url, &url_raw);
        let is_volume = if rule.is_volume.trim().is_empty() {
            false
        } else {
            is_truthy_volume(&eval_field(&rule.is_volume, &item)?)
        };
        if title.is_empty() && url.is_empty() {
            continue;
        }
        // 非卷名条目必须能跳到正文
        if url.is_empty() && !is_volume {
            continue;
        }
        let index = chapters.len();
        chapters.push(Chapter {
            index,
            title,
            url,
            is_volume,
        });
    }
    let _ = book_url; // 预留：目录 URL 相对解析已按目录页最终地址完成
    Ok(chapters)
}

fn is_truthy_volume(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return false;
    }
    !matches!(
        t.to_ascii_lowercase().as_str(),
        "false" | "0" | "no" | "否" | "none" | "null"
    )
}

fn normalize_chapters(chapters: Vec<Chapter>, page_url: &str) -> Vec<Chapter> {
    let mut out = Vec::with_capacity(chapters.len());
    for mut ch in chapters {
        ch.title = clean_text(&ch.title);
        ch.url = resolve_if_nonempty(page_url, &ch.url);
        if ch.title.is_empty() && ch.url.is_empty() {
            continue;
        }
        if ch.url.is_empty() && !ch.is_volume {
            continue;
        }
        ch.index = out.len();
        out.push(ch);
    }
    out
}

fn apply_toc_after_hook(
    source: &BookSource,
    fetched_html: &str,
    final_url: &str,
    book_url: &str,
    chapters: Vec<Chapter>,
) -> Result<Vec<Chapter>, ScrapeError> {
    let Some(script) = source.script.as_ref() else {
        return Ok(chapters);
    };
    if !js_enabled() {
        return Ok(chapters);
    }
    let ctx = json!({
        "baseUrl": source.base_url.trim(),
        "bookUrl": book_url,
        "url": final_url,
        "html": fetched_html,
        "chapters": chapters,
    });
    let out = run_script_hook(Some(script), "toc", "after", ctx)?;
    let Some(obj) = out.as_object() else {
        return Ok(chapters);
    };
    if let Some(html) = obj.get("html").and_then(|v| v.as_str()) {
        if html != fetched_html {
            return parse_toc_page(source, html, final_url, book_url);
        }
    }
    if let Some(arr) = obj.get("chapters").and_then(|v| v.as_array()) {
        let mut parsed = Vec::with_capacity(arr.len());
        for v in arr {
            let ch: Chapter = serde_json::from_value(v.clone())
                .map_err(|e| ScrapeError::Js(format!("afterToc 返回的 chapters 项不合法: {e}")))?;
            parsed.push(ch);
        }
        return Ok(normalize_chapters(parsed, final_url));
    }
    Ok(chapters)
}

// ---------------------------------------------------------------------------
// 正文（含 next_url 分页合并）
// ---------------------------------------------------------------------------

/// 抓取正文并自动合并 `next_url` 分页（最多 [`MAX_CONTENT_PAGES`] 页、防重复 URL）。
///
/// 参数顺序：`chapter_url` 是当前章节地址（必填）；`book_url` 是所属书籍地址（可为空字符串，
/// 供 `content.url` 模板里的 `{{book_url}}` 与 JS 钩子使用）。
pub fn content(
    source: &BookSource,
    chapter_url: &str,
    book_url: &str,
) -> Result<ContentResult, ScrapeError> {
    content_with(source, chapter_url, book_url, &HttpFetcher)
}

/// 用自定义 [`Fetcher`] 抓取正文（离线测试入口）。
pub fn content_with<F: Fetcher>(
    source: &BookSource,
    chapter_url: &str,
    book_url: &str,
    fetcher: &F,
) -> Result<ContentResult, ScrapeError> {
    ensure_enabled(source)?;
    let rule = source
        .content
        .as_ref()
        .ok_or_else(|| ScrapeError::Rule("书源未配置 content 规则".to_string()))?;
    if rule.content.trim().is_empty() {
        return Err(ScrapeError::Rule("content.content 为空".to_string()));
    }
    let chapter_url_abs = resolve_if_nonempty(source.base_url.trim(), chapter_url);
    if chapter_url_abs.is_empty() {
        return Err(ScrapeError::Url("chapter_url 为空".to_string()));
    }
    let book_url_abs = resolve_if_nonempty(source.base_url.trim(), book_url);

    let vars = template_vars(source, "", 1, &book_url_abs, &chapter_url_abs, &chapter_url_abs);
    let first_url = if rule.url.trim().is_empty() {
        chapter_url_abs.clone()
    } else {
        let built = build_url(&rule.url, &chapter_url_abs, &vars);
        if built.is_empty() {
            chapter_url_abs.clone()
        } else {
            built
        }
    };
    if !is_http_url(&first_url) {
        return Err(ScrapeError::Url(format!(
            "正文页地址不是 http(s): {first_url}"
        )));
    }

    let ctx = json!({
        "baseUrl": source.base_url.trim(),
        "bookUrl": book_url_abs,
        "chapterUrl": chapter_url_abs,
        "url": first_url,
        "headers": headers_value(source),
    });
    let (effective, mut current_url) = apply_before_hook(source, "content", ctx, &first_url)?;
    if !is_http_url(&current_url) {
        return Err(ScrapeError::Url(format!(
            "正文页地址不是 http(s): {current_url}"
        )));
    }

    let mut visited: HashSet<String> = HashSet::new();
    let mut raw_pages: Vec<String> = Vec::new();
    let mut title = String::new();
    let mut next_out = String::new();
    let mut last_final_url = String::new();

    loop {
        if raw_pages.len() >= MAX_CONTENT_PAGES {
            break;
        }
        let requested = current_url.clone();
        let req_key = url_key(&requested);
        if requested.is_empty() || visited.contains(&req_key) {
            next_out.clear();
            break;
        }
        visited.insert(req_key);

        let fetched = match fetcher.fetch(&effective, &requested, DEFAULT_TIMEOUT) {
            Ok(p) => p,
            Err(e) => {
                if raw_pages.is_empty() {
                    return Err(e);
                }
                // 翻页抓取失败：保留已拿到的内容，不再继续
                next_out.clear();
                break;
            }
        };
        let page_final = if fetched.final_url.trim().is_empty() {
            requested.clone()
        } else {
            fetched.final_url.clone()
        };
        let final_key = url_key(&page_final);
        if page_final != requested && !visited.insert(final_key) {
            // 重定向到已抓过的页面，停止以免重复拼接
            next_out.clear();
            break;
        }
        last_final_url = page_final.clone();

        let doc = EvalDoc::document(&fetched.html, &page_final);
        let raw = eval_field(&rule.content, &doc)?;
        raw_pages.push(raw);

        if title.is_empty() {
            if !rule.title.trim().is_empty() {
                let t = eval_field(&rule.title, &doc)?;
                if !t.is_empty() {
                    title = t;
                }
            }
            if title.is_empty() {
                let t = eval_field("title@text", &doc)?;
                if !t.is_empty() {
                    title = t;
                }
            }
        }

        if rule.next_url.trim().is_empty() {
            next_out.clear();
            break;
        }
        let next_raw = eval_field(&rule.next_url, &doc)?;
        if next_raw.trim().is_empty() {
            next_out.clear();
            break;
        }
        let next_abs = resolve_url(&page_final, &next_raw);
        if !is_http_url(&next_abs) {
            next_out.clear();
            break;
        }
        if visited.contains(&url_key(&next_abs)) {
            next_out.clear();
            break;
        }
        if raw_pages.len() >= MAX_CONTENT_PAGES {
            // 达到上限：把第 9 页地址透出给调用方
            next_out = next_abs;
            break;
        }
        current_url = next_abs;
    }

    // 逐页替换 + 净化，再用换行合并
    let mut parts: Vec<String> = Vec::new();
    for raw in &raw_pages {
        let processed = process_content(raw, &rule.replace_regex, rule.purify)?;
        if !processed.is_empty() {
            parts.push(processed);
        }
    }
    let content = parts.join("\n");

    let mut result = ContentResult {
        title: clean_text(&title),
        content,
        next_url: next_out,
    };

    // content after 钩子：多页合并完成后只调用一次
    if let Some(script) = source.script.as_ref().filter(|_| js_enabled()) {
        let anchor = if last_final_url.is_empty() {
            &chapter_url_abs
        } else {
            &last_final_url
        };
        let ctx = json!({
            "baseUrl": source.base_url.trim(),
            "bookUrl": book_url_abs,
            "chapterUrl": chapter_url_abs,
            "url": anchor,
            "title": result.title,
            "content": result.content,
            "nextUrl": result.next_url,
        });
        let out = run_script_hook(Some(script), "content", "after", ctx)?;
        if let Some(obj) = out.as_object() {
            if let Some(t) = obj.get("title").and_then(|v| v.as_str()) {
                result.title = t.to_string();
            }
            if let Some(c) = obj.get("content").and_then(|v| v.as_str()) {
                result.content = c.to_string();
            }
            let next_val = obj
                .get("nextUrl")
                .or_else(|| obj.get("next_url"))
                .and_then(|v| v.as_str());
            if let Some(n) = next_val {
                result.next_url = resolve_if_nonempty(anchor, n);
            }
        }
    }

    Ok(result)
}

// ---------------------------------------------------------------------------
// 供测试/调试使用的页面构造辅助
// ---------------------------------------------------------------------------

/// 构造一个“已抓取页面”结构（离线 fixture 用）。
pub fn fixture_page(url: &str, html: &str) -> FetchedPage {
    FetchedPage {
        url: url.to_string(),
        final_url: url.to_string(),
        status: 200,
        html: html.to_string(),
        charset: "UTF-8".to_string(),
    }
}

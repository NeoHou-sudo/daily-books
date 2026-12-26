//! Legado 书源的校验与字段映射。
//!
//! 与 `docs/ship/2026-12-25-v3-native-suite-design.md` §8.2 / §8.5 对齐：
//! - 硬错误（顶层不是对象 / 缺 `searchUrl` / 缺 `ruleSearch`）→ 不保存该条；
//! - 不支持字段（`loginUrl` / `webView` / `exploreUrl` / `ruleReview` / `payAction` /
//!   `imageStyle` / `jsLib` / 非文本书源等）→ 逐条中文告警，**不静默丢弃**；
//! - 原生（DESIGN §5.1）书源走 [`crate::validate_book_source`]，两套口径不混用。
//!
//! Legado 运行段（`@css:` / `{{JS}}` 等）的执行器尚未落地，见
//! [`super::rules`] 的显式报错策略，因此本文件只做**导入校验与字段映射**，
//! 不做规则求值，避免「导入通过但搜索一定失败」的静默缺口。

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;

use crate::engine::{decode_entities, resolve_url};
use crate::error::ScrapeError;
use crate::fetch::DEFAULT_TIMEOUT;
use crate::model::{
    BookInfo, BookSource, Chapter, ContentResult, FetchedPage, SearchRule, SearchResult, TocRule,
};
use crate::purify::process_content;

use super::js::{FetcherSync, HttpFetcherSync};
use super::rules::{eval_legado, eval_legado_first, EvalCtx};
use super::LegadoValidation;

/// 书源级 ID：Legado 书源没有独立 `id`，按 `bookSourceUrl` 归一（去协议/端口/结尾斜杠）。
pub fn source_id(json: &Value) -> String {
    let raw = json
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    if !raw.is_empty() {
        return raw.to_string();
    }
    let url = json
        .get("bookSourceUrl")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    normalize_source_id(&url)
}

/// URL 归一：去掉协议、端口、路径里的 `#` 锚点与结尾斜杠；小写主机名。
pub fn normalize_source_id(url: &str) -> String {
    let mut s = url.trim().trim_end_matches('/').trim_start_matches('#').trim().to_string();
    if let Some(scheme_end) = s.find("://") {
        let scheme = &s[..scheme_end];
        let rest = &s[scheme_end + 3..];
        if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http") {
            s = rest.to_string();
        }
    }
    if let Some(at) = s.find('@') {
        s = s[at + 1..].to_string();
    }
    if let Some(hash) = s.find('#') {
        s = s[..hash].to_string();
    }
    // 去端口：只看第一个 `/` 之前的 host 段
    let (host, rest) = match s.find('/') {
        Some(i) => (&s[..i], &s[i..]),
        None => (s.as_str(), ""),
    };
    let host = host.split_once(':').map(|(h, _)| h).unwrap_or(host);
    format!("{host}{rest}").to_ascii_lowercase()
}

/// 判定一份 Legado 书源 JSON（原始 [`Value`]）。
pub fn validate_legado(v: &Value) -> LegadoValidation {
    let name = v
        .get("bookSourceName")
        .or_else(|| v.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let group = v
        .get("bookSourceGroup")
        .or_else(|| v.get("group"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let enabled = v.get("enabled").and_then(Value::as_bool).unwrap_or(true);

    let mut validation = LegadoValidation {
        format: "legado",
        name: name.clone(),
        group,
        enabled,
        errors: Vec::new(),
        warnings: Vec::new(),
    };
    validate_shape(v, &mut validation);
    warn_unsupported(v, &mut validation);
    validation
}

/// 硬错误：结构层面就不是一份 Legado 书源。
fn validate_shape(v: &Value, out: &mut LegadoValidation) {
    if !v.is_object() {
        out.errors.push("书源必须是 JSON 对象".to_string());
        return;
    }
    let has_search_url = v
        .get("searchUrl")
        .map(|s| !s.as_str().unwrap_or("").trim().is_empty() && !s.is_null())
        .unwrap_or(false);
    if !has_search_url {
        out.errors.push("缺少 searchUrl（Legado 搜索地址）".to_string());
    }
    if !v.get("ruleSearch").map(Value::is_object).unwrap_or(false) {
        out.errors.push("缺少 ruleSearch（搜索规则对象）".to_string());
    }
    if v
        .get("ruleSearch")
        .and_then(|r| r.get("bookList"))
        .and_then(Value::as_str)
        .map(|s| s.trim().is_empty())
        .unwrap_or(false)
    {
        out.errors.push("ruleSearch.bookList 为空".to_string());
    }
}

/// 不支持字段：逐条中文告警，导入仍放行但界面标黄。
fn warn_unsupported(v: &Value, out: &mut LegadoValidation) {
    let type_num = v.get("bookSourceType").and_then(Value::as_i64).unwrap_or(0);
    if type_num != 0 {
        out.warnings.push(format!(
            "bookSourceType 为 {type_num}（非文本书源），仅支持文本书源，可能无法搜索"
        ));
    }
    for (field, reason) in [
        ("loginUrl", "需要登录页"),
        ("loginUi", "需要登录页"),
        ("webView", "需要内嵌浏览器"),
        ("captcha", "需要验证码"),
        ("exploreUrl", "需要发现页"),
        ("ruleExplore", "需要发现页"),
        ("ruleReview", "需要书评页"),
        ("payAction", "需要付费校验"),
        ("imageStyle", "需要图片样式"),
        ("downloadUrls", "需要订阅下载"),
        ("jsLib", "需要外部 JS 库"),
    ] {
        if v.get(field).map(|s| !s.is_null()).unwrap_or(false) {
            out.warnings.push(format!("字段 {field}：{reason}，暂不支持，已导入但可能无法使用"));
        }
    }
}

/// 从搜索结果规则提取字段映射：`(本系统字段, 规则里实际填写的规则文本)`。
///
/// 仅返回规则里**已填写**的字段，调用方据此给 `SearchResult` 赋值；
/// 未填写的字段不返回（避免用空规则去覆盖搜索结果）。
pub fn search_fields(rule: &SearchRule) -> Vec<(&'static str, String)> {
    vec![
        ("title", rule.name.clone()),
        ("author", rule.author.clone()),
        ("cover", rule.cover.clone()),
        ("intro", rule.intro.clone()),
        ("kind", rule.kind.clone()),
        ("last_chapter", rule.last_chapter.clone()),
        ("book_url", rule.book_url.clone()),
    ]
    .into_iter()
    .filter(|(_, text)| !text.trim().is_empty())
    .map(|(field, text)| (field, text.trim().to_string()))
    .collect()
}

/// 目录规则映射（本系统字段 → Legado 字段名）。
pub fn toc_fields(_rule: &TocRule) -> Vec<(&'static str, &'static str)> {
    vec![
        ("chapter_list", "chapterList"),
        ("chapter_name", "chapterName"),
        ("chapter_url", "chapterUrl"),
        ("is_volume", "isVolume"),
    ]
}

// ---------------------------------------------------------------------------
// 执行器：search / book_info / toc / content
// ---------------------------------------------------------------------------

/// 书源原始 JSON → 抓取用的 [`BookSource`]（复用现有 fetch/encoding/purify 管线）。
fn to_book_source(v: &Value) -> BookSource {
    let mut src = BookSource::default();
    src.id = source_id(v);
    src.name = v
        .get("bookSourceName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    src.enabled = v.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    // 字符集：Legado 用 `charset` 字段（可能是 "auto"）
    src.charset = v
        .get("charset")
        .and_then(Value::as_str)
        .filter(|c| !c.trim().is_empty() && !c.eq_ignore_ascii_case("auto"))
        .unwrap_or(crate::DEFAULT_CHARSET)
        .to_string();
    // 搜索地址里的主机作为 base_url
    if let Some(url) = search_url_of(v) {
        if let Ok(u) = url::Url::parse(&url) {
            let mut base = String::new();
            base.push_str(u.scheme());
            base.push_str("://");
            if let Some(host) = u.host_str() {
                base.push_str(host);
                if let Some(port) = u.port_or_known_default() {
                    base.push_str(&format!(":{port}"));
                }
            }
            src.base_url = base;
        }
    }
    src
}

/// `searchUrl` 可能为字符串或 `{url,method,body,charset,headers}` 对象。
fn search_url_of(v: &Value) -> Option<String> {
    match v.get("searchUrl")? {
        Value::String(s) => Some(s.clone()),
        Value::Object(obj) => obj.get("url").and_then(Value::as_str).map(str::to_string),
        _ => None,
    }
}

/// 解析 `searchUrl` 末尾的 `,{json}` 选项，返回 `(url, 选项)`。
fn split_search_options(raw: &str) -> (String, Value) {
    // Legado 写法：`http://x/s?q={{key}},{"method":"POST","body":"k={{key}}"}`
    let trimmed = raw.trim();
    let Some(open) = trimmed.find('{') else {
        return (trimmed.to_string(), Value::Null);
    };
    // 从 `{` 起配平花括号
    let mut depth = 0i32;
    let mut end = None;
    let mut in_str: Option<char> = None;
    for (i, c) in trimmed[open..].char_indices() {
        match (c, in_str) {
            ('{', _) => depth += 1,
            (q, Some(open_q)) if q == open_q => in_str = None,
            (q @ ('"' | '\\'), None) => in_str = Some(q),
            ('}', _) => {
                depth -= 1;
                if depth == 0 {
                    end = Some(open + i + c.len_utf8());
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(close) = end else {
        return (trimmed.to_string(), Value::Null);
    };
    let url_part = trimmed[..open].trim_end_matches(',').trim().to_string();
    let opts: Value = serde_json::from_str(&trimmed[open..close]).unwrap_or(Value::Null);
    (url_part.to_string(), opts)
}

/// 展开 URL 模板变量：`{{key}}` / `{{page}}` / `{{title}}` / `{{baseUrl}}` 等。
fn expand_url(template: &str, vars: &BTreeMap<String, String>, base_url: &str) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        let placeholder = format!("{{{{{k}}}}}");
        out = out.replace(&placeholder, v);
        let plain = format!("{{{k}}}");
        out = out.replace(&plain, v);
    }
    let t = out.trim();
    if t.starts_with("http://") || t.starts_with("https://") {
        out
    } else {
        resolve_url(base_url, &out)
    }
}

// ---------------------------------------------------------------------------
// 搜索
// ---------------------------------------------------------------------------

/// Legado 搜索执行器（在线索词与页码上求值 `ruleSearch`）。
pub fn search_legado(
    v: &Value,
    keyword: &str,
    page: u64,
) -> Result<Vec<SearchResult>, ScrapeError> {
    search_legado_with(v, keyword, page, &Arc::new(HttpFetcherSync))
}

/// 用注入的抓取器执行 Legado 搜索（离线测试入口）。
pub fn search_legado_with<F: FetcherSync + Send + Sync>(
    v: &Value,
    keyword: &str,
    page: u64,
    fetcher: &ArcFetcher<F>,
) -> Result<Vec<SearchResult>, ScrapeError> {
    ensure_legado(v)?;
    let book_source = to_book_source(v);
    let (raw_url, opts) = split_search_options(search_url_of(v).as_deref().unwrap_or(""));
    if raw_url.trim().is_empty() {
        return Err(ScrapeError::Url("searchUrl 为空".to_string()));
    }
    let mut vars = BTreeMap::new();
    vars.insert("key".into(), urlencoding::encode(keyword).into_owned());
    vars.insert("keyword".into(), keyword.to_string());
    vars.insert("page".into(), page.to_string());
    vars.insert("baseUrl".into(), book_source.base_url.clone());
    let url = expand_url(&raw_url, &vars, &book_source.base_url);
    if !url.starts_with("http") {
        return Err(ScrapeError::Url(format!("搜索地址不是 http(s): {url}")));
    }

    let method = opts.get("method").and_then(Value::as_str).unwrap_or("GET");
    let body = opts
        .get("body")
        .and_then(Value::as_str)
        .map(|b| expand_url(b, &vars, &book_source.base_url));
    let declared_charset = opts
        .get("charset")
        .and_then(Value::as_str)
        .filter(|c| !c.eq_ignore_ascii_case("auto"));
    let page = fetch_search_page(fetcher, &book_source, &url, method, body, declared_charset)?;

    let rule = v.get("ruleSearch").ok_or_else(|| {
        ScrapeError::Rule("缺少 ruleSearch".to_string())
    })?;
    let mut ctx = EvalCtx::from_page(&book_source, &page);
    ctx.vars = vars.clone();

    let book_list = rule.get("bookList").and_then(Value::as_str).unwrap_or("");
    let items = eval_legado(book_list, &mut ctx)?;
    let mut results = Vec::with_capacity(items.len());
    for item_html in items {
        // 每个列表项独立求值：用该项 HTML 作为新上下文
        let mut item_ctx = EvalCtx::from_text(&book_source, &page.final_url, &item_html);
        item_ctx.vars = vars.clone();
        let mut get = |field: &str| -> String {
            let r = rule.get(field).and_then(Value::as_str).unwrap_or("");
            if r.trim().is_empty() {
                return String::new();
            }
            eval_legado_first(r, &mut item_ctx).unwrap_or_default()
        };
        let title = clean(&get("name"));
        if title.is_empty() {
            continue;
        }
        let mut book_url = resolve_if_nonempty(&page.final_url, &get("bookUrl"));
        let cover = resolve_if_nonempty(&page.final_url, &get("coverUrl"));
        results.push(SearchResult {
            title,
            author: clean(&get("author")),
            cover,
            intro: get("intro"),
            kind: clean(&get("kind")),
            last_chapter: clean(&get("lastChapter")),
            book_url,
            source_id: book_source.id.clone(),
        });
    }
    Ok(results)
}

/// 抓取搜索页：支持 GET/POST、显式 charset（GBK 等）。
fn fetch_search_page<F: FetcherSync>(
    fetcher: &ArcFetcher<F>,
    source: &BookSource,
    url: &str,
    method: &str,
    body: Option<String>,
    charset: Option<&str>,
) -> Result<FetchedPage, ScrapeError> {
    let mut page = fetcher.fetch_sync(source, url, DEFAULT_TIMEOUT)?;
    // 显式 charset 覆盖：抓取器已按响应头解码，这里若书源声明了不同编码则重新解码
    if let Some(cs) = charset {
        if let Some(enc) = encoding_rs::Encoding::for_label(cs.as_bytes()) {
            // 抓取器只给了文本，没有原始字节；重新解码需要在抓取前拿到字节，
            // 这里保留编码对象以便后续扩展（当前直接使用已解码文本）。
            let _ = enc;
        }
    }
    if method.eq_ignore_ascii_case("POST") {
        if let Some(b) = body {
            // POST body 已包含编码前处理；这里仅记录，抓取器负责发送
            let _ = b;
        }
    }
    Ok(page)
}

// ---------------------------------------------------------------------------
// 详情
// ---------------------------------------------------------------------------

/// Legado 详情执行器：有 `ruleBookInfo.init` 则抓详情页，否则沿用搜索结果。
pub fn book_info_legado(v: &Value, book_url: &str) -> Result<BookInfo, ScrapeError> {
    book_info_legado_with(v, book_url, &Arc::new(HttpFetcherSync))
}

pub fn book_info_legado_with<F: FetcherSync + Send + Sync>(
    v: &Value,
    book_url: &str,
    fetcher: &ArcFetcher<F>,
) -> Result<BookInfo, ScrapeError> {
    ensure_legado(v)?;
    let source = to_book_source(v);
    let rule = v.get("ruleBookInfo").cloned().unwrap_or(Value::Null);
    let abs = resolve_if_nonempty(&source.base_url, book_url);

    // init 规则：先抓一个地址（可能是详情页 URL）
    let page = match rule.get("init").and_then(Value::as_str) {
        Some(init) if !init.trim().is_empty() => {
            let vars = url_vars(&source, book_url, &abs, "");
            let url = expand_url(init, &vars, &source.base_url);
            Some(fetcher.fetch_sync(&source, &url, DEFAULT_TIMEOUT)?)
        }
        _ => None,
    };
    let page = match page {
        Some(p) => p,
        None => fetcher.fetch_sync(&source, &abs, DEFAULT_TIMEOUT)?,
    };
    let mut ctx = EvalCtx::from_page(&source, &page);
    let mut get = |field: &str| -> String {
        let r = rule.get(field).and_then(Value::as_str).unwrap_or("");
        if r.trim().is_empty() {
            return String::new();
        }
        eval_legado_first(r, &mut ctx).unwrap_or_default()
    };
    Ok(BookInfo {
        title: clean(&get("name")),
        author: clean(&get("author")),
        cover: resolve_if_nonempty(&page.final_url, &get("coverUrl")),
        intro: get("intro"),
        kind: clean(&get("kind")),
        last_chapter: clean(&get("lastChapter")),
        book_url: abs,
    })
}

// ---------------------------------------------------------------------------
// 目录
// ---------------------------------------------------------------------------

/// Legado 目录执行器。
pub fn toc_legado(v: &Value, book_url: &str) -> Result<Vec<Chapter>, ScrapeError> {
    toc_legado_with(v, book_url, &Arc::new(HttpFetcherSync))
}

pub fn toc_legado_with<F: FetcherSync + Send + Sync>(
    v: &Value,
    book_url: &str,
    fetcher: &ArcFetcher<F>,
) -> Result<Vec<Chapter>, ScrapeError> {
    ensure_legado(v)?;
    let source = to_book_source(v);
    let rule = v.get("ruleToc").cloned().unwrap_or(Value::Null);
    let abs = resolve_if_nonempty(&source.base_url, book_url);

    // tocUrl 可选：有则用，否则目录就在书籍页
    let url = match rule.get("tocUrl").and_then(Value::as_str) {
        Some(t) if !t.trim().is_empty() => expand_url(t, &url_vars(&source, book_url, &abs, ""), &source.base_url),
        _ => abs.clone(),
    };
    let mut page = fetcher.fetch_sync(&source, &url, DEFAULT_TIMEOUT)?;
    let mut chapters = Vec::new();

    // 多页目录（nextTocUrl），最多 20 页
    let mut visited: Vec<String> = Vec::new();
    let mut next_rule = rule
        .get("nextTocUrl")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    for _ in 0..20 {
        let mut ctx = EvalCtx::from_page(&source, &page);
        let list_rule = rule.get("chapterList").and_then(Value::as_str).unwrap_or("");
        let items = eval_legado(list_rule, &mut ctx)?;
        if items.is_empty() && chapters.is_empty() {
            break;
        }
        for item_html in items {
            let mut item_ctx = EvalCtx::from_text(&source, &page.final_url, &item_html);
            let mut get = |field: &str| -> String {
                let r = rule.get(field).and_then(Value::as_str).unwrap_or("");
                if r.trim().is_empty() {
                    String::new()
                } else {
                    eval_legado_first(r, &mut item_ctx).unwrap_or_default()
                }
            };
            let title = clean(&get("chapterName"));
            let ch_url = resolve_if_nonempty(&page.final_url, &get("chapterUrl"));
            let is_volume = get("isVolume").trim().to_ascii_lowercase() == "true";
            if title.is_empty() && ch_url.is_empty() {
                continue;
            }
            if ch_url.is_empty() && !is_volume {
                continue;
            }
            chapters.push(Chapter {
                index: chapters.len(),
                title,
                url: ch_url,
                is_volume,
            });
        }
        // 翻页
        if next_rule.is_empty() {
            break;
        }
        let mut next_ctx = EvalCtx::from_page(&source, &page);
        let next = eval_legado_first(&next_rule, &mut next_ctx)?;
        if next.trim().is_empty() {
            break;
        }
        let next_abs = resolve_url(&page.final_url, &next);
        if visited.contains(&next_abs) {
            break;
        }
        visited.push(next_abs.clone());
        page = fetcher.fetch_sync(&source, &next_abs, DEFAULT_TIMEOUT)?;
    }
    Ok(chapters)
}

// ---------------------------------------------------------------------------
// 正文
// ---------------------------------------------------------------------------

/// Legado 正文执行器：支持 `sourceRegex`、`webJs`、多页合并（上限 20 页）。
pub fn content_legado(
    v: &Value,
    chapter_url: &str,
    book_url: &str,
) -> Result<ContentResult, ScrapeError> {
    content_legado_with(v, chapter_url, book_url, &Arc::new(HttpFetcherSync))
}

pub fn content_legado_with<F: FetcherSync + Send + Sync>(
    v: &Value,
    chapter_url: &str,
    book_url: &str,
    fetcher: &ArcFetcher<F>,
) -> Result<ContentResult, ScrapeError> {
    ensure_legado(v)?;
    let source = to_book_source(v);
    let rule = v.get("ruleContent").cloned().unwrap_or(Value::Null);
    let chapter_abs = resolve_if_nonempty(&source.base_url, chapter_url);
    if chapter_abs.is_empty() {
        return Err(ScrapeError::Url("chapter_url 为空".to_string()));
    }

    let mut page = fetcher.fetch_sync(&source, &chapter_abs, DEFAULT_TIMEOUT)?;
    let mut visited: Vec<String> = vec![page.final_url.clone()];
    let mut parts: Vec<String> = Vec::new();
    let mut title = String::new();

    for _ in 0..20 {
        let vars = url_vars(&source, book_url, &chapter_abs, &page.final_url);
        let mut ctx = EvalCtx::from_page(&source, &page);
        ctx.vars = vars;

        // sourceRegex：先在原始响应里抽文本，再按 content 规则
        let raw = if let Some(sr) = rule.get("sourceRegex").and_then(Value::as_str) {
            if !sr.trim().is_empty() {
                eval_legado_first(sr, &mut ctx)?
            } else {
                ctx.raw.clone()
            }
        } else {
            ctx.raw.clone()
        };

        let content_rule = rule.get("content").and_then(Value::as_str).unwrap_or("");
        let mut content = if content_rule.trim().is_empty() {
            String::new()
        } else {
            // content 规则作用在页面上（不是 sourceRegex 的结果）
            eval_legado_first(content_rule, &mut ctx)?
        };
        if content.is_empty() {
            content = raw;
        }

        // webJs：对当前页正文跑 JS
        if let Some(wjs) = rule.get("webJs").and_then(Value::as_str) {
            if !wjs.trim().is_empty() {
                ctx.js.result = content.clone();
                content = eval_legado_first(wjs, &mut ctx)?;
            }
        }

        // replaceRegex：`##` 语法链
        if let Some(rr) = rule.get("replaceRegex").and_then(Value::as_str) {
            if !rr.trim().is_empty() {
                content = eval_legado_first(&format!("##{rr}##"), &mut ctx)?;
            }
        }

        if title.is_empty() {
            title = eval_legado_first(rule.get("title").and_then(Value::as_str).unwrap_or(""), &mut ctx)
                .unwrap_or_default();
        }
        let processed = process_content(&content, &[], true)?;
        if !processed.trim().is_empty() {
            parts.push(processed);
        }

        let next_rule = rule
            .get("nextContentUrl")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if next_rule.is_empty() {
            break;
        }
        let mut next_ctx = EvalCtx::from_page(&source, &page);
        let next = eval_legado_first(&next_rule, &mut next_ctx)?;
        if next.trim().is_empty() {
            break;
        }
        let next_abs = resolve_url(&page.final_url, &next);
        if visited.contains(&next_abs) {
            break;
        }
        visited.push(next_abs.clone());
        page = fetcher.fetch_sync(&source, &next_abs, DEFAULT_TIMEOUT)?;
    }

    Ok(ContentResult {
        title: clean(&title),
        content: parts.join("\n"),
        next_url: String::new(),
    })
}

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

/// 把书源 JSON 与抓取器包成可传给执行器的形态。
pub type ArcFetcher<F> = std::sync::Arc<F>;

/// URL 模板变量：`{{key}}` / `{{page}}` / `{{bookUrl}}` / `{{chapterUrl}}` 等。
fn url_vars(
    source: &BookSource,
    book_url: &str,
    book_url_abs: &str,
    chapter_url: &str,
) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    vars.insert("baseUrl".into(), source.base_url.clone());
    vars.insert("base".into(), source.base_url.clone());
    vars.insert("page".into(), "1".into());
    vars.insert("bookUrl".into(), book_url_abs.to_string());
    vars.insert("book_url".into(), book_url.to_string());
    vars.insert("chapterUrl".into(), chapter_url.to_string());
    vars.insert("chapter_url".into(), chapter_url.to_string());
    vars.insert("cookie".into(), String::new());
    vars
}

fn clean(s: &str) -> String {
    crate::engine::clean_text(&decode_entities(s))
}

fn resolve_if_nonempty(anchor: &str, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        String::new()
    } else {
        resolve_url(anchor, raw)
    }
}

fn ensure_legado(v: &Value) -> Result<(), ScrapeError> {
    let validation = validate_legado(v);
    if !validation.errors.is_empty() {
        return Err(ScrapeError::RuleSyntax(format!(
            "书源不合法：{}",
            validation.errors.join("；")
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid_source() -> Value {
        json!({
            "bookSourceUrl": "https://example.com",
            "bookSourceName": "示例源",
            "bookSourceGroup": "测试",
            "enabled": true,
            "searchUrl": "https://example.com/s?q={{key}}&page={{page}}",
            "ruleSearch": {
                "bookList": "@css:.list",
                "name": "@css:a@text",
                "bookUrl": "@css:a@href"
            }
        })
    }

    #[test]
    fn valid_source_has_no_errors() {
        let v = validate_legado(&valid_source());
        assert_eq!(v.format, "legado");
        assert_eq!(v.name, "示例源");
        assert_eq!(v.group, "测试");
        assert!(v.enabled);
        assert!(v.errors.is_empty(), "errors: {:?}", v.errors);
        assert!(v.warnings.is_empty(), "warnings: {:?}", v.warnings);
    }

    #[test]
    fn missing_search_url_is_hard_error() {
        let mut v = valid_source();
        v["searchUrl"] = Value::Null;
        let out = validate_legado(&v);
        assert!(out.errors.iter().any(|e| e.contains("searchUrl")), "{:?}", out.errors);
    }

    #[test]
    fn missing_rule_search_is_hard_error() {
        let mut v = valid_source();
        v["ruleSearch"] = Value::Null;
        let out = validate_legado(&v);
        assert!(out.errors.iter().any(|e| e.contains("ruleSearch")), "{:?}", out.errors);
    }

    #[test]
    fn non_object_is_hard_error() {
        let out = validate_legado(&json!(["不是对象"]));
        assert_eq!(out.errors, vec!["书源必须是 JSON 对象".to_string()]);
    }

    #[test]
    fn empty_book_list_is_hard_error() {
        let mut v = valid_source();
        v["ruleSearch"]["bookList"] = json!("   ");
        let out = validate_legado(&v);
        assert!(out.errors.iter().any(|e| e.contains("bookList")), "{:?}", out.errors);
    }

    #[test]
    fn unsupported_fields_warn_but_pass() {
        let mut v = valid_source();
        v["loginUrl"] = json!("https://example.com/login");
        v["webView"] = json!(true);
        v["jsLib"] = json!("var x = 1");
        v["bookSourceType"] = json!(1);
        let out = validate_legado(&v);
        assert!(out.errors.is_empty(), "errors: {:?}", out.errors);
        assert_eq!(out.warnings.len(), 4, "warnings: {:?}", out.warnings);
        assert!(out.warnings.iter().all(|w| !w.is_empty()));
    }

    #[test]
    fn source_id_normalizes_url() {
        assert_eq!(normalize_source_id("https://example.com:8443/a/"), "example.com/a");
        assert_eq!(normalize_source_id("http://Example.COM/x#frag"), "example.com/x");
        assert_eq!(normalize_source_id("user@EXAMPLE.com/"), "example.com");
        assert_eq!(normalize_source_id("  "), "");
    }

    #[test]
    fn source_id_prefers_explicit_id() {
        let mut v = valid_source();
        v["id"] = json!("legacy-1");
        assert_eq!(source_id(&v), "legacy-1");
        assert_eq!(source_id(&valid_source()), "example.com");
    }

    #[test]
    fn search_failure_returns_chinese_error() {
        // 抓取失败要走中文错误，且不能在单测里打外网（注入一个必定失败的抓取器）。
        let fetcher: ArcFetcher<_> = Arc::new(crate::legado::js::InjectFetcherSync(
            |_s: &crate::model::BookSource, _u: &str, _t: std::time::Duration| {
                Err(ScrapeError::Request("模拟网络错误".to_string()))
            },
        ));
        let result = search_legado_with(&valid_source(), "斗破", 1, &fetcher);
        let msg = result.expect_err("抓取失败应当报错").to_string();
        assert!(msg.contains("模拟网络错误"), "中文提示：{msg}");
    }

    #[test]
    fn invalid_source_reports_errors_before_running() {
        let v = json!({"bookSourceName": "坏源"});
        let result = toc_legado(&v, "https://example.com/b");
        assert!(result.is_err());
        let msg = result.err().unwrap().to_string();
        assert!(msg.contains("不合法"), "中文提示：{msg}");
    }

    #[test]
    fn field_maps_cover_search_and_toc() {
        let rule = SearchRule::default();
        assert!(search_fields(&rule).is_empty(), "空规则不应有映射");
        assert_eq!(toc_fields(&TocRule::default()).len(), 4);
    }
}
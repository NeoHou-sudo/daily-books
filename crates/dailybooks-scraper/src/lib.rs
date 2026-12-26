//! Daily Books v3 书源规则引擎。
//!
//! 模块总览：
//! - [`model`]：`BookSource` 及各规则结构、`SearchResult` / `BookInfo` / `Chapter` / `ContentResult`；
//! - [`engine`]：CSS / 正则 / JSON 规则求值、URL 模板、HTML 实体解码（纯函数 `eval` 等）；
//! - [`purify`]：正文 `replace_regex` 替换链与 HTML 净化；
//! - [`encoding`]：charset / 响应头 / BOM / meta / 探测解码；
//! - [`fetch`]：reqwest GET 抓取与 [`Fetcher`] 抽象（离线测试可注入 fixture）；
//! - [`scrape`]：`search` / `book_info` / `toc` / `content` 高层流程；
//! - [`validate`]：`validate_source` 书源校验；
//! - [`js`]：可选 feature `js`（boa_engine）的脚本预/后处理协议，默认关闭时忽略 `script`。
//!
//! # 快速调用（service 层）
//! ```no_run
//! use dailybooks_scraper::{validate_source, search, book_info, toc, content};
//!
//! # fn demo() -> Result<(), Box<dyn std::error::Error>> {
//! let source = validate_source(r#"{
//!   "id":"demo","name":"示例","base_url":"https://example.com",
//!   "search":{"url":"{{base}}/s?q={{key}}&page={{page}}","list":"css:li","name":"a@text","book_url":"a@href"},
//!   "book":{"name":"css:h1@text"},
//!   "toc":{"list":"css:dd a","chapter_name":"css:@text","chapter_url":"css:@href"},
//!   "content":{"content":"css:#content@html","purify":true}
//! }"#).map_err(|errors| errors.join("; "))?;
//! let hits = search(&source, "斗破", 1)?;
//! if let Some(hit) = hits.first() {
//!     let info = book_info(&source, &hit.book_url)?;
//!     let chapters = toc(&source, &hit.book_url)?;
//!     if let Some(ch) = chapters.first() {
//!         let text = content(&source, &ch.url, &hit.book_url)?;
//!         println!("{}: {}", text.title, text.content.len());
//!     }
//! }
//! # Ok(()) }
//! ```
//!
//! # 离线测试
//! `search_with` / `book_info_with` / `toc_with` / `content_with` 接受任意实现 [`Fetcher`]
//! 的抓取器（闭包也可以：`impl<F: Fn(&BookSource,&str,Duration)->Result<FetchedPage,ScrapeError>> Fetcher for F`）。
//! 另提供纯函数 [`eval`]、[`eval_rule`]、[`eval_list`]、[`purify_html`]、[`decode_html`]。

pub mod encoding;
pub mod engine;
pub mod legado;
pub mod error;
pub mod fetch;
pub mod js;
pub mod model;
pub mod purify;
pub mod scrape;
pub mod validate;

pub use encoding::{charset_from_content_type, decode_html, lookup_encoding, sniff_meta_charset};
pub use engine::{
    build_url, clean_text, decode_entities, eval, eval_json, eval_list, eval_list_json,
    eval_list_rule, eval_rule, eval_rule_in_item, eval_rule_with_json, expand_template,
    resolve_url, validate_list_rule_syntax, validate_rule_syntax, validate_template_syntax,
    TEMPLATE_VARS,
};
pub use error::ScrapeError;
pub use fetch::{fetch_url, validate_header, Fetcher, HttpFetcher, DEFAULT_TIMEOUT, DEFAULT_USER_AGENT};
pub use js::{find_hook, js_enabled, run_script_hook, validate_script_shape};
pub use model::{
    BookInfo, BookRule, BookSource, Chapter, ContentResult, ContentRule, FetchedPage, SearchResult,
    SearchRule, TocRule, DEFAULT_CHARSET, DEFAULT_GROUP, DEFAULT_METHOD,
};
pub use purify::{apply_replace_regex, process_content, purify_html};
pub use scrape::{
    book_info, book_info_with, content, content_with, fixture_page, parse_book_page,
    parse_search_page, parse_toc_page, search, search_with, toc, toc_with, MAX_CONTENT_PAGES,
};
pub use validate::{validate_book_source, validate_source};
pub use legado::{
    book_info_dispatch, content_dispatch, detect_format, search_dispatch, toc_dispatch,
    validate_any, validate_legado, LegadoValidation,
};

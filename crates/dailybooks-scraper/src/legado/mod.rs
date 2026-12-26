//! Legado（开源阅读）书源兼容模块。
//!
//! 与原生 JSON 书源（`docs/DESIGN.md` §5.1）并存的第二套规则引擎，目标是尽量兼容
//! Legado 3.0 的书源格式（`docs/ship/2026-12-25-v3-native-suite-design.md` §8）：
//!
//! - [`detect_format`]：按 `bookSourceUrl` / `ruleSearch` 判定书源格式；
//! - [`validate_legado`]：导入校验，区分硬错误与「不支持字段」告警；
//! - [`rules`]：规则求值（`||` / `&&` / `{{JS}}` / `@css:` / `@xpath:` / `@json:` / `@js:` / `##正则##`）；
//! - [`js`]：`boa` 引擎桥（`java.ajax` 等注入函数、超时上限）；
//! - [`source`]：`searchUrl` / `ruleBookInfo` / `ruleToc` / `ruleContent` 的执行器。
//!
//! 入口 [`search_legado`] / [`book_info_legado`] / [`toc_legado`] / [`content_legado`]
//! 都提供 `*_with(fetcher)` 离线版本，测试时注入 fixture 抓取器即可，不联网。

pub mod js;
pub mod rules;
pub mod source;
pub mod xpath;

use crate::ScrapeError;
use serde_json::Value;

/// 书源格式：`"legado"` / `"native"` / `"unknown"`。
pub type Format = &'static str;

/// 判定一份书源 JSON 属于哪种格式。
///
/// 规则与 Legado 行为对齐：顶层出现 `bookSourceUrl` 或 `ruleSearch` 即视为 Legado 书源；
/// 是对象但没有这两个字段视为原生格式；其余（空串、非对象、非法 JSON）返回 `"unknown"`。
pub fn detect_format(json: &str) -> Format {
    let trimmed = json.trim();
    if trimmed.is_empty() || !trimmed.starts_with('{') {
        return "unknown";
    }
    let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
        return "unknown";
    };
    match v.as_object() {
        Some(obj) if obj.contains_key("bookSourceUrl") || obj.contains_key("ruleSearch") => {
            "legado"
        }
        Some(_) => "native",
        None => "unknown",
    }
}

/// 导入校验结果：`errors` 为空才允许入库；`warnings` 非空时界面标黄但仍可导入。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LegadoValidation {
    pub format: Format,
    pub name: String,
    pub group: String,
    pub enabled: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// 校验一份 Legado 书源 JSON（原始 [`Value`]）。
///
/// - 硬错误：顶层不是对象、缺 `searchUrl`、缺 `ruleSearch`、规则语法明显非法；
/// - 告警：`bookSourceType != 0`（音频/图片源）、`webView` / `loginUrl` / `loginUi` /
///   `captcha` / `exploreUrl` / `ruleReview` / `payAction` / `imageStyle` / `jsLib` 等
///   暂不支持字段，逐条中文说明，**不静默丢弃**。
pub fn validate_legado(v: &Value) -> LegadoValidation {
    source::validate_legado(v)
}

/// 同时判定格式并给出校验结果。
///
/// Legado 书源走 [`validate_legado`]；原生书源只回报格式与基础信息（规则校验仍由
/// [`crate::validate_book_source`] 负责，避免两套口径互相污染）。
pub fn validate_any(v: &Value) -> LegadoValidation {
    if v.get("bookSourceUrl").is_some() || v.get("ruleSearch").is_some() {
        validate_legado(v)
    } else {
        let name = v
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let group = v
            .get("group")
            .and_then(Value::as_str)
            .unwrap_or(crate::DEFAULT_GROUP)
            .to_string();
        let enabled = v.get("enabled").and_then(Value::as_bool).unwrap_or(true);
        LegadoValidation {
            format: "native",
            name,
            group,
            enabled,
            errors: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// 对外入口：按 format 分发，Legado 与原生并存
// ---------------------------------------------------------------------------

/// 按书源 `format` 分发搜索。
///
/// `format` 为 `"legado"` 时走 Legado 执行器（需要原始 JSON，因为原生 [`BookSource`]
/// 会丢掉 `ruleSearch` 等字段），否则走原生 [`crate::search`]。
pub fn search_dispatch(
    source: &crate::BookSource,
    legado_json: Option<&Value>,
    keyword: &str,
    page: u64,
) -> Result<Vec<crate::SearchResult>, ScrapeError> {
    if let Some(v) = legado_json {
        if v.get("bookSourceUrl").is_some() || v.get("ruleSearch").is_some() {
            return source::search_legado(v, keyword, page);
        }
    }
    crate::search(source, keyword, page)
}

/// 按书源 `format` 分发详情抓取。
pub fn book_info_dispatch(
    source: &crate::BookSource,
    legado_json: Option<&Value>,
    book_url: &str,
) -> Result<crate::BookInfo, ScrapeError> {
    if let Some(v) = legado_json {
        if v.get("bookSourceUrl").is_some() || v.get("ruleSearch").is_some() {
            return source::book_info_legado(v, book_url);
        }
    }
    crate::book_info(source, book_url)
}

/// 按书源 `format` 分发目录抓取。
pub fn toc_dispatch(
    source: &crate::BookSource,
    legado_json: Option<&Value>,
    book_url: &str,
) -> Result<Vec<crate::Chapter>, ScrapeError> {
    if let Some(v) = legado_json {
        if v.get("bookSourceUrl").is_some() || v.get("ruleSearch").is_some() {
            return source::toc_legado(v, book_url);
        }
    }
    crate::toc(source, book_url)
}

/// 按书源 `format` 分发正文抓取。
pub fn content_dispatch(
    source: &crate::BookSource,
    legado_json: Option<&Value>,
    chapter_url: &str,
    book_url: &str,
) -> Result<crate::ContentResult, ScrapeError> {
    if let Some(v) = legado_json {
        if v.get("bookSourceUrl").is_some() || v.get("ruleSearch").is_some() {
            return source::content_legado(v, chapter_url, book_url);
        }
    }
    crate::content(source, chapter_url, book_url)
}
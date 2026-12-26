//! 规则引擎：CSS / 正则 / JSON 规则、URL 模板、HTML 实体解码、纯函数求值。
//!
//! 规则串约定（与 `docs/DESIGN.md` §5.1 对齐）：
//! - `css:选择器@text`（默认 `@text`）、`css:选择器@html`、`css:选择器@outerHtml`、
//!   `css:选择器@<属性名>`（如 `@href` / `@src` / `@data-src`）；`css:` 前缀可省略；
//! - `@text` / `@html` / `@href` 也可省略选择器，表示“当前节点”（列表项节点或整页）；
//! - `regex:模式` 取第一个匹配（有捕获组 1 取组 1，否则取整个匹配）；
//! - `模式##替换`（也可写 `regex:模式##替换`）对输入做全文替换，`$1` 回填捕获组；
//! - `json:a.b[0].c` 取 JSON 字段；列表项本身就是 JSON 时，字段规则可省略 `json:` 前缀；
//! - 多个候选规则用 `||` 分隔，依次尝试，返回第一个非空结果；
//! - 文本结果做 HTML 实体解码与连续空白压缩；`@html` / `@outerHtml` 保留原始标记，
//!   供正文净化步骤处理；
//! - 对 `href` / `src` / `data-src` 等 URL 属性，按当前页面地址解析为绝对地址。
//!
//! URL 模板规则（`search.url` / `book.url` / `toc.url` / `content.url`）：
//! - 变量：`{{base}}`、`{{key}}`、`{{page}}`、`{{book_url}}`、`{{chapter_url}}`、`{{url}}`；
//! - `{{key}}` 自动做 UTF-8 URL 编码；
//! - `{{base}}` 自动去掉末尾 `/`；若它后面紧跟的是绝对地址（如 `{{base}}{{book_url}}`
//!   而 `book_url` 已经解析为 `https://...`），则自动省略重复的 base；
//! - 模板展开后再按锚点地址解析为绝对 URL。

use crate::error::ScrapeError;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// URL 模板中允许的变量名。
pub const TEMPLATE_VARS: &[&str] = &[
    "base",
    "key",
    "page",
    "book_url",
    "chapter_url",
    "url",
];

static TEMPLATE_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{([^{}]*)\}\}").expect("模板正则编译失败"));

static URL_ATTRS: &[&str] = &[
    "href",
    "src",
    "data-src",
    "data-original",
    "data-url",
    "data-href",
    "data-lazy-src",
    "poster",
    "action",
    "cite",
];

// ---------------------------------------------------------------------------
// 文本工具
// ---------------------------------------------------------------------------

/// 连续空白压成一个空格并 `trim`（与 PORT_CONTRACT 公共约定的 `clean_text` 一致）。
pub fn clean_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 解码常见 HTML 命名实体与数字实体（`&#123;` / `&#x1F;`）。
///
/// 未知或非法实体保持原样，避免丢数据。DOM 解析出来的文本/属性已由 HTML 解析器解码，
/// 本函数主要用于 `regex:` / `json:` 命中的原始字符串。
pub fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let rest = &input[i..];
        if let Some(after_amp) = rest.strip_prefix('&') {
            if let Some(semi) = after_amp.find(';') {
                let entity = &after_amp[..semi];
                if entity.len() <= 32 {
                    if let Some(decoded) = decode_one_entity(entity) {
                        out.push_str(&decoded);
                        i += 1 + semi + 1;
                        continue;
                    }
                }
            }
        }
        let ch = rest.chars().next().expect("非空切片");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_one_entity(entity: &str) -> Option<String> {
    if entity.is_empty() {
        return None;
    }
    if let Some(num) = entity.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        // 排除 0 与代理区
        if code == 0 {
            return None;
        }
        return char::from_u32(code).map(|c| c.to_string());
    }
    let lower = entity.to_ascii_lowercase();
    let ch = match lower.as_str() {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{00A0}',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "middot" => '·',
        "bull" => '•',
        "times" => '×',
        "divide" => '÷',
        "laquo" => '«',
        "raquo" => '»',
        "larr" => '←',
        "uarr" => '↑',
        "rarr" => '→',
        "darr" => '↓',
        "yen" => '¥',
        "euro" => '€',
        "pound" => '£',
        "cent" => '¢',
        "deg" => '°',
        "plusmn" => '±',
        "sect" => '§',
        "para" => '¶',
        "frac12" => '½',
        "frac14" => '¼',
        "frac34" => '¾',
        "sup2" => '²',
        "sup3" => '³',
        "micro" => 'µ',
        _ => return None,
    };
    Some(ch.to_string())
}

fn finish_raw_text(raw: &str) -> String {
    clean_text(&decode_entities(raw))
}

// ---------------------------------------------------------------------------
// URL 工具
// ---------------------------------------------------------------------------

/// 把 `target` 相对 `base` 解析成绝对 URL。
///
/// - `target` 为空返回空串；
/// - `javascript:` / `mailto:` / `tel:` / `data:` 与页内锚点 `#...` 原样返回；
/// - 已经是 `http://` / `https://` 的原样返回（不做多余规范化）；
/// - 其余用 `url::Url::join` 解析；解析失败原样返回。
pub fn resolve_url(base: &str, target: &str) -> String {
    let target = target.trim();
    if target.is_empty() {
        return String::new();
    }
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return target.to_string();
    }
    if lower.starts_with("javascript:")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
        || lower.starts_with("data:")
        || target.starts_with('#')
    {
        return target.to_string();
    }
    if let Ok(base_url) = url::Url::parse(base) {
        if let Ok(joined) = base_url.join(target) {
            return joined.to_string();
        }
    }
    target.to_string()
}

/// 展开 URL 模板变量（不做相对地址解析；需要最终 URL 请用 [`build_url`]）。
///
/// `vars` 里的变量值：`base` 会去掉末尾 `/`；`key` 会做 URL 编码；未知变量保留原样。
pub fn expand_template(template: &str, vars: &BTreeMap<String, String>) -> String {
    enum Part {
        Literal(String),
        Base,
    }
    // 第一阶段：拆成字面量与变量，先把除 base 以外的变量展开。
    let mut parts: Vec<Part> = Vec::new();
    let mut last = 0;
    for cap in TEMPLATE_TOKEN_RE.captures_iter(template) {
        let m = cap.get(0).unwrap();
        if m.start() > last {
            parts.push(Part::Literal(template[last..m.start()].to_string()));
        }
        let name = cap.get(1).map(|g| g.as_str().trim()).unwrap_or("");
        let value = match name {
            "base" => None, // 留到第二阶段处理
            "key" => Some(
                vars.get("key")
                    .map(|v| urlencoding::encode(v).into_owned())
                    .unwrap_or_default(),
            ),
            n if TEMPLATE_VARS.contains(&n) => Some(vars.get(n).cloned().unwrap_or_default()),
            _ => {
                // 未知变量保留原样，方便校验阶段/调试发现
                parts.push(Part::Literal(m.as_str().to_string()));
                last = m.end();
                continue;
            }
        };
        if let Some(v) = value {
            parts.push(Part::Literal(v));
        } else {
            parts.push(Part::Base);
        }
        last = m.end();
    }
    if last < template.len() {
        parts.push(Part::Literal(template[last..].to_string()));
    }

    // 第二阶段：展开 base。若紧跟绝对地址则省略 base。
    let base_raw = vars.get("base").map(|s| s.trim_end_matches('/')).unwrap_or("");
    let mut out = String::with_capacity(template.len() + 32);
    for idx in 0..parts.len() {
        match &parts[idx] {
            Part::Literal(s) => out.push_str(s),
            Part::Base => {
                // 查看后面的展开结果开头
                let mut lookahead = String::new();
                for p in &parts[idx + 1..] {
                    if let Part::Literal(s) = p {
                        lookahead.push_str(s);
                        if lookahead.len() >= 16 {
                            break;
                        }
                    }
                }
                let lower = lookahead.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//") {
                    // 已经是绝对地址，省略 base
                } else {
                    out.push_str(base_raw);
                }
            }
        }
    }
    out
}

/// 展开 URL 模板并按 `anchor` 解析成绝对地址。
pub fn build_url(template: &str, anchor: &str, vars: &BTreeMap<String, String>) -> String {
    let expanded = expand_template(template, vars);
    let expanded = expanded.trim();
    if expanded.is_empty() {
        return String::new();
    }
    let anchor = if anchor.trim().is_empty() {
        vars.get("base").map(|s| s.as_str()).unwrap_or("")
    } else {
        anchor
    };
    resolve_url(anchor, expanded)
}

/// 校验 URL 模板：只允许 [`TEMPLATE_VARS`] 里的变量，且花括号必须成对。
pub fn validate_template_syntax(template: &str) -> Result<(), String> {
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            return Err(format!("模板花括号未闭合: `{template}`"));
        };
        let name = after[..end].trim();
        if name.is_empty() {
            return Err(format!("模板变量名为空: `{template}`"));
        }
        if !TEMPLATE_VARS.contains(&name) {
            return Err(format!(
                "未知模板变量 `{{{{{name}}}}}`（可用：{}）",
                TEMPLATE_VARS.join("、")
            ));
        }
        rest = &after[end + 2..];
    }
    if rest.contains("}}") {
        return Err(format!("模板存在多余的 `}}}}`: `{template}`"));
    }
    Ok(())
}

/// 校验单条规则串（支持 `||` 多候选）的语法。空规则视为合法（由调用方决定是否必填）。
pub fn validate_rule_syntax(rule: &str) -> Result<(), String> {
    for cand in split_candidates(rule) {
        validate_candidate_syntax(cand)?;
    }
    Ok(())
}

/// 校验列表规则（与单条规则基本相同，但空规则不允许）。
pub fn validate_list_rule_syntax(rule: &str) -> Result<(), String> {
    let cands = split_candidates(rule);
    if cands.is_empty() {
        return Err("列表规则不能为空".to_string());
    }
    for cand in cands {
        validate_candidate_syntax(cand)?;
    }
    Ok(())
}

fn validate_candidate_syntax(cand: &str) -> Result<(), String> {
    let cand = cand.trim();
    if cand.is_empty() {
        return Ok(());
    }
    if let Some(body) = strip_prefix_ci(cand, "regex:") {
        return validate_regex_spec(body);
    }
    if let Some(body) = strip_prefix_ci(cand, "css:") {
        let (selector, _attr) = split_css_attr(body);
        if !selector.trim().is_empty() {
            Selector::parse(selector.trim())
                .map_err(|e| format!("CSS 选择器无效 `{selector}`: {e}"))?;
        }
        return Ok(());
    }
    if let Some(body) = strip_prefix_ci(cand, "json:") {
        return validate_json_path(body);
    }
    if cand.contains("##") {
        return validate_regex_spec(cand);
    }
    // 省略 css: 前缀：优先按 CSS 解析；`@text` / `@href` 这类当前节点写法直接合法；
    // 选择器不合法时回退为裸正则（兼容阅读式写法）
    let (selector, _attr) = split_css_attr(cand);
    let selector = selector.trim();
    if selector.is_empty() || Selector::parse(selector).is_ok() {
        return Ok(());
    }
    match Regex::new(cand) {
        Ok(_) => Ok(()),
        Err(e) => Err(format!(
            "既不是合法 CSS 选择器也不是合法正则 `{cand}`: {e}"
        )),
    }
}

fn validate_regex_spec(spec: &str) -> Result<(), String> {
    let pattern = if let Some((pat, _)) = spec.split_once("##") {
        pat
    } else {
        spec
    };
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Err("正则模式不能为空".to_string());
    }
    Regex::new(pattern).map(|_| ()).map_err(|e| format!("正则无效 `{pattern}`: {e}"))
}

fn validate_json_path(path: &str) -> Result<(), String> {
    let p = path.trim();
    if p.is_empty() {
        return Ok(());
    }
    let mut depth = 0i32;
    for ch in p.chars() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth < 0 {
                    return Err(format!("JSON 路径括号不匹配: `{path}`"));
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return Err(format!("JSON 路径括号不匹配: `{path}`"));
    }
    Ok(())
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn split_candidates(rule: &str) -> Vec<&str> {
    rule.split("||")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect()
}

// ---------------------------------------------------------------------------
// 规则求值的内部上下文
// ---------------------------------------------------------------------------

/// 列表项：HTML 片段（CSS/正则列表）或 JSON 值（JSON 列表）。
#[derive(Debug, Clone)]
pub(crate) struct RawItem {
    pub html: String,
    pub json: Option<Value>,
}

/// 规则求值上下文：整页文档或单个列表项。
pub(crate) struct EvalDoc {
    /// 原始 HTML（整页或列表项的 outer HTML / 正则命中段 / JSON 文本）。
    pub raw: String,
    pub doc: Html,
    pub json: Option<Value>,
    /// 当前页面地址，用于解析相对链接。
    pub page_url: String,
    /// 是否为列表项上下文。
    pub is_item: bool,
    /// 是否优先把裸规则当 JSON 路径（JSON 响应 / JSON 列表项）。
    pub prefer_json: bool,
    /// 列表项是 `<tr>` / `<td>` / `<option>` 等需要表格/下拉包装才能被 HTML 解析器保留的标签时，
    /// 记录查找“当前条目根节点”的选择器（如 `tr` / `td` / `option`）。
    pub item_root_selector: Option<&'static str>,
}

impl EvalDoc {
    pub fn document(html: &str, page_url: &str) -> Self {
        let trimmed = html.trim_start();
        let json = if trimmed.starts_with('{') || trimmed.starts_with('[') {
            serde_json::from_str::<Value>(trimmed).ok()
        } else {
            None
        };
        let prefer_json = json.is_some();
        Self {
            raw: html.to_string(),
            doc: Html::parse_document(html),
            json,
            page_url: page_url.to_string(),
            is_item: false,
            prefer_json,
            item_root_selector: None,
        }
    }

    pub fn item(raw_html: &str, json: Option<Value>, page_url: &str) -> Self {
        let prefer_json = json.is_some();
        // 表格行/单元格/下拉项在 body 上下文的片段解析里会被 HTML5 解析器丢掉标签，
        // 这里按标签套上最小包装，保留原始节点结构。
        let trimmed = raw_html.trim_start();
        let (doc, item_root_selector) = match leading_tag(trimmed) {
            Some(tag) if matches!(tag.as_str(), "tr" | "tbody" | "thead" | "tfoot" | "caption") => (
                Html::parse_fragment(&format!("<table><tbody>{raw_html}</tbody></table>")),
                Some(match tag.as_str() {
                    "tr" => "tr",
                    "tbody" => "tbody",
                    "thead" => "thead",
                    "tfoot" => "tfoot",
                    _ => "caption",
                }),
            ),
            Some(tag) if matches!(tag.as_str(), "td" | "th") => (
                Html::parse_fragment(&format!(
                    "<table><tbody><tr>{raw_html}</tr></tbody></table>"
                )),
                Some(if tag == "td" { "td" } else { "th" }),
            ),
            Some(tag) if matches!(tag.as_str(), "option" | "optgroup") => (
                Html::parse_fragment(&format!("<select>{raw_html}</select>")),
                Some(if tag == "option" { "option" } else { "optgroup" }),
            ),
            _ => (Html::parse_fragment(raw_html), None),
        };
        Self {
            raw: raw_html.to_string(),
            doc,
            json,
            page_url: page_url.to_string(),
            is_item: true,
            prefer_json,
            item_root_selector,
        }
    }

    /// 把已有 JSON 值当作文档上下文（离线测试用）。
    pub fn from_json(value: Value) -> Self {
        let raw = value.to_string();
        Self {
            raw: raw.clone(),
            doc: Html::parse_fragment(&raw),
            json: Some(value),
            page_url: String::new(),
            is_item: false,
            prefer_json: true,
            item_root_selector: None,
        }
    }
}

/// 取 HTML 片段开头的标签名（小写）。非标签开头返回 `None`。
fn leading_tag(html: &str) -> Option<String> {
    let rest = html.trim_start().strip_prefix('<')?;
    if rest.starts_with('/') || rest.starts_with('!') || rest.starts_with('?') {
        return None;
    }
    let tag: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == ':')
        .collect();
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_ascii_lowercase())
    }
}

// ---------------------------------------------------------------------------
// 对外纯函数 eval 接口
// ---------------------------------------------------------------------------

/// 在整页 HTML 上求值规则；出错时返回空串（宽松版，便于离线测试/容错）。
pub fn eval(rule: &str, html: &str, base_url: &str) -> String {
    eval_rule(rule, html, base_url).unwrap_or_default()
}

/// 在整页 HTML 上求值规则（严格版）。
pub fn eval_rule(rule: &str, html: &str, base_url: &str) -> Result<String, ScrapeError> {
    let doc = EvalDoc::document(html, base_url);
    eval_field(rule, &doc)
}

/// 在整页 HTML 上求值规则；`json` 非空时允许 `json:` 规则直接读 JSON（响应为 JSON 时自动识别）。
pub fn eval_rule_with_json(
    rule: &str,
    html: &str,
    base_url: &str,
    json: Option<&Value>,
) -> Result<String, ScrapeError> {
    let mut doc = EvalDoc::document(html, base_url);
    if let Some(v) = json {
        doc.json = Some(v.clone());
        doc.prefer_json = true;
    }
    eval_field(rule, &doc)
}

/// 在 JSON 文档上求值规则。
pub fn eval_json(rule: &str, json: &Value) -> Result<String, ScrapeError> {
    let doc = EvalDoc::from_json(json.clone());
    eval_field(rule, &doc)
}

/// 在列表项上下文里求值字段规则（离线测试/自定义解析用）。
pub fn eval_rule_in_item(
    rule: &str,
    item_html: &str,
    page_url: &str,
    json: Option<&Value>,
) -> Result<String, ScrapeError> {
    let doc = EvalDoc::item(item_html, json.cloned(), page_url);
    eval_field(rule, &doc)
}

/// 取列表规则命中的节点集合，返回每个节点的 HTML 片段（JSON 列表返回 JSON 文本）。
pub fn eval_list(rule: &str, html: &str, base_url: &str) -> Vec<String> {
    eval_list_rule(rule, html, base_url).unwrap_or_default()
}

/// 取列表规则命中的节点集合（严格版）。
pub fn eval_list_rule(rule: &str, html: &str, base_url: &str) -> Result<Vec<String>, ScrapeError> {
    let doc = EvalDoc::document(html, base_url);
    let items = extract_items(rule, &doc)?;
    Ok(items.into_iter().map(|i| i.html).collect())
}

/// 在 JSON 文档上执行列表规则，返回各项的 JSON 文本。
pub fn eval_list_json(rule: &str, json: &Value) -> Result<Vec<String>, ScrapeError> {
    let doc = EvalDoc::from_json(json.clone());
    let items = extract_items(rule, &doc)?;
    Ok(items.into_iter().map(|i| i.html).collect())
}

// ---------------------------------------------------------------------------
// 字段规则求值
// ---------------------------------------------------------------------------

pub(crate) fn eval_field(rule: &str, doc: &EvalDoc) -> Result<String, ScrapeError> {
    let cands = split_candidates(rule);
    if cands.is_empty() {
        return Ok(String::new());
    }
    let mut last_err: Option<ScrapeError> = None;
    let mut any_ok = false;
    for cand in cands {
        match eval_candidate(cand, doc) {
            Ok(value) => {
                any_ok = true;
                if !value.trim().is_empty() {
                    return Ok(value);
                }
            }
            Err(e) => last_err = Some(e),
        }
    }
    if !any_ok {
        if let Some(e) = last_err {
            return Err(e);
        }
    }
    Ok(String::new())
}

fn eval_candidate(cand: &str, doc: &EvalDoc) -> Result<String, ScrapeError> {
    let cand = cand.trim();
    if cand.is_empty() {
        return Ok(String::new());
    }

    if let Some(body) = strip_prefix_ci(cand, "regex:") {
        return eval_regex_spec(body, doc);
    }
    if let Some(body) = strip_prefix_ci(cand, "css:") {
        let (selector, attr) = split_css_attr(body);
        return eval_css(selector.trim(), &attr, doc);
    }
    if let Some(path) = strip_prefix_ci(cand, "json:") {
        return eval_json_path(path, doc);
    }
    if cand.contains("##") {
        return eval_regex_replace(cand, doc);
    }
    if doc.prefer_json && !cand.starts_with('@') && !cand.contains('@') {
        return eval_json_path(cand, doc);
    }
    // 默认按 CSS 处理；若选择器不合法则回退为裸正则（兼容阅读式规则）
    let (selector, attr) = split_css_attr(cand);
    let selector = selector.trim();
    if selector.is_empty() {
        return eval_css("", &attr, doc);
    }
    match Selector::parse(selector) {
        Ok(_) => eval_css(selector, &attr, doc),
        Err(selector_err) => {
            match Regex::new(cand) {
                Ok(_) => eval_regex_extract(cand, doc),
                Err(_) => Err(ScrapeError::RuleSyntax(format!(
                    "规则既不是合法 CSS 选择器也不是合法正则 `{cand}`: {selector_err}"
                ))),
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AttrMode {
    Text,
    InnerHtml,
    OuterHtml,
    Attr(String),
}

fn parse_attr_token(token: &str) -> AttrMode {
    match token.to_ascii_lowercase().as_str() {
        "text" | "alltext" | "textall" => AttrMode::Text,
        "html" | "innerhtml" | "inner_html" => AttrMode::InnerHtml,
        "outerhtml" | "outer_html" | "htmlouter" => AttrMode::OuterHtml,
        other => AttrMode::Attr(other.to_string()),
    }
}

fn is_valid_attr_token(token: &str) -> bool {
    let mut chars = token.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == ':')
}

/// 把 `selector@attr` 拆成 `(selector, AttrMode)`。
/// `@` 后的 token 不合法时（例如属性选择器 `a[href*="@"]`）不拆分，整体视为选择器。
fn split_css_attr(body: &str) -> (&str, AttrMode) {
    if let Some((selector, attr)) = body.rsplit_once('@') {
        let attr = attr.trim();
        if is_valid_attr_token(attr) {
            return (selector.trim(), parse_attr_token(attr));
        }
    }
    (body.trim(), AttrMode::Text)
}

fn is_url_attr(attr: &str) -> bool {
    URL_ATTRS.contains(&attr.to_ascii_lowercase().as_str())
}

fn eval_css(selector: &str, attr: &AttrMode, doc: &EvalDoc) -> Result<String, ScrapeError> {
    // 选择器为空：作用于“当前节点”（列表项）或整页（文档）
    if selector.is_empty() {
        return Ok(eval_current_node(attr, doc));
    }
    let sel = Selector::parse(selector)
        .map_err(|e| ScrapeError::RuleSyntax(format!("CSS 选择器无效 `{selector}`: {e}")))?;
    for el in doc.doc.select(&sel) {
        // 列表项重新解析后会多出 html/head/body 包装，跳过包装节点
        if doc.is_item {
            let name = el.value().name();
            if name == "html" || name == "head" || name == "body" {
                continue;
            }
        }
        let extracted = extract_element(el, attr, &doc.page_url);
        if let Some(v) = extracted {
            if !v.trim().is_empty() {
                return Ok(v);
            }
        }
    }
    Ok(String::new())
}

fn item_root(doc: &EvalDoc) -> Option<ElementRef<'_>> {
    let root = doc.doc.root_element();
    if doc.is_item {
        if let Some(sel) = doc.item_root_selector {
            if let Ok(selector) = Selector::parse(sel) {
                if let Some(el) = doc.doc.select(&selector).next() {
                    return Some(el);
                }
            }
        }
        // parse_fragment 的根是隐式 <html>，第一个子元素就是列表项节点
        root.child_elements().next().or(Some(root))
    } else {
        // 整页文档优先取 <body>
        if let Ok(body_sel) = Selector::parse("body") {
            if let Some(body) = root.select(&body_sel).next() {
                return Some(body);
            }
        }
        Some(root)
    }
}

fn eval_current_node(attr: &AttrMode, doc: &EvalDoc) -> String {
    if !doc.is_item {
        // 整页上下文：文本取 body，HTML 返回原始页面
        return match attr {
            AttrMode::Text => {
                let text: String = item_root(doc)
                    .map(|el| el.text().collect::<String>())
                    .unwrap_or_default();
                clean_text(&text)
            }
            AttrMode::InnerHtml | AttrMode::OuterHtml => doc.raw.trim().to_string(),
            AttrMode::Attr(name) => {
                let val = item_root(doc)
                    .and_then(|el| el.attr(name))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                if is_url_attr(name) && !val.is_empty() {
                    resolve_url(&doc.page_url, &val)
                } else {
                    clean_text(&val)
                }
            }
        };
    }

    // 列表项上下文：空选择器 = 当前列表项节点
    let fragment_root = doc.doc.root_element();
    let item_roots: Vec<ElementRef<'_>> = if doc.item_root_selector.is_some() {
        item_root(doc).into_iter().collect()
    } else {
        fragment_root.child_elements().collect()
    };
    if item_roots.is_empty() {
        // 纯文本片段（正则/JSON 取出的字符串）
        return match attr {
            AttrMode::Text => {
                let text: String = fragment_root.text().collect::<String>();
                clean_text(&text)
            }
            AttrMode::InnerHtml | AttrMode::OuterHtml => doc.raw.trim().to_string(),
            AttrMode::Attr(_) => String::new(),
        };
    }
    match attr {
        // 文本取整个片段（单个根节点时等价于根节点文本；多根节点时拼接全部文本）
        AttrMode::Text => {
            let text: String = fragment_root.text().collect::<String>();
            clean_text(&text)
        }
        // 多根节点片段直接返回原始片段，避免只取到第一个节点
        AttrMode::InnerHtml | AttrMode::OuterHtml if item_roots.len() > 1 => {
            doc.raw.trim().to_string()
        }
        _ => match item_roots
            .first()
            .and_then(|el| extract_element(*el, attr, &doc.page_url))
        {
            Some(v) if !v.trim().is_empty() => v,
            _ => String::new(),
        },
    }
}

fn extract_element(el: ElementRef<'_>, attr: &AttrMode, page_url: &str) -> Option<String> {
    match attr {
        AttrMode::Text => {
            let text: String = el.text().collect::<String>();
            let clean = clean_text(&text);
            if clean.is_empty() {
                None
            } else {
                Some(clean)
            }
        }
        AttrMode::InnerHtml => {
            let html = el.inner_html();
            let trimmed = html.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        AttrMode::OuterHtml => {
            let html = el.html();
            let trimmed = html.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        AttrMode::Attr(name) => {
            let raw = el.attr(name)?.trim();
            if raw.is_empty() {
                return None;
            }
            if is_url_attr(name) {
                Some(resolve_url(page_url, raw))
            } else {
                let v = clean_text(raw);
                if v.is_empty() {
                    None
                } else {
                    Some(v)
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 正则规则
// ---------------------------------------------------------------------------

fn regex_input(doc: &EvalDoc) -> &str {
    doc.raw.as_str()
}

fn eval_regex_spec(spec: &str, doc: &EvalDoc) -> Result<String, ScrapeError> {
    if let Some((pattern, replacement)) = spec.split_once("##") {
        eval_regex_replace_parts(pattern, replacement, doc)
    } else {
        eval_regex_extract(spec, doc)
    }
}

fn eval_regex_extract(pattern: &str, doc: &EvalDoc) -> Result<String, ScrapeError> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Ok(String::new());
    }
    let re = Regex::new(pattern)
        .map_err(|e| ScrapeError::Regex(format!("正则无效 `{pattern}`: {e}")))?;
    let input = regex_input(doc);
    let Some(caps) = re.captures(input) else {
        return Ok(String::new());
    };
    let matched = if re.captures_len() > 1 {
        caps.get(1)
            .map(|m| m.as_str())
            .unwrap_or_else(|| caps.get(0).map(|m| m.as_str()).unwrap_or(""))
    } else {
        caps.get(0).map(|m| m.as_str()).unwrap_or("")
    };
    Ok(finish_raw_text(matched))
}

fn eval_regex_replace(spec: &str, doc: &EvalDoc) -> Result<String, ScrapeError> {
    let (pattern, replacement) = spec
        .split_once("##")
        .ok_or_else(|| ScrapeError::Regex(format!("替换规则缺少 ##: `{spec}`")))?;
    eval_regex_replace_parts(pattern, replacement, doc)
}

fn eval_regex_replace_parts(
    pattern: &str,
    replacement: &str,
    doc: &EvalDoc,
) -> Result<String, ScrapeError> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Err(ScrapeError::Regex("正则模式不能为空".to_string()));
    }
    let re = Regex::new(pattern)
        .map_err(|e| ScrapeError::Regex(format!("正则无效 `{pattern}`: {e}")))?;
    let input = regex_input(doc);
    if !re.is_match(input) {
        // 未命中返回空串，避免把整页 HTML 当字段值
        return Ok(String::new());
    }
    let replaced = re.replace_all(input, replacement);
    Ok(finish_raw_text(&replaced))
}

// ---------------------------------------------------------------------------
// JSON 规则
// ---------------------------------------------------------------------------

fn parse_json_path(path: &str) -> Vec<String> {
    let p = path.trim();
    let p = p.strip_prefix('$').unwrap_or(p);
    let p = p.strip_prefix("@.").unwrap_or(p);
    let p = p.strip_prefix('@').unwrap_or(p);
    let p = p.strip_prefix('.').unwrap_or(p);
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut chars = p.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '.' => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            '[' => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
                let mut inside = String::new();
                for ch in chars.by_ref() {
                    if ch == ']' {
                        break;
                    }
                    inside.push(ch);
                }
                let inside = inside
                    .trim()
                    .trim_matches(|c| c == '"' || c == '\'')
                    .trim();
                if !inside.is_empty() {
                    tokens.push(inside.to_string());
                }
            }
            ']' => {}
            _ => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn json_at<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let tokens = parse_json_path(path);
    let mut value = root;
    for tok in tokens {
        match value {
            Value::Object(map) => {
                value = map.get(&tok)?;
            }
            Value::Array(arr) => {
                let idx: usize = tok.parse().ok()?;
                value = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(value)
}

fn json_value_to_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(value).unwrap_or_default(),
    }
}

fn eval_json_path(path: &str, doc: &EvalDoc) -> Result<String, ScrapeError> {
    let Some(root) = doc.json.as_ref() else {
        return Ok(String::new());
    };
    let Some(value) = json_at(root, path) else {
        return Ok(String::new());
    };
    Ok(finish_raw_text(&json_value_to_text(value)))
}

// ---------------------------------------------------------------------------
// 列表规则
// ---------------------------------------------------------------------------

/// 取列表规则命中的条目（内部使用）。
pub(crate) fn extract_items(rule: &str, doc: &EvalDoc) -> Result<Vec<RawItem>, ScrapeError> {
    let cands = split_candidates(rule);
    if cands.is_empty() {
        return Ok(Vec::new());
    }
    let mut last_err: Option<ScrapeError> = None;
    let mut any_ok = false;
    for cand in cands {
        match extract_items_candidate(cand, doc) {
            Ok(items) => {
                any_ok = true;
                if !items.is_empty() {
                    return Ok(items);
                }
            }
            Err(e) => last_err = Some(e),
        }
    }
    if !any_ok {
        if let Some(e) = last_err {
            return Err(e);
        }
    }
    Ok(Vec::new())
}

fn extract_items_candidate(cand: &str, doc: &EvalDoc) -> Result<Vec<RawItem>, ScrapeError> {
    if let Some(body) = strip_prefix_ci(cand, "regex:") {
        return extract_items_regex(body, doc);
    }
    if let Some(body) = strip_prefix_ci(cand, "css:") {
        return extract_items_css(body.trim(), doc);
    }
    if let Some(path) = strip_prefix_ci(cand, "json:") {
        return extract_items_json(path, doc);
    }
    if cand.contains("##") {
        return extract_items_regex(cand, doc);
    }
    if doc.prefer_json {
        return extract_items_json(cand, doc);
    }
    extract_items_css(cand, doc)
}

fn extract_items_css(selector: &str, doc: &EvalDoc) -> Result<Vec<RawItem>, ScrapeError> {
    let sel = Selector::parse(selector)
        .map_err(|e| ScrapeError::RuleSyntax(format!("CSS 选择器无效 `{selector}`: {e}")))?;
    let mut items = Vec::new();
    for el in doc.doc.select(&sel) {
        let html = el.html();
        if !html.trim().is_empty() {
            items.push(RawItem {
                html,
                json: None,
            });
        }
    }
    Ok(items)
}

fn extract_items_regex(spec: &str, doc: &EvalDoc) -> Result<Vec<RawItem>, ScrapeError> {
    // 列表正则中 `##...` 不参与替换，只取 `##` 前的匹配模式
    let pattern = spec.split_once("##").map(|(p, _)| p).unwrap_or(spec).trim();
    if pattern.is_empty() {
        return Err(ScrapeError::Regex("列表正则模式不能为空".to_string()));
    }
    let re = Regex::new(pattern)
        .map_err(|e| ScrapeError::Regex(format!("列表正则无效 `{pattern}`: {e}")))?;
    let input = regex_input(doc);
    let mut items = Vec::new();
    if re.captures_len() > 1 {
        for caps in re.captures_iter(input) {
            let matched = caps
                .get(1)
                .or_else(|| caps.get(0))
                .map(|m| m.as_str())
                .unwrap_or("");
            if !matched.trim().is_empty() {
                items.push(RawItem {
                    html: matched.to_string(),
                    json: None,
                });
            }
        }
    } else {
        for m in re.find_iter(input) {
            let matched = m.as_str();
            if !matched.trim().is_empty() {
                items.push(RawItem {
                    html: matched.to_string(),
                    json: None,
                });
            }
        }
    }
    Ok(items)
}

fn extract_items_json(path: &str, doc: &EvalDoc) -> Result<Vec<RawItem>, ScrapeError> {
    let Some(root) = doc.json.as_ref() else {
        return Ok(Vec::new());
    };
    let Some(value) = json_at(root, path) else {
        return Ok(Vec::new());
    };
    let mut items = Vec::new();
    match value {
        Value::Array(arr) => {
            for v in arr {
                items.push(RawItem {
                    html: json_value_to_text(v),
                    json: Some(v.clone()),
                });
            }
        }
        Value::Null => {}
        other => {
            items.push(RawItem {
                html: json_value_to_text(other),
                json: Some(other.clone()),
            });
        }
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn clean_text_and_entities() {
        assert_eq!(clean_text("  斗破 \n\t 苍穹  "), "斗破 苍穹");
        assert_eq!(decode_entities("A&amp;B &lt;x&gt; &#20013;&#x6587; &quot;q&quot; &unknown;"), "A&B <x> 中文 \"q\" &unknown;");
        assert_eq!(clean_text(&decode_entities("a&nbsp;&nbsp;b")), "a b");
    }

    #[test]
    fn css_text_default_prefix_and_attrs() {
        let html = r#"<div class="book"><h3><a href="/book/1">  斗破 &amp; 苍穹 </a></h3><img data-src="/img/1.jpg"><span class="author">天蚕土豆</span></div>"#;
        let base = "https://example.com/list?q=x";
        assert_eq!(eval("h3 a", html, base), "斗破 & 苍穹");
        assert_eq!(eval("css:h3 a@text", html, base), "斗破 & 苍穹");
        assert_eq!(eval("css:h3 a@href", html, base), "https://example.com/book/1");
        assert_eq!(eval("css:img@data-src", html, base), "https://example.com/img/1.jpg");
        assert_eq!(eval(".author", html, base), "天蚕土豆");
        assert_eq!(eval("css:span@class", html, base), "author");
        assert!(eval("css:.missing", html, base).is_empty());
    }

    #[test]
    fn css_html_and_outer_html() {
        let html = r#"<div id="content"><p>第一段</p><p>第<b>二</b>段</p></div>"#;
        assert_eq!(
            eval("css:#content@html", html, "https://e.com"),
            "<p>第一段</p><p>第<b>二</b>段</p>"
        );
        assert!(eval("css:#content@outerHtml", html, "https://e.com").starts_with("<div id=\"content\">"));
        assert_eq!(eval("#content@text", html, "https://e.com"), "第一段第二段");
    }

    #[test]
    fn css_attr_containing_at_selector() {
        let html = r#"<a href="/u/@alice">主页</a>"#;
        assert_eq!(
            eval(r#"css:a[href*="@alice"]@href"#, html, "https://e.com/"),
            "https://e.com/u/@alice"
        );
    }

    #[test]
    fn multi_candidates_first_non_empty() {
        let html = r#"<div class="a"></div><div class="b">内容</div>"#;
        assert_eq!(eval("css:.a@text || css:.b@text", html, "https://e.com"), "内容");
        assert_eq!(eval("css:.b@text||css:.a@text", html, "https://e.com"), "内容");
        assert_eq!(eval("css:.x@text || css:.y@text", html, "https://e.com"), "");
    }

    #[test]
    fn regex_extract_and_replace() {
        let html = r#"<div>作者：张三</div><span>字数：100</span>"#;
        assert_eq!(eval("regex:作者：(\\S+?)<", html, "https://e.com"), "张三");
        assert_eq!(eval("regex:(\\d+)", html, "https://e.com"), "100");
        assert_eq!(
            eval(r#"regex:作者：(\S+?)##$1"#, html, "https://e.com"),
            r#"<div>张三</div><span>字数：100</span>"#
        );
        assert_eq!(
            eval(r#"regex:<[^>]+>##"#, r#"<b>粗体</b><i>斜体</i>"#, "https://e.com"),
            "粗体斜体"
        );
        // 未命中替换规则返回空串
        assert_eq!(eval("regex:不存在##x", html, "https://e.com"), "");
    }

    #[test]
    fn json_rules_paths_and_arrays() {
        let v = json!({
            "code": 0,
            "data": {
                "list": [
                    {"name": "书一", "author": "作者甲", "tags": ["玄幻", "热血"]},
                    {"name": "书二", "author": "作者乙"}
                ],
                "total": 2
            }
        });
        assert_eq!(eval_json("json:data.list[0].name", &v).unwrap(), "书一");
        assert_eq!(eval_json("json:data.list.1.author", &v).unwrap(), "作者乙");
        assert_eq!(eval_json("$.data.total", &v).unwrap(), "2");
        assert_eq!(eval_json("json:data.list[0].tags", &v).unwrap(), r#"["玄幻","热血"]"#);
        assert_eq!(eval_json("json:data.missing", &v).unwrap(), "");
        // 列表项上下文：相对路径 + 裸路径
        let item = &v["data"]["list"][0];
        assert_eq!(eval_rule_in_item("name", "", "https://e.com", Some(item)).unwrap(), "书一");
        assert_eq!(eval_rule_in_item("json:author", "", "https://e.com", Some(item)).unwrap(), "作者甲");
        // eval_rule 会自动识别 JSON 响应体，裸路径也按 JSON 处理
        let raw_json = r#"{"data":{"list":[{"name":"甲"},{"name":"乙"}]}}"#;
        assert_eq!(eval_rule("json:data.list[1].name", raw_json, "").unwrap(), "乙");
        assert_eq!(eval("data.list[0].name", raw_json, ""), "甲");
    }

    #[test]
    fn json_list_items_and_bare_fields() {
        let body = r#"{"data":{"books":[{"title":"甲","url":"/b/1"},{"title":"乙","url":"/b/2"}]}}"#;
        let items = eval_list_rule("json:data.books", body, "https://e.com/search").unwrap();
        assert_eq!(items.len(), 2);
        let doc = EvalDoc::document(body, "https://e.com/search");
        let raw = extract_items("json:data.books", &doc).unwrap();
        let first = EvalDoc::item(&raw[0].html, raw[0].json.clone(), "https://e.com/search");
        assert_eq!(eval_field("title", &first).unwrap(), "甲");
        assert_eq!(
            eval_field("css:@href || json:url", &first).unwrap(),
            "/b/1"
        );
    }

    #[test]
    fn list_rules_css_regex_json() {
        let html = r#"<ul class="books">
            <li><a href="/book/1"><b>书一</b></a><span class="author">甲</span></li>
            <li><a href="/book/2"><b>书二</b></a><span class="author">乙</span></li>
        </ul>"#;
        let list = eval_list_rule("css:.books li", html, "https://e.com/list").unwrap();
        assert_eq!(list.len(), 2);
        let item_doc = EvalDoc::item(&list[0], None, "https://e.com/list");
        assert_eq!(eval_field("css:a@href", &item_doc).unwrap(), "https://e.com/book/1");
        // 列表项根节点就是 <a> 时，空选择器 @href 要能取到它自己的属性
        assert_eq!(eval_field("css:b@text", &item_doc).unwrap(), "书一");
        assert_eq!(eval_field("author || css:.author@text", &item_doc).unwrap(), "甲");
        assert_eq!(eval_field("@href", &item_doc).unwrap(), ""); // 根节点是 li，不是 a

        let list_html = r#"<li><a href="/c/1">第一章</a></li><li><a href="/c/2">第二章</a></li>"#;
        let items = eval_list_rule("regex:<li>(.*?)</li>", list_html, "https://e.com").unwrap();
        assert_eq!(items.len(), 2);
        let d = EvalDoc::item(&items[0], None, "https://e.com");
        assert_eq!(eval_field("css:@text", &d).unwrap(), "第一章");
        assert_eq!(eval_field("css:@href", &d).unwrap(), "https://e.com/c/1");
    }

    #[test]
    fn list_regex_without_groups() {
        let html = r#"<li class="i">A</li><li class="i">B</li>"#;
        // 无捕获组时整段匹配
        let items = eval_list_rule(r#"regex:<li class="i">[^<]*</li>"#, html, "https://e.com").unwrap();
        assert_eq!(
            items,
            vec![
                r#"<li class="i">A</li>"#.to_string(),
                r#"<li class="i">B</li>"#.to_string()
            ]
        );
        // 有捕获组时取第 1 组
        let items = eval_list_rule(r"regex:<li[^>]*>(.*?)</li>", html, "https://e.com").unwrap();
        assert_eq!(items, vec!["A".to_string(), "B".to_string()]);
    }

    #[test]
    fn url_templates_and_resolution() {
        let mut vars = BTreeMap::new();
        vars.insert("base".to_string(), "https://example.com/".to_string());
        vars.insert("key".to_string(), "斗破 苍穹".to_string());
        vars.insert("page".to_string(), "2".to_string());
        vars.insert("book_url".to_string(), "/book/9".to_string());
        vars.insert("chapter_url".to_string(), "/ch/3".to_string());
        vars.insert("url".to_string(), "https://other.com/x".to_string());

        assert_eq!(
            expand_template("{{base}}/search?q={{key}}&page={{page}}", &vars),
            "https://example.com/search?q=%E6%96%97%E7%A0%B4%20%E8%8B%8D%E7%A9%B9&page=2"
        );
        assert_eq!(
            expand_template("{{base}}{{book_url}}", &vars),
            "https://example.com/book/9"
        );
        // book_url 已经是绝对地址时，{{base}} 不重复拼接
        let mut vars2 = vars.clone();
        vars2.insert("book_url".to_string(), "https://example.com/book/9".to_string());
        assert_eq!(
            expand_template("{{base}}{{book_url}}", &vars2),
            "https://example.com/book/9"
        );
        assert_eq!(
            expand_template("{{base}}/goto?to={{url}}", &vars),
            "https://example.com/goto?to=https://other.com/x"
        );
        assert_eq!(
            build_url("{{book_url}}", "https://example.com/list", &vars),
            "https://example.com/book/9"
        );
        assert_eq!(
            build_url("?id={{page}}", "https://example.com/book/9", &vars),
            "https://example.com/book/9?id=2"
        );
        assert_eq!(resolve_url("https://e.com/a/b", "../c"), "https://e.com/c");
        assert_eq!(resolve_url("https://e.com/a", "//cdn.e.com/x.js"), "https://cdn.e.com/x.js");
        assert_eq!(resolve_url("https://e.com/a", "javascript:void(0)"), "javascript:void(0)");
        assert_eq!(resolve_url("https://e.com/a", "#top"), "#top");
    }

    #[test]
    fn table_row_items_keep_cell_structure() {
        let html = r#"<table>
            <tr class="row"><td class="name"><a href="/b/9">表格书</a></td><td class="author">某某</td></tr>
            <tr class="row"><td class="name"><a href="/b/10">第二本</a></td><td class="author">另一人</td></tr>
        </table>"#;
        let items = eval_list_rule("css:tr.row", html, "https://e.com/rank").unwrap();
        assert_eq!(items.len(), 2);
        let d = EvalDoc::item(&items[0], None, "https://e.com/rank");
        assert_eq!(eval_field("css:td.name a@text", &d).unwrap(), "表格书");
        assert_eq!(eval_field("css:td.author@text", &d).unwrap(), "某某");
        assert_eq!(eval_field("css:td.name a@href", &d).unwrap(), "https://e.com/b/9");
        assert_eq!(eval_field("css:@text", &d).unwrap(), "表格书某某");

        // 单元格本身作为列表项：空选择器要指向 td 自己
        let cells = eval_list_rule("css:td.author", html, "https://e.com/rank").unwrap();
        assert_eq!(cells.len(), 2);
        let c = EvalDoc::item(&cells[0], None, "https://e.com/rank");
        assert_eq!(eval_field("@text", &c).unwrap(), "某某");
        let html_cell = eval_list_rule("css:td.name a", html, "https://e.com/rank").unwrap();
        let a = EvalDoc::item(&html_cell[0], None, "https://e.com/rank");
        assert_eq!(eval_field("@href", &a).unwrap(), "https://e.com/b/9");
        assert_eq!(eval_field("@text", &a).unwrap(), "表格书");
    }

    #[test]
    fn validation_helpers() {
        assert!(validate_template_syntax("{{base}}/s?q={{key}}").is_ok());
        assert!(validate_template_syntax("{{base}}/s/{{unknown}}").is_err());
        assert!(validate_template_syntax("{{base}}/s/{{key").is_err());
        assert!(validate_rule_syntax("css:.a@text || css:a@href").is_ok());
        assert!(validate_rule_syntax("regex:abc##$1").is_ok());
        assert!(validate_rule_syntax("regex:([a-z").is_err());
        assert!(validate_rule_syntax("css:div >").is_err());
        assert!(validate_rule_syntax("json:a.b[0]").is_ok());
        assert!(validate_rule_syntax("json:a[0").is_err());
        assert!(validate_list_rule_syntax("").is_err());
    }
}

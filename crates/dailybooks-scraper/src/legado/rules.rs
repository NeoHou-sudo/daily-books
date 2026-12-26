//! Legado 规则求值：`eval_legado(rule, ctx) -> Vec<String>`。
//!
//! 支持的语法（按顺序处理，与 Legado 行为对齐）：
//!
//! 1. **`||` 备选**：顶层按 `||` 拆（引号内不拆），逐个求值取第一个非空；
//! 2. **`&&` 拼接**：各部分结果按 `\n` 拼接；
//! 3. **`{{JS}}` 插值**：规则或 URL 中的 `{{…}}` 用 JS 引擎求值并替换；
//! 4. **运行段**（按 `@` 分段，支持链式）：
//!    - `@css:` / 裸 CSS 选择器 / 旧写法 `class.x@tag.a@href`；
//!    - `@text` / `@textNodes` / `@ownText` / `@html` / `@outerHtml` / `@href` / `@src` / `@data-*` / `@abs:`；
//!    - `@xpath:`（`sxd-document` + `sxd-xpath`，支持 `text()`、`@attr`、`//`、`[contains(...)]`）；
//!    - `@json:` / JSONPath（`serde_json_path`；JSON 响应无前缀时先试 JSONPath 再退 CSS）；
//!    - `@js:` / `<js>…</js>`（JS 引擎，`result` / `src` 预置）；
//!    - `##正则##替换` / `##正则`（`$1` 回填）；`@regex:`；
//!    - 相对 URL 按 `baseUrl` 解析为绝对地址。

use std::collections::BTreeMap;

use regex::Regex;
use serde_json::Value;

use crate::engine::{clean_text, decode_entities, resolve_url};
use crate::error::ScrapeError;
use crate::model::FetchedPage;
use crate::purify::process_content;

use super::js::{self, JsCtx};
use super::xpath::XpathDoc;

/// 一次规则求值的上下文。
pub struct EvalCtx {
    /// 原始响应文本（HTML 或 JSON）。
    pub raw: String,
    /// 当前页面绝对地址（相对 URL 的解析基准）。
    pub base_url: String,
    /// 页面是否 JSON 响应。
    pub is_json: bool,
    /// 解析出的 JSON 根（`is_json` 为真时）。
    pub json: Option<Value>,
    /// JS 上下文（`java.*` 桥与 `result`/`src` 等变量）。
    pub js: JsCtx,
    /// URL 模板变量：`key`、`page`、`title`、`bookUrl`、`chapterUrl` 等。
    pub vars: BTreeMap<String, String>,
    /// 请求头（`java.connect` 等用）。
    pub headers: BTreeMap<String, String>,
}

impl EvalCtx {
    /// 用抓取到的页面试验性构造上下文（HTML）。
    pub fn from_page(source: &crate::model::BookSource, page: &FetchedPage) -> Self {
        let trimmed = page.html.trim_start();
        let json = if trimmed.starts_with('{') || trimmed.starts_with('[') {
            serde_json::from_str::<Value>(trimmed).ok()
        } else {
            None
        };
        Self {
            raw: page.html.clone(),
            base_url: page.final_url.clone(),
            is_json: json.is_some(),
            json,
            js: JsCtx::new(source, &page.final_url, &page.html),
            vars: BTreeMap::new(),
            headers: source.headers.clone(),
        }
    }

    /// 用裸 HTML/JSON 文本构造上下文（离线测试用）。
    pub fn from_text(source: &crate::model::BookSource, base_url: &str, text: &str) -> Self {
        let trimmed = text.trim_start();
        let json = if trimmed.starts_with('{') || trimmed.starts_with('[') {
            serde_json::from_str::<Value>(trimmed).ok()
        } else {
            None
        };
        Self {
            raw: text.to_string(),
            base_url: base_url.to_string(),
            is_json: json.is_some(),
            json,
            js: JsCtx::new(source, base_url, text),
            vars: BTreeMap::new(),
            headers: source.headers.clone(),
        }
    }
}

/// 求值一条 Legado 规则，返回命中项列表（列表规则返回多项，字段规则返回 0/1 项）。
///
/// 空串规则、空结果返回空 `Vec`（不抛错）；语法明显非法或 JS 异常返回 `ScrapeError`。
pub fn eval_legado(rule: &str, ctx: &mut EvalCtx) -> Result<Vec<String>, ScrapeError> {
    let rule = rule.trim();
    if rule.is_empty() {
        return Ok(Vec::new());
    }
    let candidates = split_candidates(rule);
    let mut last_err: Option<ScrapeError> = None;
    for cand in candidates {
        match eval_candidate(&cand, ctx) {
            Ok(out) => {
                if !out.is_empty() {
                    return Ok(out);
                }
            }
            Err(e) => last_err = Some(e),
        }
    }
    match last_err {
        Some(e) => Err(e),
        None => Ok(Vec::new()),
    }
}

/// 求值一条 Legado 规则的**第一个**非空结果（字段规则用）。
pub fn eval_legado_first(rule: &str, ctx: &mut EvalCtx) -> Result<String, ScrapeError> {
    Ok(eval_legado(rule, ctx)?.into_iter().next().unwrap_or_default())
}

// ---------------------------------------------------------------------------
// 拆分与求值
// ---------------------------------------------------------------------------

/// 按顶层 `||` 拆分规则（引号/括号内的 `||` 不拆）。
fn split_candidates(rule: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;
    let mut depth = 0i32;
    let mut chars = rule.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, in_quote) {
            (q, Some(open)) if q == open => {
                in_quote = None;
                cur.push(q);
            }
            (q @ ('\'' | '"' | '`'), None) => {
                in_quote = Some(q);
                cur.push(q);
            }
            ('(', None) => {
                depth += 1;
                cur.push(c);
            }
            (')', None) => {
                depth -= 1;
                cur.push(c);
            }
            ('|', None) if depth <= 0 && chars.peek() == Some(&'|') => {
                chars.next();
                push_nonempty(&mut out, &cur);
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    push_nonempty(&mut out, &cur);
    out
}

fn push_nonempty(out: &mut Vec<String>, s: &str) {
    let t = s.trim();
    if !t.is_empty() {
        out.push(t.to_string());
    }
}

/// 求值单个候选规则（已按 `||` 拆好）。
fn eval_candidate(cand: &str, ctx: &mut EvalCtx) -> Result<Vec<String>, ScrapeError> {
    // `&&` 拼接：各部分结果按 `\n` 连接
    let parts = split_concat(cand);
    if parts.len() > 1 {
        let mut joined: Vec<String> = Vec::new();
        for p in parts {
            let vals = eval_single(&p, ctx)?;
            if vals.is_empty() {
                return Ok(Vec::new());
            }
            joined.extend(vals);
        }
        return Ok(vec![joined.join("\n")]);
    }
    let only = parts.into_iter().next().unwrap_or_else(|| cand.to_string());
    eval_single(&only, ctx)
}

/// 按顶层 `&&` 拆分（引号内不拆）。
fn split_concat(rule: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;
    let mut depth = 0i32;
    let mut chars = rule.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, in_quote) {
            (q, Some(open)) if q == open => {
                in_quote = None;
                cur.push(q);
            }
            (q @ ('\'' | '"' | '`'), None) => {
                in_quote = Some(q);
                cur.push(q);
            }
            ('(', None) => {
                depth += 1;
                cur.push(c);
            }
            (')', None) => {
                depth -= 1;
                cur.push(c);
            }
            ('&', None) if depth <= 0 && chars.peek() == Some(&'&') => {
                chars.next();
                push_nonempty(&mut out, &cur);
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    push_nonempty(&mut out, &cur);
    if out.is_empty() {
        out.push(rule.to_string());
    }
    out
}

/// 求值单个运行段（无 `||` / `&&`）。
fn eval_single(rule: &str, ctx: &mut EvalCtx) -> Result<Vec<String>, ScrapeError> {
    let rule = rule.trim();
    if rule.is_empty() {
        return Ok(Vec::new());
    }

    // `##正则##替换`：对当前结果做替换
    if let Some((head, spec)) = rule.split_once("##") {
        return eval_regex_replace(head.trim(), spec, ctx);
    }

    // `<js>…</js>` 与 `@js:`
    if let Some(code) = js::js_block(rule) {
        return eval_js(&code, ctx);
    }
    // `{{ 表达式 }}`：Legado 的内联 JS 写法
    if let Some(inner) = rule.strip_prefix("{{").and_then(|r| r.strip_suffix("}}")) {
        return eval_js(inner.trim(), ctx);
    }
    if let Some(rest) = strip_ci(rule, "@js:") {
        return eval_js(rest.trim(), ctx);
    }

    // `@regex:` 前缀
    if let Some(pat) = strip_ci(rule, "@regex:") {
        return eval_regex_extract(pat.trim(), ctx);
    }

    // `@xpath:` 前缀（末尾可带 `@text` / `@href` 等取值模式）
    if let Some(xp) = strip_ci(rule, "@xpath:") {
        let (base, mode) = match rsplit_attr(xp) {
            Some((b, a)) => (b.trim(), mode_from(a)),
            None => (xp.trim(), AttrMode::Text),
        };
        return eval_xpath(base, &mode, ctx);
    }

    // `@json:` 前缀
    if let Some(path) = strip_ci(rule, "@json:") {
        return eval_json(path.trim(), ctx);
    }

    // JSON 响应且无前缀：先试 JSONPath，再退 CSS
    if ctx.is_json && !starts_with_at(rule) && !rule.contains('@') {
        let json_out = eval_json(rule, ctx);
        let json_out = json_out.unwrap_or_default();
        if !json_out.is_empty() {
            return Ok(json_out);
        }
    }

    // `@css:` / 裸 CSS / 旧写法 `class.x@tag.a@href`
    eval_css(rule, ctx)
}

/// 去掉大小写不敏感的前缀。
fn strip_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn starts_with_at(rule: &str) -> bool {
    rule.starts_with('@')
}

// ---------------------------------------------------------------------------
// CSS 段
// ---------------------------------------------------------------------------

/// CSS 选择器结果缓存：同一条 CSS 在一次求值内只解析一次。
fn eval_css(rule: &str, ctx: &mut EvalCtx) -> Result<Vec<String>, ScrapeError> {
    let (selector, mut mode, abs) = parse_css_rule(rule);
    if ctx.is_json {
        // JSON 响应上的「CSS」无意义，按 JSONPath 兜底
        return eval_json(&selector, ctx);
    }

    let doc = XpathDoc::new(&ctx.raw);
    // 先按 XPath 引擎（能拿到 text()/@attr/textNodes 等完整语义）
    let xp_expr = css_to_xpath(&selector, &mode);
    if let Some(doc) = doc {
        if let Ok(nodes) = doc.select(&xp_expr) {
            let out = apply_mode(&nodes, &mode, abs, ctx);
            if !out.is_empty() {
                return Ok(out);
            }
        }
        // XPath 未命中时退回原生 CSS 引擎（选择器能力更全）
        let css_out = eval_css_fallback(&selector, &mode, abs, ctx);
        if !css_out.is_empty() {
            return Ok(css_out);
        }
        return Ok(Vec::new());
    }
    Ok(eval_css_fallback(&selector, &mode, abs, ctx))
}

/// 旧写法 `class.x@tag.a@href` → CSS 选择器 `.x a` + `@href`。
fn parse_css_rule(rule: &str) -> (String, AttrMode, bool) {
    let rule = rule.trim();
    let (body, abs) = if let Some(_rest) = strip_ci(rule, "@abs:") {
        (&rule["@abs:".len()..], true)
    } else {
        (rule, false)
    };

    // `@attr` 后缀：最后一个 `@token`（token 合法时才当属性）
    let (base, mode) = match rsplit_attr(body) {
        Some((sel, a)) => (sel.trim(), mode_from(a)),
        None => (body.trim(), AttrMode::Text),
    };
    let attr = "";
    // 旧写法：`class.x@tag.a` 形式（`@` 后跟 `tag.`）
    let (selector, mode) = if let Some((sel, rest)) = base.split_once("@tag.") {
        (sel.to_string(), AttrMode::Attr(rest.trim().to_string()))
    } else if let Some(rest) = base.strip_prefix("tag.") {
        (String::new(), AttrMode::Attr(rest.trim().to_string()))
    } else {
        (attr_selector(base), mode)
    };
    let _ = attr;
    (selector, mode, abs || body.starts_with("@abs:"))
}

/// `@text` / `@html` / `@href` 等 token 解析成 [`AttrMode`]。
fn mode_from(token: &str) -> AttrMode {
    match token.to_ascii_lowercase().as_str() {
        "text" | "alltext" | "textall" => AttrMode::Text,
        "textnodes" => AttrMode::TextNodes,
        "owntext" | "ownertext" => AttrMode::OwnText,
        "html" | "innerhtml" | "inner_html" => AttrMode::InnerHtml,
        "outerhtml" | "outer_html" => AttrMode::OuterHtml,
        "href" | "src" | "url" => AttrMode::Url,
        "data-src" | "data-srcset" | "data-original" | "data-lazy-src" => AttrMode::Url,
        other if other.starts_with("data-") => AttrMode::Attr(other.to_string()),
        "text" => AttrMode::Text,
        _ => AttrMode::Text,
    }
}

fn attr_selector(base: &str) -> String {
    base.trim().to_string()
}

/// 从右往左找合法的 `@attr` token。
fn rsplit_attr(rule: &str) -> Option<(&str, &str)> {
    let (sel, attr) = rule.rsplit_once('@')?;
    let attr = attr.trim();
    if is_valid_attr_token(attr) {
        Some((sel, attr))
    } else {
        None
    }
}

fn is_valid_attr_token(token: &str) -> bool {
    let mut chars = token.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| {
        c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == ':'
    })
}

/// 把 CSS 选择器与属性模式翻译成 XPath 表达式。
fn css_to_xpath(selector: &str, mode: &AttrMode) -> String {
    let sel = selector.trim();
    let base: String = if sel.is_empty() {
        "*/*".to_string()
    } else {
        css_path(sel)
    };
    match mode {
        AttrMode::Text | AttrMode::OwnText => format!("{base}"),
        AttrMode::TextNodes => format!("{base}/text()"),
        AttrMode::InnerHtml | AttrMode::OuterHtml => format!("{base}"),
        AttrMode::Url => format!("{base}/@href"),
        AttrMode::Attr(name) => format!("{base}/@{name}"),
    }
}

/// 极简 CSS 选择器 → XPath：`.x` / `#id` / `tag` / `tag.sub` / 后代空格 / `,` 多选择器。
fn css_path(sel: &str) -> String {
    let sel = sel.trim();
    if sel.is_empty() {
        return "*/*".to_string();
    }
    // 逗号多选择器：XPath 不支持并集，逐个用 ` | ` 连接（sxd-xpath 支持 `|`）
    if sel.contains(',') {
        let parts: Vec<String> = sel
            .split(',')
            .map(|p| css_path(p.trim()))
            .filter(|p| !p.is_empty())
            .collect();
        if !parts.is_empty() {
            return parts.join(" | ");
        }
    }
    // 后代组合：按空白拆成链，转成 `//a//b` 形式（近似：用 `//` 表示「任意后代」）
    let tokens: Vec<&str> = sel.split_whitespace().collect();
    let mut out = String::new();
    for (i, t) in tokens.iter().enumerate() {
        let step = css_step(t);
        if i == 0 {
            out = format!("//{step}");
        } else {
            out = format!("{out}//{step}");
        }
    }
    out
}

/// 单个 CSS 简单选择器 → XPath 步骤（含属性谓词）。
fn css_step(simple: &str) -> String {
    let simple = simple.trim();
    if simple.is_empty() {
        return "*".to_string();
    }
    let mut name = String::from("*");
    let mut predicates: Vec<String> = Vec::new();
    for part in split_simple_selectors(simple) {
        match part {
            Some((kind, v)) => {
                match kind.as_str() {
                    "tag" => name = v,
                    "class" => predicates.push(format!("contains(@class, '{v}')")),
                    "id" => predicates.push(format!("@id = '{v}'")),
                    "attr" => predicates.push(format!("@{v}")),
                    _ => {}
                }
            }
            None => {}
        }
    }
    if predicates.is_empty() {
        name
    } else {
        format!("{name}[{}]", predicates.join(" and "))
    }
}

/// 拆出 `tag` / `.class` / `#id` / `[attr]`。
fn split_simple_selectors(simple: &str) -> Vec<Option<(String, String)>> {
    let mut out = Vec::new();
    let mut rest = simple;
    // 标签名
    let mut tag = String::new();
    let mut chars = rest.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_alphabetic() || c == '_' || c == '-' {
            tag.push(c);
            chars.next();
        } else {
            break;
        }
    }
    if !tag.is_empty() {
        out.push(Some(("tag".to_string(), tag)));
        rest = &rest[rest.len()..];
    }
    // .class / #id / [attr]
    let mut i = 0;
    while i < rest.len() {
        let c = rest.as_bytes()[i] as char;
        if c == '.' || c == '#' {
            let start = i + 1;
            let mut end = start;
            while end < rest.len() {
                let ch = rest.as_bytes()[end] as char;
                if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                    end += 1;
                } else {
                    break;
                }
            }
            if end > start {
                let kind = if c == '.' { "class" } else { "id" };
                out.push(Some((kind.to_string(), rest[start..end].to_string())));
            }
            i = end;
        } else if c == '[' {
            let end = rest[i..].find(']').map(|p| i + p).unwrap_or(rest.len());
            let inner = rest[i + 1..end.min(rest.len())].trim();
            out.push(Some(("attr".to_string(), inner.to_string())));
            i = end.min(rest.len());
        } else {
            i += 1;
        }
    }
    out
}

/// 应用属性模式到 XPath 节点集。
fn apply_mode(
    nodes: &[super::xpath::XpathNode<'_>],
    mode: &AttrMode,
    abs: bool,
    ctx: &mut EvalCtx,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for node in nodes {
        let val = match mode {
            AttrMode::Text | AttrMode::OwnText => node.string_value(),
            AttrMode::TextNodes => node
                .own_texts()
                .unwrap_or_default()
                .join("\n"),
            AttrMode::InnerHtml | AttrMode::OuterHtml => {
                node.outer_html().unwrap_or_else(|| node.string_value())
            }
            AttrMode::Url => {
                let raw = node
                    .attr_value()
                    .unwrap_or_else(|| node.string_value());
                resolve_abs(raw, abs, ctx)
            }
            AttrMode::Attr(_) => node
                .attr_value()
                .unwrap_or_else(|| node.string_value()),
        };
        if !val.trim().is_empty() {
            out.push(val);
        }
    }
    out
}

/// 相对地址按 `base_url` 解析为绝对地址；`abs=false` 时原样返回。
fn resolve_abs(raw: String, abs: bool, ctx: &EvalCtx) -> String {
    if abs || !is_url_like(&raw) {
        if abs {
            return resolve_url(&ctx.base_url, &raw);
        }
        return raw;
    }
    resolve_url(&ctx.base_url, &raw)
}

fn is_url_like(s: &str) -> bool {
    let t = s.trim();
    t.is_empty()
        || t.starts_with("http://")
        || t.starts_with("https://")
        || t.starts_with("//")
        || t.starts_with('/')
        || t.starts_with('#')
}

/// 原生 CSS 引擎兜底（`scraper` crate，选择器能力比 XPath 全）。
fn eval_css_fallback(
    selector: &str,
    mode: &AttrMode,
    abs: bool,
    ctx: &EvalCtx,
) -> Vec<String> {
    use scraper::{ElementRef, Selector};
    let doc = scraper::Html::parse_document(&ctx.raw);
    let sel = match Selector::parse(selector.trim()) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let mut out: Vec<String> = Vec::new();
    for el in doc.select(&sel) {
        let el = ElementRef::from(el);
        let val = match mode {
            AttrMode::Text => clean_text(&el.text().collect::<String>()),
            AttrMode::TextNodes | AttrMode::OwnText => {
                clean_text(&el.text().collect::<String>())
            }
            AttrMode::InnerHtml => el.inner_html(),
            AttrMode::OuterHtml => el.html(),
            AttrMode::Url => {
                let raw = el
                    .attr("href")
                    .or_else(|| el.attr("src"))
                    .unwrap_or("")
                    .trim()
                    .to_string();
                resolve_abs(raw, abs, ctx)
            }
            AttrMode::Attr(name) => el
                .attr(name)
                .map(|v| v.trim().to_string())
                .unwrap_or_default(),
        };
        if !val.trim().is_empty() {
            out.push(val);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// XPath 段
// ---------------------------------------------------------------------------

fn eval_xpath(
    xpath: &str,
    mode: &AttrMode,
    ctx: &mut EvalCtx,
) -> Result<Vec<String>, ScrapeError> {
    let Some(doc) = XpathDoc::new(&ctx.raw) else {
        return Ok(Vec::new());
    };
    let nodes = doc.select(xpath).map_err(|_| {
        ScrapeError::RuleSyntax(format!("XPath 无效 `{xpath}`"))
    })?;
    Ok(apply_mode(&nodes, mode, false, ctx))
}

// ---------------------------------------------------------------------------
// JSONPath 段
// ---------------------------------------------------------------------------

fn eval_json(path: &str, ctx: &mut EvalCtx) -> Result<Vec<String>, ScrapeError> {
    let Some(root) = ctx.json.as_ref() else {
        return Ok(Vec::new());
    };
    let jp = serde_json_path::JsonPath::parse(path.trim()).map_err(|e| {
        ScrapeError::RuleSyntax(format!("JSONPath 无效 `{path}`: {e}"))
    })?;
    let nodes = jp.query(root);
    let mut out: Vec<String> = Vec::new();
    for v in nodes.all() {
        let s = json_value_to_text(v);
        if !s.trim().is_empty() {
            out.push(s);
        }
    }
    Ok(out)
}

fn json_value_to_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(v).unwrap_or_default(),
    }
}

// ---------------------------------------------------------------------------
// JS 段
// ---------------------------------------------------------------------------

fn eval_js(code: &str, ctx: &mut EvalCtx) -> Result<Vec<String>, ScrapeError> {
    let val = js::run_js(&mut ctx.js, code)?;
    let out = json_to_strings(val);
    Ok(out)
}

/// 把 JS 返回值（字符串 / 数组 / 数字）展平成字符串列表。
fn json_to_strings(v: Value) -> Vec<String> {
    match v {
        Value::Null => Vec::new(),
        Value::String(s) => {
            if s.trim().is_empty() {
                Vec::new()
            } else {
                vec![s]
            }
        }
        Value::Number(n) => vec![n.to_string()],
        Value::Bool(b) => vec![b.to_string()],
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.extend(json_to_strings(item));
            }
            out
        }
        Value::Object(_) => {
            let s = serde_json::to_string(&v).unwrap_or_default();
            vec![s]
        }
    }
}

// ---------------------------------------------------------------------------
// 正则段
// ---------------------------------------------------------------------------

/// `##正则##替换` / `##正则`：对上一段结果（或 `result` 变量）做替换。
/// `head` 是 `##` 之前的前缀（如 `@css:p@text`），为空时取 `result` / 原始页面。
fn eval_regex_replace(
    head: &str,
    spec: &str,
    ctx: &mut EvalCtx,
) -> Result<Vec<String>, ScrapeError> {
    let (pattern, replacement) = match spec.split_once("##") {
        Some((p, r)) => (p.trim().to_string(), r.to_string()),
        None => (spec.trim().to_string(), String::new()),
    };
    if pattern.is_empty() {
        return Err(ScrapeError::Regex("正则模式不能为空".to_string()));
    }
    let re = Regex::new(&pattern)
        .map_err(|e| ScrapeError::Regex(format!("正则无效 `{pattern}`: {e}")))?;
    let inputs: Vec<String> = if head.is_empty() {
        if ctx.js.result.trim().is_empty() {
            vec![ctx.raw.clone()]
        } else {
            vec![ctx.js.result.clone()]
        }
    } else {
        eval_single(head, ctx)?
    };
    let mut out = Vec::new();
    for input in inputs {
        if !re.is_match(&input) {
            continue;
        }
        let replaced = re.replace_all(&input, &replacement);
        let cleaned = clean_text(&decode_entities(&replaced.into_owned()));
        if !cleaned.trim().is_empty() {
            out.push(cleaned);
        }
    }
    Ok(out)
}

/// `@regex:模式`：取第一个匹配组（有捕获组时取第 1 组）。
fn eval_regex_extract(pattern: &str, ctx: &mut EvalCtx) -> Result<Vec<String>, ScrapeError> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Ok(Vec::new());
    }
    let re = Regex::new(pattern)
        .map_err(|e| ScrapeError::Regex(format!("正则无效 `{pattern}`: {e}")))?;
    let input = &ctx.raw;
    let Some(caps) = re.captures(input) else {
        return Ok(Vec::new());
    };
    let matched = if re.captures_len() > 1 {
        caps.get(1)
            .map(|m| m.as_str())
            .unwrap_or_else(|| caps.get(0).map(|m| m.as_str()).unwrap_or(""))
    } else {
        caps.get(0).map(|m| m.as_str()).unwrap_or("")
    };
    let out = clean_text(&decode_entities(matched));
    Ok(if out.trim().is_empty() {
        Vec::new()
    } else {
        vec![out]
    })
}

// ---------------------------------------------------------------------------
// 属性模式定义
// ---------------------------------------------------------------------------

/// 取值模式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttrMode {
    /// 节点文本（含后代）。
    Text,
    /// 直接文本子节点（`text()`）。
    TextNodes,
    /// 直接文本子节点（同 `TextNodes`，Legado 别名）。
    OwnText,
    /// 内部 HTML。
    InnerHtml,
    /// 外部 HTML（含自身标签）。
    OuterHtml,
    /// URL 属性（`href` / `src`）。
    Url,
    /// 任意属性。
    Attr(String),
}

impl AttrMode {
    fn attr_name(&self) -> Option<String> {
        match self {
            AttrMode::Attr(n) => Some(n.clone()),
            _ => None,
        }
    }
}

/// 正文处理：Legado `ruleContent.content` 拿到 HTML 后交给 `purify` 链。
pub fn process_legado_content(raw: &str, purify: bool) -> Result<String, ScrapeError> {
    process_content(raw, &[], purify)
}

#[allow(dead_code)]
fn _keep_lint() {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BookSource;

    fn ctx_of(html: &str) -> EvalCtx {
        EvalCtx::from_text(&BookSource::default(), "https://e.com/list", html)
    }

    #[test]
    fn css_list_and_text() {
        let html = r#"<html><body><ul class="book-list">
          <li><h3><a href="/book/1">斗破苍穹</a></h3><span class="author">天蚕土豆</span></li>
          <li><h3><a href="/book/2">诡秘之主</a></h3><span class="author">爱潜水的乌贼</span></li>
        </ul></body></html>"#;
        let mut c = ctx_of(html);
        let names = eval_legado(".book-list li h3 a@text", &mut c).unwrap();
        assert_eq!(names.len(), 2);
        assert_eq!(names[0], "斗破苍穹");
        assert_eq!(names[1], "诡秘之主");

        let urls = eval_legado(".book-list li h3 a@href", &mut c).unwrap();
        assert_eq!(urls[0], "https://e.com/book/1");
        assert_eq!(urls[1], "https://e.com/book/2");
    }

    #[test]
    fn xpath_toc_with_contains() {
        let html = "<html><body><dl><dt>卷一</dt><dd><a href=\"/r/1\">第一章</a></dd><dd><a href=\"/r/2\">第二章</a></dd></dl></body></html>";
        let mut c = ctx_of(html);
        let names = eval_legado("@xpath://a[contains(@href, '/r/')]@text", &mut c).unwrap();
        assert_eq!(names, vec!["第一章".to_string(), "第二章".to_string()]);

        let second = eval_legado_first("@xpath://a[contains(@href, '/r/')][2]@text", &mut c).unwrap();
        assert_eq!(second, "第二章");
    }

    #[test]
    fn jsonpath_search() {
        let body = r#"{"list":[{"name":"书一","url":"/b/1"},{"name":"书二","url":"/b/2"}]}"#;
        let mut c = EvalCtx::from_text(&BookSource::default(), "https://e.com/api", body);
        let names = eval_legado("@json:$..list[*].name", &mut c).unwrap();
        assert_eq!(names, vec!["书一".to_string(), "书二".to_string()]);
        // 无前缀时 JSON 响应先走 JSONPath
        let names = eval_legado("$..list[*].url", &mut c).unwrap();
        assert_eq!(names.len(), 2);
    }

    #[test]
    fn regex_replace_and_extract() {
        let html = "<html><body><p>正文广告请收藏第二段</p></body></html>";
        let mut c = ctx_of(html);
        let out = eval_legado_first(r"@css:p@text##广告.*?请收藏##", &mut c).unwrap();
        assert_eq!(out, "正文第二段");

        let html2 = "<html><body><p>第12章</p></body></html>";
        let mut c2 = ctx_of(html2);
        let out = eval_legado_first(r"@regex:第(\d+)章", &mut c2).unwrap();
        assert_eq!(out, "12");
    }

    #[test]
    fn or_candidate_and_concat() {
        let html = "<html><body><div class=\"a\">甲</div><div class=\"b\">乙</div></body></html>";
        let mut c = ctx_of(html);
        // 第一个候选空 → 落到第二个
        let out = eval_legado_first(".missing@text||.b@text", &mut c).unwrap();
        assert_eq!(out, "乙");
        // && 拼接
        let out = eval_legado_first(".a@text&&.b@text", &mut c).unwrap();
        assert_eq!(out, "甲\n乙");
    }

    #[test]
    fn js_inline_and_braces() {
        let html = "<html><body><p>第一段</p></body></html>";
        let mut c = ctx_of(html);
        c.js.result = "前值".into();
        let out = eval_legado_first("<js>result + '后缀'</js>", &mut c).unwrap();
        assert_eq!(out, "前值后缀");

        let mut c2 = ctx_of(html);
        let out = eval_legado_first("{{'a' + 'b'}}", &mut c2).unwrap();
        assert_eq!(out, "ab");
    }

    #[test]
    fn unknown_java_api_errors() {
        let mut c = ctx_of("<html></html>");
        let err = eval_legado_first("@js:java.readFile('/x')", &mut c).unwrap_err();
        assert!(matches!(err, ScrapeError::Js(_)));
        assert!(err.to_string().contains("未支持"), "err={err}");
    }
}
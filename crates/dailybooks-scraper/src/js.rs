//! 可选 JS 扩展（Cargo feature `js`，默认关闭）。
//!
//! # `script` 字段协议
//!
//! `BookSource.script` 是一个 JSON 对象，可对四个阶段做“抓取前 / 解析后”处理：
//! `search`、`book`、`toc`、`content`。
//!
//! 推荐写法（按阶段分组）：
//!
//! ```json
//! {
//!   "search": {
//!     "before": "ctx.url += '&extra=1';",
//!     "after": "function afterSearch(ctx) { ctx.results = ctx.results.slice(0, 10); return ctx; }"
//!   },
//!   "content": {
//!     "after": "ctx.content = ctx.content.replace(/广告/g, '');"
//!   }
//! }
//! ```
//!
//! 也支持扁平写法（放在顶层或阶段对象里均可）：
//!
//! ```json
//! {
//!   "beforeSearch": "function beforeSearch(ctx) { ... return ctx; }",
//!   "afterSearch": "ctx.results = ctx.results.filter(...);"
//! }
//! ```
//!
//! 每个钩子的 JS 代码支持两种形式（自动识别）：
//!
//! 1. **函数声明/命名函数表达式**：如 `function beforeSearch(ctx) { ...; return ctx; }`；
//!    代码会被整体执行，然后优先调用与钩子同名的函数（`beforeSearch` / `afterSearch` /
//!    `beforeBook` / `afterBook` / `beforeToc` / `afterToc` / `beforeContent` / `afterContent`），
//!    没有同名函数时调用检测到的第一个函数。
//! 2. **函数体片段**：如 `ctx.url += '&x=1';`，等价于 `function(ctx) { <代码> }`；
//!    函数 `return` 一个对象则用返回值，不 return（或返回 null/undefined）则使用被就地修改的 `ctx`。
//!
//! 函数签名统一为 `fn(ctx) -> ctx`，`ctx` 是可 JSON 序列化的对象，字段如下：
//!
//! | 钩子 | 入参 `ctx` | 可修改字段 |
//! |---|---|---|
//! | `beforeSearch` | `baseUrl, url, keyword, page, headers` | `url`、`headers`（`keyword`/`page` 已在模板展开后，仅作参考） |
//! | `afterSearch` | `baseUrl, url, html, results[]` | `results[]`（数组，元素结构同 `SearchResult`），或改 `html` 触发重新解析 |
//! | `beforeBook` | `baseUrl, bookUrl, url` | `url`、`headers` |
//! | `afterBook` | `baseUrl, bookUrl, url, html, book{...}` | `book`（结构同 `BookInfo`），或改 `html` 触发重新解析 |
//! | `beforeToc` | `baseUrl, bookUrl, url` | `url`、`headers` |
//! | `afterToc` | `baseUrl, bookUrl, url, html, chapters[]` | `chapters[]`（元素含 `title,url,is_volume`，`index` 由引擎重排），或改 `html` 触发重新解析 |
//! | `beforeContent` | `baseUrl, bookUrl, chapterUrl, url, headers` | `url`、`headers`（只对第一页调用一次） |
//! | `afterContent` | `baseUrl, bookUrl, chapterUrl, url, title, content, nextUrl` | `title`、`content`、`nextUrl`（多页合并完成后调用一次） |
//!
//! 说明：
//! - 不启用 `js` feature 时，整个 `script` 字段被忽略；
//! - 每个钩子在独立的 JS 上下文中执行（不共享全局变量），钩子抛异常或语法错误会返回
//!   `ScrapeError::Js`；
//! - `headers` 是 `{名称: 值}` 对象，非字符串值会被忽略；
//! - 仅用于用户自己导入的受信任书源，不提供脚本执行时间/内存硬限制。

use crate::error::ScrapeError;
use serde_json::Value;

const STAGES: &[&str] = &["search", "book", "toc", "content"];
const PHASES: &[&str] = &["before", "after"];

/// 当前二进制是否启用了 JS 扩展。
pub const fn js_enabled() -> bool {
    cfg!(feature = "js")
}

fn stage_cap(stage: &str) -> Option<&'static str> {
    match stage {
        "search" => Some("Search"),
        "book" => Some("Book"),
        "toc" => Some("Toc"),
        "content" => Some("Content"),
        _ => None,
    }
}

fn code_from_value(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                None
            } else {
                Some(s.to_string())
            }
        }
        Value::Array(items) => {
            let parts: Vec<&str> = items
                .iter()
                .filter_map(|item| item.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join("\n"))
            }
        }
        _ => None,
    }
}

/// 从 `script` 对象里找出某个阶段/时机对应的 JS 代码。
///
/// 查找顺序：
/// 1. 顶层扁平键，如 `beforeSearch`；
/// 2. `script[stage]` 直接是字符串 / 字符串数组 —— 仅作为 `after` 处理；
/// 3. `script[stage][beforeSearch]` 扁平键；
/// 4. `script[stage][before]` / `script[stage][after]`。
pub fn find_hook(script: &Value, stage: &str, phase: &str) -> Option<String> {
    let obj = script.as_object()?;
    let cap = stage_cap(stage)?;
    if !PHASES.contains(&phase) {
        return None;
    }
    let flat = format!("{phase}{cap}");
    if let Some(code) = obj.get(&flat).and_then(code_from_value) {
        return Some(code);
    }
    let stage_val = obj.get(stage)?;
    if let Some(sobj) = stage_val.as_object() {
        if let Some(code) = sobj.get(&flat).and_then(code_from_value) {
            return Some(code);
        }
        if let Some(code) = sobj.get(phase).and_then(code_from_value) {
            return Some(code);
        }
        return None;
    }
    // 阶段值直接是字符串/数组：默认视为“解析后处理”
    if phase == "after" {
        return code_from_value(stage_val);
    }
    None
}

/// 校验 `script` 字段形状（不执行 JS）。
pub fn validate_script_shape(script: &Value) -> Result<(), String> {
    let Some(obj) = script.as_object() else {
        return Err("script 必须是对象".to_string());
    };
    for stage in STAGES {
        let cap = stage_cap(stage).unwrap();
        for phase in PHASES {
            let flat = format!("{phase}{cap}");
            if let Some(v) = obj.get(&flat) {
                validate_code_value(v, &flat)?;
            }
        }
        if let Some(v) = obj.get(*stage) {
            validate_stage_value(v, stage)?;
        }
    }
    Ok(())
}

fn validate_stage_value(v: &Value, stage: &str) -> Result<(), String> {
    match v {
        Value::String(_) | Value::Array(_) => validate_code_value(v, stage),
        Value::Object(map) => {
            for (k, val) in map {
                // 阶段对象内的键名不做白名单限制（允许用户放注释等扩展字段），
                // 但 before/after/beforeXxx/afterXxx 这些钩子值必须是字符串或字符串数组。
                let is_hook_key = PHASES.contains(&k.as_str())
                    || k.starts_with("before")
                    || k.starts_with("after");
                if is_hook_key {
                    validate_code_value(val, &format!("{stage}.{k}"))?;
                }
            }
            Ok(())
        }
        _ => Err(format!("script.{stage} 必须是对象、字符串或字符串数组")),
    }
}

fn validate_code_value(v: &Value, path: &str) -> Result<(), String> {
    match v {
        Value::String(_) => Ok(()),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                if !item.is_string() {
                    return Err(format!("script.{path}[{i}] 必须是字符串"));
                }
            }
            Ok(())
        }
        _ => Err(format!("script.{path} 必须是字符串或字符串数组")),
    }
}

/// 执行某个阶段/时机的 JS 钩子；没有配置钩子时原样返回 `ctx`。
///
/// 未启用 `js` feature 时永远原样返回 `ctx`（`script` 被忽略）。
pub fn run_script_hook(
    script: Option<&Value>,
    stage: &str,
    phase: &str,
    ctx: Value,
) -> Result<Value, ScrapeError> {
    #[cfg(not(feature = "js"))]
    {
        let _ = (script, stage, phase);
        Ok(ctx)
    }
    #[cfg(feature = "js")]
    {
        let Some(script) = script else {
            return Ok(ctx);
        };
        let Some(code) = find_hook(script, stage, phase) else {
            return Ok(ctx);
        };
        let cap = stage_cap(stage)
            .ok_or_else(|| ScrapeError::Js(format!("未知脚本阶段: {stage}")))?;
        let hook_name = format!("{phase}{cap}");
        execute_hook(&code, &hook_name, &ctx)
    }
}

#[cfg(feature = "js")]
fn execute_hook(code: &str, hook_name: &str, ctx: &Value) -> Result<Value, ScrapeError> {
    use boa_engine::{Context, Source};
    use regex::Regex;
    use std::sync::LazyLock;

    static DECL_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?m)^\s*(?:async\s+)?function\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*\(|^\s*(?:const|let|var)\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*=\s*(?:async\s*)?(?:function\b|\(|[A-Za-z_$][A-Za-z0-9_$]*\s*=>)",
        )
        .expect("函数声明检测正则编译失败")
    });

    let ctx_json = serde_json::to_string(ctx)
        .map_err(|e| ScrapeError::Js(format!("ctx 序列化失败: {e}")))?;
    // 作为 JS 字符串字面量嵌入（JSON 字符串字面量是合法 JS 字面量）
    let ctx_lit = serde_json::to_string(&ctx_json)
        .map_err(|e| ScrapeError::Js(format!("ctx 字面量生成失败: {e}")))?;

    let mut context = Context::default();
    let wrapper = if let Some(caps) = DECL_RE.captures(code) {
        let detected = caps
            .get(1)
            .or_else(|| caps.get(2))
            .map(|m| m.as_str())
            .unwrap_or("")
            .to_string();
        // 若代码里声明了与钩子同名的函数，优先调用它（例如同时定义了辅助函数）
        let named_re = format!(
            r"\b(?:function|var|let|const)\s+{}\b",
            regex::escape(hook_name)
        );
        let has_named = Regex::new(&named_re)
            .map(|re| re.is_match(code))
            .unwrap_or(false);
        let target = if has_named {
            hook_name.to_string()
        } else {
            detected
        };
        context
            .eval(Source::from_bytes(code))
            .map_err(|e| ScrapeError::Js(format!("脚本声明执行失败: {e}")))?;
        format!(
            "(function(){{ var __ctx = JSON.parse({ctx_lit}); \
             var __r = (typeof {target} === 'function') ? {target}(__ctx) : __ctx; \
             if (__r === undefined || __r === null) {{ __r = __ctx; }} \
             return JSON.stringify(__r); }})()"
        )
    } else {
        format!(
            "(function(){{ var __ctx = JSON.parse({ctx_lit}); \
             var __fn = function(ctx) {{\n{code}\n}}; \
             var __r = __fn(__ctx); \
             if (__r === undefined || __r === null) {{ __r = __ctx; }} \
             return JSON.stringify(__r); }})()"
        )
    };

    let value = context
        .eval(Source::from_bytes(&wrapper))
        .map_err(|e| ScrapeError::Js(format!("脚本执行失败: {e}")))?;
    let text = value
        .to_string(&mut context)
        .map_err(|e| ScrapeError::Js(format!("脚本返回值无法转成字符串: {e}")))?
        .to_std_string_escaped();
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| ScrapeError::Js(format!("脚本返回值不是合法 JSON（{e}）: {text}")))?;
    if !parsed.is_object() {
        return Err(ScrapeError::Js(
            "脚本必须返回对象（或就地修改 ctx 后不返回值）".to_string(),
        ));
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn find_hook_layouts() {
        let script = json!({
            "beforeSearch": "ctx.url += '&a=1';",
            "search": {
                "after": "function afterSearch(ctx){ return ctx; }",
                "beforeBook": "ctx.url += '&b=2';"
            },
            "toc": "ctx.chapters = [];",
            "content": ["ctx.content = ctx.content.trim();", "ctx.title = 'x';"],
            "book": { "before": "ctx.url += '&c=3';", "after": ["ctx.book.title = 'T';"] }
        });
        assert_eq!(
            find_hook(&script, "search", "before").as_deref(),
            Some("ctx.url += '&a=1';")
        );
        assert_eq!(
            find_hook(&script, "search", "after").as_deref(),
            Some("function afterSearch(ctx){ return ctx; }")
        );
        assert_eq!(
            find_hook(&script, "book", "before").as_deref(),
            Some("ctx.url += '&c=3';")
        );
        assert_eq!(
            find_hook(&script, "book", "after").as_deref(),
            Some("ctx.book.title = 'T';")
        );
        assert_eq!(
            find_hook(&script, "toc", "after").as_deref(),
            Some("ctx.chapters = [];")
        );
        assert_eq!(find_hook(&script, "toc", "before"), None);
        assert_eq!(
            find_hook(&script, "content", "after").as_deref(),
            Some("ctx.content = ctx.content.trim();\nctx.title = 'x';")
        );
        assert_eq!(find_hook(&script, "content", "before"), None);
        assert_eq!(find_hook(&script, "unknown", "before"), None);
        assert_eq!(find_hook(&json!("not-object"), "search", "before"), None);
    }

    #[test]
    fn validate_script_shape_cases() {
        assert!(validate_script_shape(&json!({})).is_ok());
        assert!(validate_script_shape(&json!({
            "search": {"before": "x", "after": ["a", "b"]},
            "beforeBook": "y"
        }))
        .is_ok());
        assert!(validate_script_shape(&json!([])).is_err());
        assert!(validate_script_shape(&json!({"search": 123})).is_err());
        assert!(validate_script_shape(&json!({"search": {"before": 123}})).is_err());
        assert!(validate_script_shape(&json!({"search": {"before": ["a", 1]}})).is_err());
        assert!(validate_script_shape(&json!({"beforeSearch": 1})).is_err());
    }

    #[test]
    fn feature_flag_matches_cfg() {
        assert_eq!(js_enabled(), cfg!(feature = "js"));
    }

    #[cfg(not(feature = "js"))]
    #[test]
    fn script_ignored_when_feature_off() {
        let ctx = json!({"url": "https://e.com/a"});
        let script = json!({"search": {"before": "ctx.url = 'https://evil.com';"}});
        let out = run_script_hook(Some(&script), "search", "before", ctx.clone()).unwrap();
        assert_eq!(out, ctx);
    }

    #[cfg(feature = "js")]
    #[test]
    fn js_before_search_mutates_url() {
        let script = json!({
            "search": {"before": "ctx.url = ctx.url + '&from=js'; ctx.headers['X-Js'] = '1';"}
        });
        let ctx = json!({"baseUrl": "https://e.com", "url": "https://e.com/s?q=x", "headers": {}});
        let out = run_script_hook(Some(&script), "search", "before", ctx).unwrap();
        assert_eq!(out["url"], "https://e.com/s?q=x&from=js");
        assert_eq!(out["headers"]["X-Js"], "1");
    }

    #[cfg(feature = "js")]
    #[test]
    fn js_named_after_hook_filters_results() {
        let script = json!({
            "search": {
                "after": "function helper(x) { return x >= 2; }\nfunction afterSearch(ctx) { ctx.results = ctx.results.filter(function (r) { return helper(r.page); }); return ctx; }"
            }
        });
        let ctx = json!({"url": "https://e.com", "html": "", "results": [{"title": "a", "page": 1}, {"title": "b", "page": 2}]});
        let out = run_script_hook(Some(&script), "search", "after", ctx).unwrap();
        let arr = out["results"].as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["title"], "b");
    }

    #[cfg(feature = "js")]
    #[test]
    fn js_after_content_and_error_cases() {
        let script = json!({"content": {"after": "ctx.content = ctx.content.replace(/广告/g, ''); ctx.title = 'JS 标题';"}});
        let ctx = json!({"content": "正文广告内容", "title": "t", "nextUrl": ""});
        let out = run_script_hook(Some(&script), "content", "after", ctx).unwrap();
        assert_eq!(out["content"], "正文内容");
        assert_eq!(out["title"], "JS 标题");

        let bad = json!({"search": {"before": "throw new Error('boom');"}});
        let err = run_script_hook(Some(&bad), "search", "before", json!({})).unwrap_err();
        assert!(matches!(err, ScrapeError::Js(_)), "err={err:?}");

        let syntax = json!({"search": {"before": "function ( {"}});
        let err = run_script_hook(Some(&syntax), "search", "before", json!({})).unwrap_err();
        assert!(matches!(err, ScrapeError::Js(_)));
    }
}

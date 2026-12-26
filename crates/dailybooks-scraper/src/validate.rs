//! 书源校验：解析 JSON 并收集全部可读错误（不抛第一个就停，方便用户一次改完）。

use crate::encoding::lookup_encoding;
use crate::engine::{validate_list_rule_syntax, validate_rule_syntax, validate_template_syntax};
use crate::fetch::validate_header;
use crate::js::validate_script_shape;
use crate::model::BookSource;
use regex::Regex;
use url::Url;

/// 解析并校验书源 JSON。
///
/// 成功返回 [`BookSource`]；失败返回中文错误列表（JSON 语法/类型错误时只有一条）。
pub fn validate_source(rule_json: &str) -> Result<BookSource, Vec<String>> {
    if rule_json.trim().is_empty() {
        return Err(vec!["书源 JSON 为空".to_string()]);
    }
    let value: serde_json::Value = serde_json::from_str(rule_json)
        .map_err(|e| vec![format!("书源 JSON 解析失败: {e}")])?;
    if !value.is_object() {
        return Err(vec!["书源 JSON 顶层必须是对象".to_string()]);
    }
    let source: BookSource = serde_json::from_value(value)
        .map_err(|e| vec![format!("书源字段类型错误: {e}")])?;
    let errors = validate_book_source(&source);
    if errors.is_empty() {
        Ok(source)
    } else {
        Err(errors)
    }
}

/// 校验已反序列化好的书源对象；返回空 Vec 表示合法。
pub fn validate_book_source(source: &BookSource) -> Vec<String> {
    let mut errors: Vec<String> = Vec::new();

    if source.id.trim().is_empty() {
        errors.push("缺少 id".to_string());
    }
    if source.name.trim().is_empty() {
        errors.push("缺少 name".to_string());
    }

    let base = source.base_url.trim();
    if base.is_empty() {
        errors.push("缺少 base_url".to_string());
    } else {
        match Url::parse(base) {
            Ok(u) => {
                if !matches!(u.scheme(), "http" | "https") {
                    errors.push(format!("base_url 必须以 http:// 或 https:// 开头: {base}"));
                } else if u.host_str().map(|h| h.is_empty()).unwrap_or(true) {
                    errors.push(format!("base_url 缺少主机名: {base}"));
                }
            }
            Err(e) => errors.push(format!("base_url 不是合法网址 `{base}`: {e}")),
        }
    }

    let charset = source.charset.trim();
    if !charset.is_empty()
        && !charset.eq_ignore_ascii_case("auto")
        && !charset.eq_ignore_ascii_case("detect")
        && lookup_encoding(charset).is_none()
    {
        errors.push(format!("不支持的 charset `{charset}`"));
    }

    for (k, v) in &source.headers {
        if let Err(e) = validate_header(k, v) {
            errors.push(format!("headers: {e}"));
        }
    }

    if let Some(script) = &source.script {
        if let Err(e) = validate_script_shape(script) {
            errors.push(format!("script: {e}"));
        }
    }

    // 规则串校验辅助：空串由必填逻辑单独处理
    fn check_rule(errors: &mut Vec<String>, label: &str, rule: &str, required: bool) {
        if rule.trim().is_empty() {
            if required {
                errors.push(format!("{label} 不能为空"));
            }
            return;
        }
        if let Err(e) = validate_rule_syntax(rule) {
            errors.push(format!("{label}: {e}"));
        }
    }
    fn check_list(errors: &mut Vec<String>, label: &str, rule: &str) {
        if rule.trim().is_empty() {
            errors.push(format!("{label} 不能为空"));
            return;
        }
        if let Err(e) = validate_list_rule_syntax(rule) {
            errors.push(format!("{label}: {e}"));
        }
    }
    fn check_template(errors: &mut Vec<String>, label: &str, tpl: &str, required: bool) {
        if tpl.trim().is_empty() {
            if required {
                errors.push(format!("{label} 不能为空"));
            }
            return;
        }
        if let Err(e) = validate_template_syntax(tpl) {
            errors.push(format!("{label}: {e}"));
        }
    }

    match &source.search {
        None => errors.push("缺少 search 规则".to_string()),
        Some(r) => {
            let method = r.method.trim();
            if !method.is_empty() && !method.eq_ignore_ascii_case("GET") {
                errors.push(format!("search.method 目前仅支持 GET（收到 `{method}`）"));
            }
            check_template(&mut errors, "search.url", &r.url, true);
            check_list(&mut errors, "search.list", &r.list);
            check_rule(&mut errors, "search.name", &r.name, true);
            check_rule(&mut errors, "search.book_url", &r.book_url, true);
            check_rule(&mut errors, "search.author", &r.author, false);
            check_rule(&mut errors, "search.cover", &r.cover, false);
            check_rule(&mut errors, "search.intro", &r.intro, false);
            check_rule(&mut errors, "search.kind", &r.kind, false);
            check_rule(&mut errors, "search.last_chapter", &r.last_chapter, false);
        }
    }

    match &source.book {
        None => errors.push("缺少 book 规则".to_string()),
        Some(r) => {
            check_template(&mut errors, "book.url", &r.url, false);
            check_rule(&mut errors, "book.name", &r.name, true);
            check_rule(&mut errors, "book.author", &r.author, false);
            check_rule(&mut errors, "book.cover", &r.cover, false);
            check_rule(&mut errors, "book.intro", &r.intro, false);
            check_rule(&mut errors, "book.kind", &r.kind, false);
            check_rule(&mut errors, "book.last_chapter", &r.last_chapter, false);
        }
    }

    match &source.toc {
        None => errors.push("缺少 toc 规则".to_string()),
        Some(r) => {
            check_template(&mut errors, "toc.url", &r.url, false);
            check_list(&mut errors, "toc.list", &r.list);
            check_rule(&mut errors, "toc.chapter_name", &r.chapter_name, false);
            check_rule(&mut errors, "toc.chapter_url", &r.chapter_url, false);
            check_rule(&mut errors, "toc.is_volume", &r.is_volume, false);
        }
    }

    match &source.content {
        None => errors.push("缺少 content 规则".to_string()),
        Some(r) => {
            check_template(&mut errors, "content.url", &r.url, false);
            check_rule(&mut errors, "content.content", &r.content, true);
            check_rule(&mut errors, "content.title", &r.title, false);
            check_rule(&mut errors, "content.next_url", &r.next_url, false);
            for (i, spec) in r.replace_regex.iter().enumerate() {
                let pattern = spec.split_once("##").map(|(p, _)| p).unwrap_or(spec).trim();
                if pattern.is_empty() {
                    errors.push(format!("content.replace_regex[{i}] 正则模式为空"));
                    continue;
                }
                if let Err(e) = Regex::new(pattern) {
                    errors.push(format!("content.replace_regex[{i}] 正则无效: {e}"));
                }
            }
        }
    }

    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_json() -> String {
        r#"{
          "id": "source-id",
          "name": "示例书源",
          "group": "默认",
          "enabled": true,
          "base_url": "https://example.com",
          "charset": "utf-8",
          "headers": {"User-Agent": "UA/1.0", "Referer": "https://example.com"},
          "search": {
            "url": "{{base}}/search?q={{key}}&page={{page}}",
            "method": "GET",
            "list": "css:.book-list li",
            "name": "css:h3 a@text",
            "author": "css:.author@text",
            "cover": "css:img@src",
            "intro": "css:.intro@text",
            "kind": "css:.tag@text",
            "last_chapter": "css:.latest@text",
            "book_url": "css:h3 a@href"
          },
          "book": {
            "name": "css:h1@text", "author": "css:.author@text", "cover": "css:.cover@src",
            "intro": "css:.intro@text", "kind": "css:.kind@text", "last_chapter": "css:.latest@text"
          },
          "toc": {
            "url": "{{base}}{{book_url}}",
            "list": "css:#list dd a",
            "chapter_name": "css:@text",
            "chapter_url": "css:@href",
            "is_volume": "css:.volume@text"
          },
          "content": {
            "url": "{{base}}{{chapter_url}}",
            "content": "css:#content@html",
            "next_url": "css:a.next@href",
            "replace_regex": ["广告.*?请收藏", "<br\\s*/?>\\n", "第(\\d+)章##第$1章"],
            "purify": true
          },
          "comment": "扩展字段应被忽略"
        }"#
        .to_string()
    }

    #[test]
    fn design_example_is_valid() {
        let src = validate_source(&valid_json()).expect("DESIGN 示例应通过校验");
        assert_eq!(src.id, "source-id");
        assert_eq!(src.name, "示例书源");
        assert_eq!(src.group_name, "默认");
        assert_eq!(src.search.unwrap().method, "GET");
        assert_eq!(src.content.unwrap().replace_regex.len(), 3);
    }

    #[test]
    fn json_syntax_and_type_errors() {
        let errs = validate_source("{not json").unwrap_err();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].contains("JSON 解析失败"));

        let errs = validate_source("[]").unwrap_err();
        assert!(errs[0].contains("顶层必须是对象"));

        let errs = validate_source(r#"{"id": 123}"#).unwrap_err();
        assert!(errs[0].contains("字段类型错误"));
    }

    #[test]
    fn missing_required_parts_are_all_reported() {
        let errs = validate_source("{}").unwrap_err();
        let joined = errs.join("\n");
        assert!(joined.contains("缺少 id"));
        assert!(joined.contains("缺少 name"));
        assert!(joined.contains("缺少 base_url"));
        assert!(joined.contains("缺少 search 规则"));
        assert!(joined.contains("缺少 book 规则"));
        assert!(joined.contains("缺少 toc 规则"));
        assert!(joined.contains("缺少 content 规则"));
    }

    #[test]
    fn invalid_values_reported() {
        let mut v: serde_json::Value = serde_json::from_str(&valid_json()).unwrap();
        v["base_url"] = serde_json::json!("ftp://example.com");
        v["charset"] = serde_json::json!("not-a-charset");
        v["headers"]["Bad Header"] = serde_json::json!("x");
        v["search"]["method"] = serde_json::json!("POST");
        v["search"]["url"] = serde_json::json!("{{base}}/s?q={{unknown}}");
        v["search"]["list"] = serde_json::json!("css:div >");
        v["search"]["name"] = serde_json::json!("regex:([a-z");
        v["toc"]["list"] = serde_json::json!("");
        v["content"]["content"] = serde_json::json!("");
        v["content"]["replace_regex"] = serde_json::json!(["([a-z"]);
        v["script"] = serde_json::json!("oops");
        let errs = validate_source(&v.to_string()).unwrap_err();
        let joined = errs.join("\n");
        assert!(joined.contains("base_url 必须以 http"), "{joined}");
        assert!(joined.contains("不支持的 charset"), "{joined}");
        assert!(joined.contains("请求头名称不合法"), "{joined}");
        assert!(joined.contains("仅支持 GET"), "{joined}");
        assert!(joined.contains("未知模板变量"), "{joined}");
        assert!(joined.contains("CSS 选择器无效"), "{joined}");
        assert!(joined.contains("正则无效"), "{joined}");
        assert!(joined.contains("toc.list 不能为空"), "{joined}");
        assert!(joined.contains("content.content 不能为空"), "{joined}");
        assert!(joined.contains("replace_regex[0]"), "{joined}");
        assert!(joined.contains("script 必须是对象"), "{joined}");
    }

    #[test]
    fn blank_required_search_fields() {
        let mut v: serde_json::Value = serde_json::from_str(&valid_json()).unwrap();
        v["search"]["name"] = serde_json::json!("  ");
        v["search"]["book_url"] = serde_json::json!("");
        v["book"]["name"] = serde_json::json!("");
        let errs = validate_source(&v.to_string()).unwrap_err();
        let joined = errs.join("\n");
        assert!(joined.contains("search.name 不能为空"));
        assert!(joined.contains("search.book_url 不能为空"));
        assert!(joined.contains("book.name 不能为空"));
    }

    #[test]
    fn gbk_charset_and_unknown_fields_allowed() {
        let mut v: serde_json::Value = serde_json::from_str(&valid_json()).unwrap();
        v["charset"] = serde_json::json!("gbk");
        v["extra"] = serde_json::json!({"anything": [1, 2, 3]});
        v["search"]["extra_rule"] = serde_json::json!("ignored");
        assert!(validate_source(&v.to_string()).is_ok());
    }
}

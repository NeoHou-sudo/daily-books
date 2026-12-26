//! 书源 handlers：CRUD / 校验 / 导入 / 搜索 / 详情 / 目录 / 正文（带缓存）/ 清缓存。

use crate::{
    err, get_opt_i64, get_opt_str, require_str, to_json, AppService,
};
use dailybooks_scraper::BookSource as RuleSource;
use dailybooks_store as store;
use rusqlite::Connection;
use serde_json::{json, Map, Value};

pub(crate) fn handle(svc: &AppService, method: &str, params: &Value) -> Option<Value> {
    let result = match method {
        "sources.list" => sources_list(svc),
        "sources.get" => sources_get(svc, params),
        "sources.validate" => sources_validate(params),
        "sources.save" => sources_save(svc, params),
        "sources.delete" => sources_delete(svc, params),
        "sources.toggle" => sources_toggle(svc, params),
        "sources.import" => sources_import(svc, params),
        "sources.search" => sources_search(svc, params),
        "sources.book_info" => sources_book_info(svc, params),
        "sources.toc" => sources_toc(svc, params),
        "sources.content" => sources_content(svc, params),
        "sources.clear_cache" => sources_clear_cache(svc, params),
        _ => return None,
    };
    Some(match result {
        Ok(value) => value,
        Err(message) => err(message),
    })
}

fn json_bool_value(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|i| i != 0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn generate_source_id(value: &Value) -> String {
    use sha2::{Digest, Sha256};
    let text = serde_json::to_string(value).unwrap_or_default();
    let digest = Sha256::digest(text.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("src-{hex}")
}

fn merge_outer_meta(rule: &mut Value, outer: &Map<String, Value>) -> Result<(), String> {
    let Some(obj) = rule.as_object_mut() else {
        return Err("书源规则必须是一个 JSON 对象".to_string());
    };
    for (outer_key, inner_key) in [
        ("id", "id"),
        ("name", "name"),
        ("group", "group"),
        ("group_name", "group_name"),
        ("enabled", "enabled"),
    ] {
        let Some(value) = outer.get(outer_key) else {
            continue;
        };
        let target_key = if outer_key == "group_name" && obj.contains_key("group") {
            "group"
        } else {
            inner_key
        };
        let present = obj
            .get(target_key)
            .map(|existing| match existing {
                Value::Null => false,
                Value::String(s) => !s.trim().is_empty(),
                _ => true,
            })
            .unwrap_or(false);
        if !present {
            obj.insert(target_key.to_string(), value.clone());
        }
    }
    Ok(())
}

/// 把导入 / 保存的入参（规则对象、`rule_json` 字符串或数据库记录形状）统一成书源对象。
fn extract_import_rule(item: &Value) -> Result<Value, String> {
    let Some(obj) = item.as_object() else {
        return Err("书源规则必须是一个 JSON 对象".to_string());
    };
    let looks_like_rule = obj.contains_key("base_url") || obj.contains_key("search");
    if looks_like_rule {
        return Ok(item.clone());
    }
    if let Some(inner) = obj.get("rule_json") {
        let mut rule = match inner {
            Value::String(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return Err("书源 rule_json 不能为空".to_string());
                }
                serde_json::from_str::<Value>(trimmed)
                    .map_err(|e| format!("JSON 解析失败：{e}"))?
            }
            Value::Object(_) => inner.clone(),
            _ => return Err("书源 rule_json 必须是字符串或对象".to_string()),
        };
        merge_outer_meta(&mut rule, obj)?;
        return Ok(rule);
    }
    Ok(item.clone())
}

fn parse_rule_param(params: &Value) -> Result<Value, String> {
    let raw = match params.get("rule_json") {
        Some(Value::Null) | None => params.get("source").cloned(),
        Some(value) => Some(value.clone()),
    };
    let raw = raw.ok_or_else(|| "请提供书源规则 rule_json 或 source".to_string())?;
    let parsed = match raw {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err("书源 JSON 不能为空".to_string());
            }
            serde_json::from_str::<Value>(trimmed).map_err(|e| format!("JSON 解析失败：{e}"))?
        }
        other => other,
    };
    extract_import_rule(&parsed)
}

fn prepare_rule(
    mut value: Value,
    existing: Option<&store::BookSource>,
) -> Result<store::BookSource, Vec<String>> {
    let generated_id = generate_source_id(&value);
    let Some(obj) = value.as_object_mut() else {
        return Err(vec!["书源规则必须是一个 JSON 对象".to_string()]);
    };

    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| existing.map(|s| s.id.clone()))
        .unwrap_or(generated_id);
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| existing.map(|s| s.name.clone()))
        .unwrap_or_default();
    let group = ["group", "group_name"]
        .iter()
        .find_map(|key| {
            obj.get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .or_else(|| existing.map(|s| s.group_name.clone()))
        .unwrap_or_else(|| dailybooks_scraper::DEFAULT_GROUP.to_string());
    let enabled = obj
        .get("enabled")
        .and_then(json_bool_value)
        .or_else(|| existing.map(|s| s.enabled))
        .unwrap_or(true);
    let base_cleaned = obj
        .get("base_url")
        .and_then(Value::as_str)
        .map(|s| s.trim().trim_end_matches('/').to_string());

    if let Some(base) = base_cleaned {
        obj.insert("base_url".to_string(), Value::String(base));
    }
    obj.insert("id".to_string(), Value::String(id.clone()));
    obj.insert("name".to_string(), Value::String(name.clone()));
    obj.insert("group".to_string(), Value::String(group.clone()));
    obj.remove("group_name");
    obj.insert("enabled".to_string(), Value::Bool(enabled));

    let rule_json = match serde_json::to_string(&value) {
        Ok(text) => text,
        Err(e) => return Err(vec![format!("序列化书源失败：{e}")]),
    };
    if let Err(errors) = dailybooks_scraper::validate_source(&rule_json) {
        return Err(errors);
    }
    Ok(store::BookSource {
        id,
        name,
        group_name: group,
        enabled,
        rule_json,
        updated_at: existing.map(|s| s.updated_at).unwrap_or(0.0),
    })
}

fn invalid_response(prefix: &str, errors: Vec<String>) -> Value {
    let message = if errors.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}：{}", errors.join("；"))
    };
    json!({"ok": false, "error": message, "errors": errors})
}

fn load_source_rule(
    conn: &Connection,
    id: &str,
) -> Result<(store::BookSource, RuleSource), String> {
    let record = store::get_source(conn, id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "书源不存在".to_string())?;
    let mut rule = dailybooks_scraper::validate_source(&record.rule_json)
        .map_err(|errors| format!("书源规则不合法：{}", errors.join("；")))?;
    rule.id = record.id.clone();
    if !record.name.trim().is_empty() {
        rule.name = record.name.clone();
    }
    if !record.group_name.trim().is_empty() {
        rule.group_name = record.group_name.clone();
    }
    // 启用状态以数据库记录为准（toggle 只改记录，不改 rule_json）。
    rule.enabled = record.enabled;
    Ok((record, rule))
}

// ------------------------------------------------------------------ CRUD

fn sources_list(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let items = store::list_sources(&conn).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "items": items}))
}

fn sources_get(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = require_str(params, "id", "缺少书源 id")?;
    let record = store::get_source(&conn, &id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "书源不存在".to_string())?;
    let parsed = serde_json::from_str::<Value>(&record.rule_json).unwrap_or(Value::Null);
    let mut obj = match parsed {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    obj.insert("id".to_string(), Value::String(record.id.clone()));
    obj.insert("name".to_string(), Value::String(record.name.clone()));
    obj.insert("group".to_string(), Value::String(record.group_name.clone()));
    obj.insert(
        "group_name".to_string(),
        Value::String(record.group_name.clone()),
    );
    obj.insert("enabled".to_string(), Value::Bool(record.enabled));
    obj.insert(
        "rule_json".to_string(),
        Value::String(record.rule_json.clone()),
    );
    obj.insert("raw".to_string(), Value::String(record.rule_json.clone()));
    obj.insert("updated_at".to_string(), json!(record.updated_at));
    Ok(json!({"ok": true, "source": Value::Object(obj)}))
}

fn sources_validate(params: &Value) -> Result<Value, String> {
    let rule_value = match parse_rule_param(params) {
        Ok(value) => value,
        Err(message) => return Ok(invalid_response("书源校验未通过", vec![message])),
    };
    let rule_json = match serde_json::to_string(&rule_value) {
        Ok(text) => text,
        Err(e) => {
            return Ok(invalid_response(
                "书源校验未通过",
                vec![format!("序列化书源失败：{e}")],
            ))
        }
    };
    match dailybooks_scraper::validate_source(&rule_json) {
        Ok(source) => {
            let source_val = to_json(&source)?;
            Ok(json!({"ok": true, "errors": [], "source": source_val}))
        }
        Err(errors) => Ok(invalid_response("书源校验未通过", errors)),
    }
}

fn sources_save(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let rule_value = match parse_rule_param(params) {
        Ok(value) => value,
        Err(message) => return Ok(invalid_response("书源校验失败", vec![message])),
    };
    let candidate_id = rule_value
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let existing = match candidate_id {
        Some(id) => store::get_source(&conn, &id).map_err(|e| e.to_string())?,
        None => None,
    };
    let prepared = match prepare_rule(rule_value, existing.as_ref()) {
        Ok(source) => source,
        Err(errors) => return Ok(invalid_response("书源校验失败", errors)),
    };
    let id = store::save_source(&conn, &prepared).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "id": id}))
}

fn sources_delete(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = require_str(params, "id", "缺少书源 id")?;
    let deleted = store::delete_source(&conn, &id).map_err(|e| e.to_string())?;
    if !deleted {
        return Err("书源不存在".to_string());
    }
    Ok(json!({"ok": true}))
}

fn sources_toggle(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = require_str(params, "id", "缺少书源 id")?;
    let enabled = crate::get_opt_bool(params, "enabled")?
        .ok_or_else(|| "缺少参数 enabled".to_string())?;
    store::toggle_source(&conn, &id, enabled).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true}))
}

// ------------------------------------------------------------------ 导入

fn expand_import_input(params: &Value) -> Result<Vec<Value>, String> {
    if let Some(sources) = params.get("sources").filter(|v| !v.is_null()) {
        let arr = sources
            .as_array()
            .ok_or_else(|| "sources 必须是数组".to_string())?;
        return Ok(arr.clone());
    }
    let raw = params
        .get("rule_json")
        .ok_or_else(|| "请提供 rule_json 或 sources 数组".to_string())?;
    let val = match raw {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err("书源 JSON 不能为空".to_string());
            }
            serde_json::from_str::<Value>(trimmed).map_err(|e| format!("JSON 解析失败：{e}"))?
        }
        other => other.clone(),
    };

    fn push_items(value: &Value, out: &mut Vec<Value>) -> Result<(), String> {
        match value {
            Value::Array(arr) => {
                for item in arr {
                    match item {
                        Value::String(text) => {
                            let trimmed = text.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            match serde_json::from_str::<Value>(trimmed) {
                                Ok(parsed) => push_items(&parsed, out)?,
                                Err(_) => out.push(item.clone()),
                            }
                        }
                        other => out.push(other.clone()),
                    }
                }
                Ok(())
            }
            Value::Object(obj) => {
                let looks_like_rule = obj.contains_key("base_url") || obj.contains_key("search");
                if !looks_like_rule && obj.get("sources").map(Value::is_array).unwrap_or(false) {
                    if let Some(arr) = obj.get("sources").and_then(Value::as_array) {
                        for item in arr {
                            push_items(item, out)?;
                        }
                        return Ok(());
                    }
                }
                out.push(value.clone());
                Ok(())
            }
            Value::String(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return Err("书源 JSON 不能为空".to_string());
                }
                let parsed = serde_json::from_str::<Value>(trimmed)
                    .map_err(|e| format!("JSON 解析失败：{e}"))?;
                push_items(&parsed, out)
            }
            other => {
                out.push(other.clone());
                Ok(())
            }
        }
    }

    let mut out = Vec::new();
    push_items(&val, &mut out)?;
    Ok(out)
}

fn sources_import(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let items = expand_import_input(params)?;
    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut errors: Vec<String> = Vec::new();

    for (idx, item) in items.iter().enumerate() {
        let display = item
            .as_object()
            .and_then(|obj| obj.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("第 {} 条", idx + 1));
        let rule_value = match extract_import_rule(item) {
            Ok(value) => value,
            Err(message) => {
                errors.push(format!("{display}：{message}"));
                continue;
            }
        };
        let prepared = match prepare_rule(rule_value, None) {
            Ok(source) => source,
            Err(errs) => {
                errors.push(format!("{display}：{}", errs.join("；")));
                continue;
            }
        };
        let exists = store::get_source(&conn, &prepared.id)
            .map_err(|e| e.to_string())?
            .is_some();
        if exists {
            skipped += 1;
            continue;
        }
        store::save_source(&conn, &prepared).map_err(|e| e.to_string())?;
        imported += 1;
    }

    Ok(json!({
        "ok": true,
        "imported": imported,
        "skipped": skipped,
        "errors": errors,
    }))
}

// ------------------------------------------------------------------ 抓取

fn sources_search(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let source_id = require_str(params, "source_id", "缺少书源 source_id")?;
    let keyword = require_str(params, "keyword", "请输入搜索关键词")?;
    let page = get_opt_i64(params, "page")?.unwrap_or(1).max(1) as u64;
    let (_record, rule) = load_source_rule(&conn, &source_id)?;
    let items = dailybooks_scraper::search(&rule, &keyword, page)
        .map_err(|e| e.user_message())?;
    Ok(json!({"ok": true, "items": items}))
}

fn sources_book_info(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let source_id = require_str(params, "source_id", "缺少书源 source_id")?;
    let book_url = require_str(params, "book_url", "缺少书籍地址 book_url")?;
    let (record, rule) = load_source_rule(&conn, &source_id)?;
    let info = dailybooks_scraper::book_info(&rule, &book_url).map_err(|e| e.user_message())?;
    let mut value = to_json(&info)?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("source_id".to_string(), Value::String(record.id));
    }
    Ok(json!({"ok": true, "book": value}))
}

fn sources_toc(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let source_id = require_str(params, "source_id", "缺少书源 source_id")?;
    let book_url = require_str(params, "book_url", "缺少书籍地址 book_url")?;
    let (_record, rule) = load_source_rule(&conn, &source_id)?;
    let chapters = dailybooks_scraper::toc(&rule, &book_url).map_err(|e| e.user_message())?;
    Ok(json!({"ok": true, "chapters": chapters}))
}

fn sources_content(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let source_id = require_str(params, "source_id", "缺少书源 source_id")?;
    let book_url = get_opt_str(params, "book_url")?.unwrap_or_default();
    let chapter_url_param = get_opt_str(params, "chapter_url")?.unwrap_or_default();
    let chapter_index_opt = get_opt_i64(params, "chapter_index")?;
    let title_param = get_opt_str(params, "title")?.unwrap_or_default();

    let (record, rule) = load_source_rule(&conn, &source_id)?;
    if !record.enabled {
        return Err("书源已停用，请先启用".to_string());
    }
    if chapter_url_param.is_empty() && chapter_index_opt.is_none() {
        return Err("缺少章节序号 chapter_index 或章节地址 chapter_url".to_string());
    }
    let index = chapter_index_opt.unwrap_or(0);
    if index < 0 {
        return Err("chapter_index 不能为负数".to_string());
    }

    let cache_eligible = chapter_index_opt.is_some() && !book_url.is_empty();
    if cache_eligible {
        if let Some(entry) = store::get_chapter_cache(&conn, &record.id, &book_url, index)
            .map_err(|e| e.to_string())?
        {
            return Ok(json!({
                "ok": true,
                "title": entry.title,
                "content": entry.content,
                "next_url": "",
                "chapter_index": index,
                "cached": true,
            }));
        }
    }

    let mut chapter_url = chapter_url_param;
    let mut fallback_title = title_param;
    if chapter_url.is_empty() {
        let chapters =
            dailybooks_scraper::toc(&rule, &book_url).map_err(|e| e.user_message())?;
        if chapters.is_empty() {
            return Err("目录为空，无法定位章节".to_string());
        }
        let target = index as usize;
        let chapter = chapters
            .iter()
            .find(|chapter| chapter.index == target)
            .or_else(|| chapters.get(target))
            .ok_or_else(|| format!("章节序号超出范围（共 {} 章）", chapters.len()))?;
        chapter_url = chapter.url.clone();
        if fallback_title.is_empty() {
            fallback_title = chapter.title.clone();
        }
    }

    let result = dailybooks_scraper::content(&rule, &chapter_url, &book_url)
        .map_err(|e| e.user_message())?;
    let title = if !result.title.trim().is_empty() {
        result.title.trim().to_string()
    } else if !fallback_title.trim().is_empty() {
        fallback_title.trim().to_string()
    } else {
        format!("第 {} 章", index + 1)
    };
    let text = result.content;

    if cache_eligible {
        let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
        let auto_cache = settings
            .get("source_auto_cache")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if auto_cache {
            let _ = store::put_chapter_cache(
                &conn,
                &store::ChapterCacheEntry {
                    source_id: record.id.clone(),
                    book_url: book_url.clone(),
                    chapter_index: index,
                    title: title.clone(),
                    content: text.clone(),
                    cached_at: 0.0,
                },
            );
        }
    }

    Ok(json!({
        "ok": true,
        "title": title,
        "content": text,
        "next_url": result.next_url,
        "chapter_index": index,
        "cached": false,
    }))
}

fn sources_clear_cache(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let source_id = get_opt_str(params, "source_id")?.filter(|s| !s.is_empty());
    let book_url = get_opt_str(params, "book_url")?.filter(|s| !s.is_empty());
    let removed = store::clear_chapter_cache(&conn, source_id.as_deref(), book_url.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "removed": removed}))
}

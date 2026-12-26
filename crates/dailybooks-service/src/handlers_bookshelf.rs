//! 书架 / 阅读进度 / 本地文件阅读 handlers。

use crate::{err, get_i64_or, get_opt_f64, get_opt_i64, get_opt_str, require_str, AppService};
use base64::Engine as _;
use dailybooks_store as store;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(crate) fn handle(svc: &AppService, method: &str, params: &Value) -> Option<Value> {
    let result = match method {
        "bookshelf.list" => bookshelf_list(svc, params),
        "bookshelf.groups" => bookshelf_groups(svc),
        "bookshelf.stats" => bookshelf_stats(svc),
        "bookshelf.add" => bookshelf_add(svc, params),
        "bookshelf.get" => bookshelf_get(svc, params),
        "bookshelf.update" => bookshelf_update(svc, params),
        "bookshelf.remove" => bookshelf_remove(svc, params),
        "bookshelf.batch" => bookshelf_batch(svc, params),
        "bookshelf.progress" => bookshelf_progress(svc, params),
        "bookshelf.progress.get" => bookshelf_progress_get(svc, params),
        "bookshelf.session.start" => bookshelf_session_start(svc, params),
        "bookshelf.session.end" => bookshelf_session_end(svc, params),
        "bookshelf.import_local" => bookshelf_import_local(svc, params),
        "reader.read_file" => reader_read_file(params),
        _ => return None,
    };
    Some(match result {
        Ok(value) => value,
        Err(message) => err(message),
    })
}

fn require_id(params: &Value, key: &str, missing: &str) -> Result<i64, String> {
    get_opt_i64(params, key)?.ok_or_else(|| missing.to_string())
}

fn validate_file(raw: &str, missing_msg: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(missing_msg.to_string());
    }
    let path = PathBuf::from(trimmed);
    let meta = std::fs::metadata(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("文件不存在：{trimmed}")
        } else {
            format!("无法读取文件信息：{e}")
        }
    })?;
    if !meta.is_file() {
        return Err(format!("不是普通文件：{trimmed}"));
    }
    Ok(path)
}

fn file_ext(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
}

fn file_title(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "未命名".to_string())
}

// ------------------------------------------------------------------ 书架

fn bookshelf_list(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let filter: store::BookshelfFilter = serde_json::from_value(params.clone())
        .map_err(|e| format!("书架筛选参数格式不正确：{e}"))?;
    let items = store::list_bookshelf(&conn, &filter).map_err(|e| e.to_string())?;
    let total = items.len();
    Ok(json!({"ok": true, "items": items, "total": total}))
}

fn bookshelf_groups(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let items = store::groups(&conn).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "items": items}))
}

fn bookshelf_stats(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let stats = store::stats(&conn).map_err(|e| e.to_string())?;
    let mut value = serde_json::to_value(&stats)
        .map_err(|e| format!("序列化书架统计失败：{e}"))?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("ok".to_string(), Value::Bool(true));
    }
    Ok(value)
}

fn bookshelf_add(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let input: store::NewBookshelfBook = serde_json::from_value(params.clone())
        .map_err(|e| format!("书架参数格式不正确：{e}"))?;
    let item = store::add_book(&conn, &input).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "item": item}))
}

fn bookshelf_get(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = require_id(params, "id", "缺少书架条目 id")?;
    let item = store::get_book(&conn, id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("书架条目不存在（id={id}）"))?;
    let progress = store::get_progress(&conn, id).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "item": item, "progress": progress}))
}

fn bookshelf_update(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = require_id(params, "id", "缺少书架条目 id")?;
    let patch: store::BookshelfPatch = serde_json::from_value(params.clone())
        .map_err(|e| format!("书架更新参数格式不正确：{e}"))?;
    let item = store::update_book(&conn, id, &patch).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "item": item}))
}

fn bookshelf_remove(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = require_id(params, "id", "缺少书架条目 id")?;
    let removed = store::remove_book(&conn, id).map_err(|e| e.to_string())?;
    if !removed {
        return Err(format!("书架条目不存在（id={id}）"));
    }
    Ok(json!({"ok": true}))
}

fn parse_ids(params: &Value) -> Result<Vec<i64>, String> {
    let arr = params
        .get("ids")
        .and_then(Value::as_array)
        .ok_or_else(|| "参数 ids 必须是数字数组".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, value) in arr.iter().enumerate() {
        let parsed = match value {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        };
        let id = parsed.ok_or_else(|| format!("参数 ids 的第 {} 项不是有效数字", idx + 1))?;
        out.push(id);
    }
    Ok(out)
}

fn bookshelf_batch(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let ids = parse_ids(params)?;
    let action = require_str(params, "action", "缺少参数 action（update 或 delete）")?;
    match action.as_str() {
        "update" => {
            let patch_value = params
                .get("patch")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| json!({}));
            let patch: store::BookshelfPatch = serde_json::from_value(patch_value)
                .map_err(|e| format!("批量更新参数 patch 格式不正确：{e}"))?;
            let affected = store::batch_update(&conn, &ids, &patch).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "affected": affected}))
        }
        "delete" => {
            let affected = store::batch_delete(&conn, &ids).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "affected": affected}))
        }
        _ => Err("action 仅支持 update 或 delete".to_string()),
    }
}

fn progress_input(params: &Value) -> Result<store::ProgressInput, String> {
    Ok(store::ProgressInput {
        chapter_index: get_opt_i64(params, "chapter_index")?,
        chapter_title: get_opt_str(params, "chapter_title")?,
        page_index: get_opt_i64(params, "page_index")?,
        total_pages: get_opt_i64(params, "total_pages")?,
        percent: get_opt_f64(params, "percent")?,
        locator: get_opt_str(params, "locator")?,
    })
}

fn bookshelf_progress(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let book_id = require_id(params, "book_id", "缺少 book_id")?;
    let input = progress_input(params)?;
    let progress = store::save_progress(&conn, book_id, &input).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "progress": progress}))
}

fn bookshelf_progress_get(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let book_id = require_id(params, "book_id", "缺少 book_id")?;
    let progress = store::get_progress(&conn, book_id).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "progress": progress}))
}

fn bookshelf_session_start(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let book_id = require_id(params, "book_id", "缺少 book_id")?;
    let chapter = get_i64_or(params, "chapter_index", 0)?;
    let session_id = store::start_session(&conn, book_id, chapter).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "session_id": session_id}))
}

fn bookshelf_session_end(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let session_id = require_id(params, "session_id", "缺少 session_id")?;
    let chapter = get_i64_or(params, "chapter_index", 0)?;
    let seconds = get_i64_or(params, "seconds", 0)?;
    store::end_session(&conn, session_id, chapter, seconds).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true}))
}

fn bookshelf_import_local(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let raw_path = require_str(params, "path", "请提供本地文件路径 path")?;
    let path = validate_file(&raw_path, "请提供本地文件路径 path")?;
    let ext = file_ext(&path);
    if !["epub", "pdf", "txt"].contains(&ext.as_str()) {
        let shown = if ext.is_empty() {
            "未知".to_string()
        } else {
            ext.clone()
        };
        return Err(format!(
            "仅支持 epub / pdf / txt 文件，收到：{shown}"
        ));
    }
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let default_group = settings
        .get("bookshelf_default_group")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(store::DEFAULT_GROUP);
    let param_title = match get_opt_str(params, "title")? {
        Some(t) if !t.is_empty() => Some(t),
        _ => None,
    };
    let mut title = param_title.clone().unwrap_or_else(|| file_title(&path));
    let mut author = get_opt_str(params, "author")?.unwrap_or_default();
    // EPUB 里自带书名 / 作者 / 封面：优先用书里的真实信息（读不到才退回文件名）。
    let mut epub_cover: Option<dailybooks_core::epub::CoverImage> = None;
    if ext == "epub" {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(meta) = dailybooks_core::epub::read_epub_meta(&bytes) {
                let meta_title = meta.title.trim().to_string();
                if param_title.is_none() && !meta_title.is_empty() {
                    title = meta_title;
                }
                let meta_author = meta.author.trim().to_string();
                if author.trim().is_empty() && !meta_author.is_empty() {
                    author = meta_author;
                }
                epub_cover = meta.cover;
            }
        }
    }
    let input = store::NewBookshelfBook {
        book_key: format!("local:{raw_path}"),
        title,
        author,
        cover: String::new(),
        category: "本地导入".to_string(),
        family: "other".to_string(),
        format: ext,
        file_path: raw_path,
        source_id: String::new(),
        source_url: String::new(),
        group_name: default_group.to_string(),
        status: "want".to_string(),
        starred: false,
        rating: 0.0,
        tags: json!([]),
        total_chapters: 0,
    };
    let item = store::add_book(&conn, &input).map_err(|e| e.to_string())?;
    // 有内嵌封面就顺手存成书架封面（失败不影响导入）。
    if let Some(cover) = epub_cover {
        let book_id = item.id;
        if book_id > 0 && !cover.bytes.is_empty() {
            let b64 = base64::engine::general_purpose::STANDARD.encode(&cover.bytes);
            let _ = crate::covers::set_cover(svc, book_id, &b64, &cover.mime);
        }
    }
    Ok(json!({"ok": true, "item": item}))
}

// ------------------------------------------------------------------ 阅读器文件

fn reader_read_file(params: &Value) -> Result<Value, String> {
    let raw_path = require_str(params, "path", "缺少文件路径 path")?;
    let path = validate_file(&raw_path, "缺少文件路径 path")?;
    let ext = file_ext(&path);
    let title = file_title(&path);
    match ext.as_str() {
        "txt" => {
            let bytes = std::fs::read(&path).map_err(|e| format!("读取文件失败：{e}"))?;
            let (text, _encoding) = dailybooks_scraper::decode_html(&bytes, None, None);
            Ok(json!({
                "ok": true,
                "format": "txt",
                "title": title,
                "text": text,
            }))
        }
        "epub" | "pdf" => {
            let bytes = std::fs::read(&path).map_err(|e| format!("读取文件失败：{e}"))?;
            let base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Ok(json!({
                "ok": true,
                "format": ext,
                "title": title,
                "base64": base64,
            }))
        }
        _ => {
            let shown = if ext.is_empty() {
                "未知".to_string()
            } else {
                ext
            };
            Err(format!(
                "不支持的文件格式：{shown}（仅支持 epub / pdf / txt）"
            ))
        }
    }
}

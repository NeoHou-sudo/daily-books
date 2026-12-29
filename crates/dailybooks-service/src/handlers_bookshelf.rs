//! 书架 / 阅读进度 / 本地文件阅读 handlers。

use crate::{err, get_i64_or, get_opt_bool, get_opt_f64, get_opt_i64, get_opt_str, require_str, AppService};
use base64::Engine as _;
use dailybooks_store as store;
use rusqlite::Connection;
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
        "legado.sync_read_time" => legado_sync_read_time(svc, params),
        "bookshelf.import_local" => bookshelf_import_local(svc, params),
        "bookshelf.fill_price" => bookshelf_fill_price(svc, params),
        "books.rate" => books_rate(svc, params),
        "stats.lifetime" => stats_lifetime(svc),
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

/// 按扩展名统计全书字数（TXT / EPUB）；PDF 记 0；读不到记 0（不猜）。
///
/// 返回 `Ok(0)` 表示「算了但没算出字数」，`Err` 只在「格式不受支持」时给出（调用方按 0 处理）。
fn count_file_words(path: &str) -> Result<i64, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let p = PathBuf::from(trimmed);
    let ext = file_ext(&p);
    let bytes = std::fs::read(&p).map_err(|e| format!("读取文件失败：{e}"))?;
    match ext.as_str() {
        "txt" => {
            // 与 `reader.read_file` 同一套解码：自动探测编码，再数非空白字符。
            let (text, _encoding) = dailybooks_scraper::decode_html(&bytes, None, None);
            Ok(count_text_words(&text))
        }
        "epub" => dailybooks_core::epub::count_words(&bytes)
            .map_err(|e| format!("统计 EPUB 字数失败：{e}")),
        // v3.7：MOBI / AZW3 先转成 EPUB 再数字数（转不了就当 0，不拦导入）。
        "mobi" | "azw3" | "azw" | "prc" => Ok(dailybooks_core::mobi_convert::mobi_to_epub(&bytes)
            .ok()
            .and_then(|c| dailybooks_core::epub::count_words(&c.epub).ok())
            .unwrap_or(0)),
        "pdf" => Ok(0),
        _ => Ok(0),
    }
}

/// 统计「非空白字符」：中文按字、英文按字母，标点也算。
fn count_text_words(text: &str) -> i64 {
    text.chars().filter(|c| !c.is_whitespace()).count() as i64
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
    // `download: true`：写完书架后立即排队后台下载（推荐卡片 / 详情页 / 搜索结果统一走这一条）。
    // 只读这一个可选字段，其余入参原样透传。
    let want_download = params
        .get("download")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // 没显式传 word_count 且带本地文件时，按扩展名算全书字数（PDF 记 0）。
    let input = if input.word_count > 0 || input.file_path.trim().is_empty() {
        input
    } else {
        let mut input = input;
        input.word_count = count_file_words(&input.file_path).unwrap_or(0);
        input
    };
    let item = store::add_book(&conn, &input).map_err(|e| e.to_string())?;
    // 先关掉这个连接再入队：下载线程自己会再开一个。
    drop(conn);
    let mut download_error: Option<String> = None;
    let job_id = if want_download {
        // 幂等：入架按书名判重，下载线程里的自动入架也会再判一次重，重复点只下载一份。
        let request = crate::download_jobs::DownloadRequest {
            title: item.title.clone(),
            author: item.author.clone(),
            cover: item.cover.clone(),
            format: item.format.clone(),
        };
        let status = if item.status.trim().is_empty() {
            "want".to_string()
        } else {
            item.status.clone()
        };
        match crate::handlers_net::queue_download(
            svc,
            vec![request.title.clone()],
            vec![request],
            true,
            &status,
        ) {
            Ok(result) => Some(result["job_id"].as_str().unwrap_or("").to_string()),
            // 入架已经成功：下载排队失败要能看到中文原因，但整体仍算成功。
            Err(message) => {
                eprintln!("[书架] 排队下载失败：{message}");
                download_error = Some(message);
                None
            }
        }
    } else {
        None
    };
    let mut out = json!({"ok": true, "item": item});
    if let Some(id) = job_id {
        out["job_id"] = json!(id);
    }
    // v3.11 AC2：下载没排上队时给出中文原因（`ok` 仍为 true，条目已入架）。
    if let Some(reason) = download_error {
        out["download_error"] = json!(reason);
    }
    Ok(out)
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

/// v3.2 之前入架的老书没有字数：第一次开始阅读时补算一次，之后才能按进度折算字数。
fn ensure_word_count(conn: &Connection, book_id: i64) {
    let Ok(Some(book)) = store::get_book(conn, book_id) else {
        return;
    };
    if book.word_count > 0 || book.file_path.trim().is_empty() {
        return;
    }
    if let Ok(count) = count_file_words(&book.file_path) {
        if count > 0 {
            let _ = store::set_word_count(conn, book_id, count);
        }
    }
}

fn bookshelf_session_start(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let book_id = require_id(params, "book_id", "缺少 book_id")?;
    let chapter = get_i64_or(params, "chapter_index", 0)?;
    ensure_word_count(&conn, book_id);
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

fn legado_sync_read_time(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let book_key = require_str(params, "book_key", "缺少 book_key")?;
    let read_time_ms = get_i64_or(params, "read_time_ms", 0)?;
    let book_id = get_i64_or(params, "book_id", 0)?;
    let last_read_ms = get_i64_or(params, "last_read_ms", 0)?;
    let added = store::sync_legado_read(&conn, &book_key, book_id, read_time_ms, last_read_ms)
        .map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "added_seconds": added}))
}

fn bookshelf_import_local(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let raw_path = require_str(params, "path", "请提供本地文件路径 path")?;
    let path = validate_file(&raw_path, "请提供本地文件路径 path")?;
    let ext = file_ext(&path);
    if !["epub", "pdf", "txt", "mobi", "azw3", "azw", "prc"].contains(&ext.as_str()) {
        let shown = if ext.is_empty() {
            "未知".to_string()
        } else {
            ext.clone()
        };
        return Err(format!(
            "仅支持 epub / pdf / txt / mobi / azw3 文件，收到：{shown}"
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
    // MOBI / AZW3：书名 / 作者以书里自带的为准（文件名往往是一串乱码）。
    if matches!(ext.as_str(), "mobi" | "azw3" | "azw" | "prc") {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(converted) = dailybooks_core::mobi_convert::mobi_to_epub(&bytes) {
                if param_title.is_none() && !converted.title.trim().is_empty() {
                    title = converted.title;
                }
                if author.trim().is_empty() && !converted.author.trim().is_empty() {
                    author = converted.author;
                }
            }
        }
    }
    let word_count = count_file_words(&raw_path).unwrap_or(0);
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
        word_count,
        price: 0.0,
        price_source: String::new(),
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

// ------------------------------------------------------------------ 用户评分（v3.10 AC5）

/// `books.rate`：给用户自评分写库（v3.10 AC5）。
///
/// 参数 `{book_id, rating?, clear?}`：`clear=true` 回到「从未打过」；否则 `rating`
/// 必须是 0–5 的**整数**（0 星是明确的「我打了零分」，不是「没打过」，两者靠
/// `rating_set` 区分）。非整数 / 超范围直接报错，不静默截断。
fn books_rate(svc: &AppService, params: &Value) -> Result<Value, String> {
    let book_id = require_id(params, "book_id", "缺少参数 book_id")?;
    let conn = svc.conn()?;
    let clear = get_opt_bool(params, "clear")?.unwrap_or(false);
    if clear {
        store::set_user_rating(&conn, book_id, 0.0, true)
            .map_err(|e| e.to_string())?;
    } else {
        let rating = get_opt_f64(params, "rating")?
            .ok_or_else(|| "缺少参数 rating（0–5 的整数星）".to_string())?;
        if !rating.is_finite() {
            return Err("评分不是有效数字".to_string());
        }
        if (rating.round() - rating).abs() > 1e-6 {
            return Err("评分必须是整数星（1 星到 5 星，或明确的 0 星）".to_string());
        }
        if rating < 0.0 || rating > 5.0 {
            return Err("评分超出范围：只支持 0 到 5 星".to_string());
        }
        store::set_user_rating(&conn, book_id, rating, false)
            .map_err(|e| e.to_string())?;
    }
    let item = store::get_book(&conn, book_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("书架条目不存在（id={book_id}）"))?;
    Ok(json!({"ok": true, "item": item}))
}

// ------------------------------------------------------------------ 阅读生涯 / 补价

/// `stats.lifetime`：累计阅读时长 / 字数 / 本数 / 连续天数 / 节约金额 + 徽章。
fn stats_lifetime(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let stats = store::lifetime(&conn).map_err(|e| e.to_string())?;
    let mut value = serde_json::to_value(&stats)
        .map_err(|e| format!("序列化阅读生涯统计失败：{e}"))?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("ok".to_string(), Value::Bool(true));
    }
    Ok(value)
}

/// `bookshelf.fill_price`：给书架里缺价格的书按书名查当当补价。
///
/// 单本失败（网络不通 / 价格解析不出来）只记 `failed`，整体不失败。
fn bookshelf_fill_price(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let book_id = get_opt_i64(params, "id")?;
    let limit = get_i64_or(params, "limit", 10)?;
    let result = store::fill_price(&conn, book_id, limit, |title| {
        // 当当价：`¥23.00` 之类的文本，取不到价格返回 None。
        let price = dailybooks_net::book_detail::fetch_dangdang(title, 8.0);
        let text = price.get("price").and_then(Value::as_str).unwrap_or("");
        store::parse_price(text)
    })
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "ok": true,
        "updated": result.updated,
        "failed": result.failed,
        "skipped": result.skipped,
    }))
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
        // v3.7：MOBI / AZW3 现场转成 EPUB 再交给阅读页（epub.js 排版照常）。
        // `prc` 是 MOBI 的另一个后缀（安卓文件选择器有时会把它当扩展名）。
        "mobi" | "azw3" | "azw" | "prc" => {
            let bytes = std::fs::read(&path).map_err(|e| format!("读取文件失败：{e}"))?;
            let converted = dailybooks_core::mobi_convert::mobi_to_epub(&bytes)?;
            let base64 =
                base64::engine::general_purpose::STANDARD.encode(&converted.epub);
            let shown_title = if title.trim().is_empty() {
                converted.title
            } else {
                title
            };
            Ok(json!({
                "ok": true,
                "format": "epub",
                "title": shown_title,
                "author": converted.author,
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
                "不支持的文件格式：{shown}（支持 epub / pdf / txt / mobi / azw3）"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// 并发测试串行化：`AppService::new` 会改写全局 `DAILY_BOOKS_HOME`。
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn service() -> (AppService, std::sync::MutexGuard<'static, ()>) {
        let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().expect("创建临时数据目录失败");
        let svc = AppService::new(Some(dir.path().to_path_buf()))
            .expect("创建测试服务失败");
        // v3.11：队列默认用真实下载逻辑（会联网）；测试换成不联网的替身。
        svc.download_queue
            .set_runner(crate::download_jobs::noop_runner());
        Box::leak(Box::new(dir));
        (svc, guard)
    }

    #[test]
    fn lifetime_shape_and_chinese_errors() {
        let (svc, _guard) = service();
        let v = svc.dispatch("stats.lifetime", &json!({}));
        assert!(v["ok"].as_bool() == Some(true), "应成功：{v}");
        for key in [
            "total_seconds", "today_seconds", "streak_days", "books_total", "books_finished",
            "books_reading", "words_read", "money_saved",
        ] {
            assert!(v.get(key).is_some(), "缺字段 {key}：{v}");
        }
        let arr = v["achievements"].as_array().expect("achievements 应是数组");
        assert_eq!(arr.len(), 17, "应有 17 个徽章：{v}");
        for item in arr {
            for key in ["id", "title", "desc", "unlocked_at", "progress", "current", "target"] {
                assert!(item.get(key).is_some(), "徽章缺字段 {key}：{item}");
            }
            assert!(
                item["title"].as_str().map(|s| !s.is_empty()).unwrap_or(false),
                "标题应非空"
            );
        }
        // 空库：未达成的徽章解锁时间为 0。
        assert_eq!(arr[0]["unlocked_at"], 0.0, "空库不应解锁任何徽章");
    }

    #[test]
    fn bookshelf_add_carries_price_and_word_count() {
        let (svc, _guard) = service();
        let added = svc.dispatch(
            "bookshelf.add",
            &json!({"title": "三体", "price": 45.0, "price_source": "dangdang", "word_count": 100000}),
        );
        assert!(added["ok"].as_bool() == Some(true), "应成功：{added}");
        let item = &added["item"];
        assert_eq!(item["price"], 45.0, "书价应写入：{item}");
        assert_eq!(item["price_source"], "dangdang", "来源应写入：{item}");
        assert_eq!(item["word_count"], 100000, "字数应写入：{item}");

        // price <= 0 时不保存来源。
        let no_price = svc.dispatch(
            "bookshelf.add",
            &json!({"title": "无价书", "price": 0.0, "price_source": "douban"}),
        );
        assert_eq!(no_price["item"]["price"], 0.0, "0 价不应保存");
        assert_eq!(
            no_price["item"]["price_source"], "",
            "0 价不应保存来源"
        );
    }

    #[test]
    fn session_start_backfills_word_count_for_old_books() {
        let (svc, _guard) = service();
        let dir = svc.data_home();
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("老书.txt");
        std::fs::write(&path, "一二三四五六七八九十").expect("写测试文件失败");
        let added = svc.dispatch(
            "bookshelf.add",
            &json!({"title": "老书", "file_path": path.to_str().unwrap()}),
        );
        let id = added["item"]["id"].as_i64().expect("应有 id");
        // 模拟 v3.2 之前入架的老书：有文件路径但字数是 0。
        {
            let conn = svc.conn().expect("连接数据库失败");
            conn.execute("UPDATE bookshelf SET word_count = 0 WHERE id = ?1", [id])
                .expect("清字数失败");
        }
        let started = svc.dispatch("bookshelf.session.start", &json!({"book_id": id}));
        assert!(started["ok"].as_bool() == Some(true), "应成功：{started}");
        let got = svc.dispatch("bookshelf.get", &json!({"id": id}));
        assert_eq!(got["item"]["word_count"], 10, "应在开始阅读时补算字数：{got}");
    }

    #[test]
    fn import_local_counts_txt_words() {
        let (svc, _guard) = service();
        let dir = svc.data_home();
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("样本.txt");
        std::fs::write(&path, "这是一个测试。Hello, World!").expect("写测试文件失败");

        let imported = svc.dispatch(
            "bookshelf.import_local",
            &json!({"path": path.to_str().unwrap()}),
        );
        assert!(
            imported["ok"].as_bool() == Some(true),
            "导入应成功：{imported}"
        );
        // 「这是一个测试。」= 7 个非空白字符 + 「Hello,World!」= 12 = 19。
        assert_eq!(
            imported["item"]["word_count"], 19,
            "字数应为 19：{imported}"
        );

        // 不存在的文件：中文错误，不 panic。
        let missing = svc.dispatch(
            "bookshelf.import_local",
            &json!({"path": "/no/such/x.txt"}),
        );
        assert!(missing["ok"].as_bool() == Some(false), "应失败：{missing}");
        assert!(
            missing["error"].as_str().unwrap().contains("不存在"),
            "错误应中文说明：{missing}"
        );
    }

    #[test]
    fn fill_price_missing_book_is_chinese_error() {
        let (svc, _guard) = service();
        // 不存在的 id：整体返回 0（不报错），保持「失败跳过继续」的语义。
        let v = svc.dispatch("bookshelf.fill_price", &json!({"id": 99999}));
        assert!(v["ok"].as_bool() == Some(true), "空库补价应成功：{v}");
        assert_eq!(v["updated"], 0, "查不到书应不更新：{v}");

        // limit 传成字符串数字也能读。
        let v2 = svc.dispatch("bookshelf.fill_price", &json!({"limit": "5"}));
        assert!(v2["ok"].as_bool() == Some(true), "limit 字符串应兼容：{v2}");
    }

    /// 入架一本测试书，返回它的 id。
    fn add_one(svc: &AppService, title: &str) -> i64 {
        let added = svc.dispatch("bookshelf.add", &json!({"title": title}));
        assert_eq!(added["ok"], true, "{added}");
        added["item"]["id"].as_i64().expect("应有 id")
    }

    #[test]
    fn books_rate_zero_star_is_distinct_from_unrated() {
        let (svc, _guard) = service();
        let id = add_one(&svc, "地煞七十二变");

        // 未打过：rating_set 为 0。
        let first = svc.dispatch("bookshelf.get", &json!({"id": id}));
        assert_eq!(first["item"]["rating_set"], false, "{first}");
        assert_eq!(first["item"]["user_rating"], 0.0, "{first}");

        // 明确的 0 星：rating_set 必须是 1（不能和「未打过」混淆）。
        let zero = svc.dispatch("books.rate", &json!({"book_id": id, "rating": 0.0}));
        assert_eq!(zero["ok"], true, "{zero}");
        assert_eq!(zero["item"]["rating_set"], true, "0 星要算已评分：{zero}");
        assert_eq!(zero["item"]["user_rating"], 0.0, "{zero}");

        // 改成 4 星后，0 星不再是当前值。
        let four = svc.dispatch("books.rate", &json!({"book_id": id, "rating": 4.0}));
        assert_eq!(four["item"]["rating_set"], true, "{four}");
        assert_eq!(four["item"]["user_rating"], 4.0, "{four}");

        // 清除：回到「从未打过」，而不是「0 星」。
        let cleared = svc.dispatch("books.rate", &json!({"book_id": id, "clear": true}));
        assert_eq!(cleared["ok"], true, "{cleared}");
        assert_eq!(cleared["item"]["rating_set"], false, "清除后应回到未评分：{cleared}");
        assert_eq!(cleared["item"]["user_rating"], 0.0, "{cleared}");
    }

    #[test]
    fn books_rate_rejects_non_integer_and_out_of_range() {
        let (svc, _guard) = service();
        let id = add_one(&svc, "活着");
        // 2.5 星：不允许半星，报错且不写入。
        let half = svc.dispatch("books.rate", &json!({"book_id": id, "rating": 2.5}));
        assert_eq!(half["ok"], false, "{half}");
        assert!(half["error"].as_str().unwrap().contains("整数"), "{half}");
        // 7 星：超范围。
        let big = svc.dispatch("books.rate", &json!({"book_id": id, "rating": 7.0}));
        assert_eq!(big["ok"], false, "{big}");
        assert!(big["error"].as_str().unwrap().contains("范围"), "{big}");
        // 两条都被拒：仍然是「未评分」。
        let got = svc.dispatch("bookshelf.get", &json!({"id": id}));
        assert_eq!(got["item"]["rating_set"], false, "{got}");
        // 没有评分参数 / 缺 book_id：中文报错。
        let missing = svc.dispatch("books.rate", &json!({"book_id": id}));
        assert_eq!(missing["ok"], false, "{missing}");
        let no_id = svc.dispatch("books.rate", &json!({"rating": 3.0}));
        assert_eq!(no_id["ok"], false, "{no_id}");
        // 不存在的书：中文报错。
        let gone = svc.dispatch("books.rate", &json!({"book_id": 99999, "rating": 3.0}));
        assert_eq!(gone["ok"], false, "{gone}");
    }

    /// 离线写入「已登录过的 Z-Library 账号与额度」：不联网。
    fn seed_zlib(svc: &AppService) {
        let conn = svc.conn().expect("连接数据库失败");
        let key = svc.secret_key_path();
        store::set_secret_with_key(
            &conn,
            &key,
            dailybooks_core::config::SECRET_ZLIB_EMAIL,
            "t@example.com",
        )
        .expect("写邮箱失败");
        store::set_secret_with_key(
            &conn,
            &key,
            dailybooks_core::config::SECRET_ZLIB_PASSWORD,
            "secret",
        )
        .expect("写密码失败");
        store::set_state(
            &conn,
            "zlib_quota",
            &json!({
                "used": 0,
                "limit": 10,
                "remaining": 10,
                "reset_text": "明日 0 点",
                "checked_at": "2026-12-27 09:00",
            }),
        )
        .expect("写额度失败");
    }

    #[test]
    fn bookshelf_add_with_download_queues_one_job_only() {
        let (svc, _guard) = service();
        seed_zlib(&svc);
        // 带 download:true：入架 + 排队下载，返回里多一个 job_id。
        let added = svc.dispatch(
            "bookshelf.add",
            &json!({
                "title": "斗破苍穹",
                "author": "天蚕土豆",
                "cover": "https://img.example/a.jpg",
                "format": "epub",
                "download": true
            }),
        );
        assert_eq!(added["ok"], true, "{added}");
        assert_eq!(added["item"]["title"], "斗破苍穹");
        assert!(
            added["job_id"].as_str().is_some(),
            "入架下载要返回任务号：{added}"
        );
        assert_eq!(svc.download_jobs.lock().unwrap().len(), 1, "只应触发一次下载");

        // 再来一本：任务数 +1，而不是复用旧任务。
        let second = svc.dispatch(
            "bookshelf.add",
            &json!({"title": "剑来", "download": true}),
        );
        assert_eq!(second["ok"], true, "{second}");
        assert_ne!(second["job_id"], added["job_id"]);
        assert_eq!(svc.download_jobs.lock().unwrap().len(), 2);

        // 不带 download：只入架，不起下载线程。
        let plain = svc.dispatch("bookshelf.add", &json!({"title": "遮天"}));
        assert_eq!(plain["ok"], true, "{plain}");
        assert!(plain.get("job_id").is_none(), "不下载时不应返回任务号");
        assert_eq!(svc.download_jobs.lock().unwrap().len(), 2, "不下载不该起线程");

        // 额度用完时：入架成功，但下载排队失败，任务号留空。
        let conn = svc.conn().expect("连接数据库失败");
        store::set_state(
            &conn,
            "zlib_quota",
            &json!({"used": 10, "limit": 10, "remaining": 0, "reset_text": "", "checked_at": "2026-12-27 09:00"}),
        )
        .expect("写额度失败");
        drop(conn);
        {
            let mut guard = svc.zlib_quota.lock().unwrap();
            *guard = Some(dailybooks_net::zlib::Quota {
                used: 10,
                limit: 10,
                remaining: 0,
                checked_at: "2026-12-27 09:00".to_string(),
                ..Default::default()
            });
        }
        let blocked = svc.dispatch("bookshelf.add", &json!({"title": "额度用尽", "download": true}));
        assert_eq!(blocked["ok"], true, "入架本身应成功：{blocked}");
        assert!(blocked.get("job_id").is_none(), "额度用尽不该排队下载：{blocked}");
        assert_eq!(
            svc.download_jobs.lock().unwrap().len(),
            2,
            "额度用尽不该起线程"
        );
    }

    #[test]
    fn bookshelf_add_with_download_returns_download_error_when_quota_used_up() {
        let (svc, _guard) = service();
        seed_zlib(&svc);
        // 额度用完。
        let conn = svc.conn().expect("连接数据库失败");
        store::set_state(
            &conn,
            "zlib_quota",
            &json!({"used": 10, "limit": 10, "remaining": 0, "reset_text": "", "checked_at": "2026-12-27 09:00"}),
        )
        .expect("写额度失败");
        drop(conn);
        {
            let mut guard = svc.zlib_quota.lock().unwrap();
            *guard = Some(dailybooks_net::zlib::Quota {
                used: 10,
                limit: 10,
                remaining: 0,
                checked_at: "2026-12-27 09:00".to_string(),
                ..Default::default()
            });
        }
        // v3.11 AC2：入架成功（ok=true），但下载没排上队，返回体带 download_error。
        let blocked = svc.dispatch("bookshelf.add", &json!({"title": "额度用尽", "download": true}));
        assert_eq!(blocked["ok"], true, "入架本身应成功：{blocked}");
        assert_eq!(blocked["item"]["title"], "额度用尽", "{blocked}");
        assert!(blocked.get("job_id").is_none(), "{blocked}");
        assert!(
            blocked["download_error"]
                .as_str()
                .is_some_and(|s| s.contains("额度已用完")),
            "应给出中文原因：{blocked}"
        );
        // 不带 download：没有 download_error。
        let plain = svc.dispatch("bookshelf.add", &json!({"title": "额度用尽二"}));
        assert_eq!(plain["ok"], true, "{plain}");
        assert!(
            plain.get("download_error").is_none(),
            "不下载时不该有 download_error：{plain}"
        );
    }
}

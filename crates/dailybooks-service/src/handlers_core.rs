//! 基础 / 设置 / 口味 / 推荐书单 / 反馈 / 书库目录 handlers。

use crate::{
    err, get_i64_or, get_opt_bool, get_opt_i64, get_opt_str, require_str, to_json, AppService,
};
use dailybooks_core::model::{Book, Booklist, DoubanItem, Snapshot};
use dailybooks_core::{catalog, feedback, recommender, tags, taste, taxonomy};
use dailybooks_store as store;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

pub(crate) fn handle(svc: &AppService, method: &str, params: &Value) -> Option<Value> {
    let result = match method {
        "app.info" => app_info(svc),
        "settings.get" => settings_get(svc),
        "settings.update" => settings_update(svc, params),
        "taste.list" => taste_list(svc),
        "taste.reset" => taste_reset(svc),
        "app.check_update" => app_check_update(svc),
        "books.today" => books_today(svc, params),
        "books.refresh" => books_refresh(svc, params),
        "books.reshuffle" => books_reshuffle(svc, params),
        "books.refill" => books_refill(svc, params),
        "books.history" => books_history(svc, params),
        "books.fill_llm_why" => books_fill_llm_why(svc, params),
        "books.detail" => books_detail(svc, params),
        "books.related" => books_related(svc, params),
        "books.enrich_content" => books_enrich_content(svc, params),
        "feedback.list" => feedback_list(svc),
        "feedback.set" => feedback_set(svc, params),
        "feedback.remove" => feedback_remove(svc, params),
        "feedback.bias" => feedback_bias(svc),
        "catalog.tags" => catalog_tags(svc),
        "catalog.formats" => catalog_formats(svc),
        "catalog.search" => catalog_search(svc, params),
        "catalog.import" => catalog_import(svc, params),
        "catalog.stats" => catalog_stats(svc),
        "catalog.refresh_douban" => catalog_refresh_douban(svc),
        "catalog.seed_douban" => catalog_seed_douban(svc),
        "privacy.clear_history" => privacy_clear_history(svc, params),
        _ => return None,
    };
    Some(match result {
        Ok(value) => value,
        Err(message) => err(message),
    })
}

/// GitHub 最新 Release（固定仓库，不跟用户数据走）。
const GITHUB_LATEST_RELEASE: &str =
    "https://api.github.com/repos/NeoHou-sudo/daily-books/releases/latest";

/// `app.check_update`：查 GitHub 最新 Release，和当前版本比。
///
/// 只读、不下载：把新版本号、更新说明、安装包地址交给前端，由用户决定去不去下载页。
fn app_check_update(_svc: &AppService) -> Result<Value, String> {
    let data = dailybooks_net::http::get_json(GITHUB_LATEST_RELEASE, 8.0)
        .map_err(|e| format!("连不上 GitHub，请检查网络后重试（{e}）"))?;
    let tag = data
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if tag.is_empty() {
        let message = data
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("没有返回版本号");
        return Err(format!("GitHub 没有返回版本号：{message}"));
    }
    let current = env!("CARGO_PKG_VERSION").to_string();
    let latest = tag.trim_start_matches(['v', 'V']).to_string();
    let url = data
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let notes = data
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    // 优先给 arm64 安装包（体积小、大多数手机都能装），没有就用第一个 apk。
    let mut apk_url = String::new();
    let mut apk_arm64 = String::new();
    if let Some(assets) = data.get("assets").and_then(Value::as_array) {
        for asset in assets {
            let name = asset.get("name").and_then(Value::as_str).unwrap_or("");
            let download = asset
                .get("browser_download_url")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !name.ends_with(".apk") || download.is_empty() {
                continue;
            }
            if apk_url.is_empty() {
                apk_url = download.to_string();
            }
            if name.contains("arm64") && apk_arm64.is_empty() {
                apk_arm64 = download.to_string();
            }
        }
    }
    if !apk_arm64.is_empty() {
        apk_url = apk_arm64;
    }
    Ok(json!({
        "ok": true,
        "current": current,
        "latest": latest,
        "tag": tag,
        "has_update": version_newer(&latest, &current),
        "url": url,
        "notes": notes,
        "apk_url": apk_url,
    }))
}

/// 比较版本号：`latest` 比 `current` 新返回 true（按数字段比较，缺的段按 0）。
fn version_newer(latest: &str, current: &str) -> bool {
    fn parts(value: &str) -> Vec<u64> {
        value
            .trim()
            .trim_start_matches(['v', 'V'])
            .split(|c: char| c == '.' || c == '-' || c == '+' || c == ' ')
            .map(|item| item.parse::<u64>().unwrap_or(0))
            .collect()
    }
    let left = parts(latest);
    let right = parts(current);
    let len = left.len().max(right.len());
    for index in 0..len {
        let a = *left.get(index).unwrap_or(&0);
        let b = *right.get(index).unwrap_or(&0);
        if a != b {
            return a > b;
        }
    }
    false
}

fn platform_label() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        "android" => "Android",
        "ios" => "iOS",
        other => other,
    }
}

// ------------------------------------------------------------------ app / settings

fn app_info(svc: &AppService) -> Result<Value, String> {
    Ok(json!({
        "ok": true,
        "name": "每日书单 Daily Books",
        "version": env!("CARGO_PKG_VERSION"),
        "data_home": svc.data_home.to_string_lossy(),
        "db_path": svc.db_path.to_string_lossy(),
        "platform": platform_label(),
    }))
}

fn settings_get(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "settings": settings}))
}

fn settings_update(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    // `save_settings` 内部只接受白名单键并丢弃机密键。
    let settings = store::save_settings(&conn, params).map_err(|e| e.to_string())?;
    svc.apply_tts_settings(&settings);
    Ok(json!({"ok": true, "settings": settings}))
}

// ------------------------------------------------------------------ taste

fn taste_list(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let rows = taste::load_taste(&conn).map_err(|e| e.to_string())?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(tag_key, (alpha, beta))| {
            let bias = if alpha + beta > 0.0 {
                (alpha / (alpha + beta) * 100.0).round() / 100.0
            } else {
                0.5
            };
            json!({"tag_key": tag_key, "alpha": alpha, "beta": beta, "bias": bias})
        })
        .collect();
    Ok(json!({"ok": true, "items": items}))
}

fn taste_reset(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    taste::reset_taste(&conn).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true}))
}

// ------------------------------------------------------------------ books

fn settings_book_count(settings: &Value) -> i64 {
    settings
        .get("book_count")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
        })
        .unwrap_or(10)
        .clamp(1, 50)
}

fn resolve_book_count(params: &Value, settings: &Value) -> Result<usize, String> {
    let raw = match get_opt_i64(params, "count")? {
        Some(n) => n,
        None => settings_book_count(settings),
    };
    Ok(raw.clamp(1, 50) as usize)
}

fn load_douban_pool_explicit(home: &Path) -> Vec<DoubanItem> {
    let path = home.join("douban_pool.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<DoubanItem>>(&text).unwrap_or_default()
}

fn build_options(svc: &AppService, settings: &Value, count: usize) -> recommender::BuildOptions {
    let explore_ratio = settings
        .get("explore_ratio")
        .and_then(Value::as_f64)
        .filter(|f| f.is_finite())
        .unwrap_or(0.2);
    let zlib_base = settings
        .get("zlib_base")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    recommender::BuildOptions {
        count,
        allow_network: false,
        explore_ratio,
        today: String::new(),
        current_year: 0,
        zlib_base,
        douban_pool: load_douban_pool_explicit(&svc.data_home),
        searcher: None,
        // v3.4 AC10：成人词表过滤已移除，构建选项固定为不过滤。
        hide_adult: false,
    }
}

fn booklist_value(list: &Booklist) -> Value {
    json!({
        "ok": true,
        "day": list.day,
        "count": list.books.len() as i64,
        "books": list.books,
    })
}

fn books_today(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let want = resolve_book_count(params, &settings)?;
    let opts = build_options(svc, &settings, want);
    let list = recommender::today_booklist(&conn, Some(want), &opts).map_err(|e| e.to_string())?;
    // v3.5 AC4：书单没有全部大模型理由时，后台补一轮（60 秒冷却 + 单飞，不阻塞本次返回）。
    let _ = crate::llm_why::maybe_spawn_gap(&conn, svc.db_path(), 60.0);
    Ok(booklist_value(&list))
}

fn books_refresh(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let want = resolve_book_count(params, &settings)?;
    let opts = build_options(svc, &settings, want);
    let list = recommender::generate(&conn, &opts).map_err(|e| e.to_string())?;
    let _ = crate::llm_why::maybe_spawn_gap(&conn, svc.db_path(), 60.0);
    Ok(booklist_value(&list))
}

fn books_reshuffle(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let want = resolve_book_count(params, &settings)?;
    let opts = build_options(svc, &settings, want);
    let list = recommender::reshuffle(&conn, Some(want), &opts).map_err(|e| e.to_string())?;
    let _ = crate::llm_why::maybe_spawn_gap(&conn, svc.db_path(), 60.0);
    Ok(booklist_value(&list))
}

fn books_refill(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let only_remove = get_opt_bool(params, "only_remove")?.unwrap_or(false);
    let want = settings_book_count(&settings) as usize;
    let opts = build_options(svc, &settings, want);
    let list = recommender::refill(&conn, None, only_remove, &opts).map_err(|e| e.to_string())?;
    let refilled = list.refilled.unwrap_or(0);
    let _ = crate::llm_why::maybe_spawn_gap(&conn, svc.db_path(), 60.0);
    Ok(json!({
        "ok": true,
        "day": list.day,
        "count": list.books.len() as i64,
        "books": list.books,
        "refilled": refilled,
    }))
}

fn books_history(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let limit = get_i64_or(params, "limit", 14)?;
    let rows = recommender::history(&conn, limit).map_err(|e| e.to_string())?;
    let items: Vec<Value> = rows
        .iter()
        .map(|item| {
            json!({
                "day": item.day,
                "count": item.books.len() as i64,
                "books": item.books,
            })
        })
        .collect();
    Ok(json!({"ok": true, "items": items}))
}

/// `books.detail`：豆瓣条目（简介 / 短评 / 出版信息 / 评分）+ 当当价格。
///
/// 简介与短评先读本地缓存（30 天有效），缓存没有且给了豆瓣链接时才联网；
/// 任一来源失败都不影响其它来源。
fn books_detail(svc: &AppService, params: &Value) -> Result<Value, String> {
    let title = crate::require_str(params, "title", "缺少书名 title")?;
    let url = crate::get_opt_str(params, "url")?.unwrap_or_default();
    // v3.8 AC4：带上作者时按「书名|作者」查缓存，同名不同作者互不串内容。
    let author = crate::get_opt_str(params, "author")?.unwrap_or_default();
    let conn = svc.conn()?;
    let key = store::content_key(&title, &author);
    let cached = store::get_douban_content(&conn, &key).map_err(|e| e.to_string())?;
    let mut summary = String::new();
    let mut reviews = Value::Array(Vec::new());
    let mut cached_rating = 0.0f64;
    let mut cached_votes = 0i64;
    let mut content_ready = false;
    let mut douban = serde_json::json!({});
    if let Some(item) = cached.as_ref().filter(|c| c.is_fresh()) {
        summary = item.summary.clone();
        reviews = item.reviews.clone();
        cached_rating = item.rating;
        cached_votes = item.votes;
        content_ready =
            !summary.is_empty() || reviews.as_array().map(|a| !a.is_empty()).unwrap_or(false);
    }
    if url.starts_with("http") {
        if content_ready {
            douban = serde_json::json!({
                "summary": summary,
                "reviews": reviews,
                "rating": cached_rating,
                "votes": cached_votes,
                "cached": true,
                "found": true,
            });
        } else {
            let fetched = dailybooks_net::book_detail::fetch_douban(&url, 8.0);
            let fresh_summary = fetched
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let fresh_reviews = fetched
                .get("reviews")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new()));
            if !fresh_summary.is_empty()
                || fresh_reviews
                    .as_array()
                    .map(|a| !a.is_empty())
                    .unwrap_or(false)
            {
                let fresh_rating = fetched.get("rating").and_then(Value::as_f64).unwrap_or(0.0);
                let fresh_votes = fetched.get("votes").and_then(Value::as_i64).unwrap_or(0);
                let _ = store::save_douban_content(
                    &conn,
                    &key,
                    &url,
                    &fresh_summary,
                    &fresh_reviews,
                    fresh_rating,
                    fresh_votes,
                );
                summary = fresh_summary;
                reviews = fresh_reviews;
                content_ready = true;
            }
            // v3.8 AC5：有条目就算找到（哪怕豆瓣没收录简介）；什么都没有才算没找到。
            let found = !summary.is_empty()
                || !reviews.as_array().map(|a| a.is_empty()).unwrap_or(true)
                || fetched.get("rating").and_then(Value::as_f64).unwrap_or(0.0) > 0.0
                || fetched.get("title").and_then(Value::as_str).map(|t| !t.trim().is_empty()).unwrap_or(false)
                || fetched.get("publisher").and_then(Value::as_str).map(|t| !t.trim().is_empty()).unwrap_or(false);
            let mut merged = fetched.clone();
            if let Some(obj) = merged.as_object_mut() {
                obj.insert("summary".to_string(), Value::String(summary.clone()));
                obj.insert("reviews".to_string(), reviews.clone());
                obj.insert("found".to_string(), Value::Bool(found));
            }
            douban = merged;
        }
    }
    let dangdang = dailybooks_net::book_detail::fetch_dangdang(&title, 8.0);
    Ok(serde_json::json!({
        "ok": true,
        "title": title,
        "douban": douban,
        "dangdang": dangdang,
        "summary": summary,
        "reviews": reviews,
        "content_ready": content_ready,
    }))
}

/// `books.related`（v3.8 AC8）：详情页底部「相似书籍」。
///
/// 候选来自豆瓣池（本地，不联网）；打分：同一作者 +3、标签重合（Jaccard）× 2、
/// 同一分类 +1、豆瓣评分 × 0.05、连续上榜 × 0.01。排除当前这本、书库里已有的、点过「不感兴趣」的。
fn books_related(svc: &AppService, params: &Value) -> Result<Value, String> {
    let pool = recommender::load_douban_pool();
    books_related_with_pool(svc, params, &pool)
}

/// 同 [`books_related`]，豆瓣池由调用方传入（测试用，不读本地池文件）。
fn books_related_with_pool(
    svc: &AppService,
    params: &Value,
    pool: &[DoubanItem],
) -> Result<Value, String> {
    let title = require_str(params, "title", "缺少书名 title")?;
    let author = get_opt_str(params, "author")?.unwrap_or_default();
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 20) as usize;
    let conn = svc.conn()?;
    let self_key = taxonomy::core_key(&title);
    if self_key.is_empty() {
        return Ok(json!({"ok": true, "items": [], "category": ""}));
    }
    let owned = store::owned_title_keys(&conn).unwrap_or_default();
    let disliked = feedback::disliked_keys(&conn).unwrap_or_default();
    let strip_tag = |tag: &str| tag.strip_prefix("标签·").unwrap_or(tag).trim().to_string();
    let is_self = |item: &DoubanItem| -> bool {
        taxonomy::core_key(&item.title) == self_key
            && (author.trim().is_empty()
                || taxonomy::authors_match(&author, &recommender::douban_author(item)))
    };
    let self_item = pool.iter().find(|item| is_self(item));
    let self_tags: HashSet<String> = self_item
        .map(|item| item.tags.iter().map(|t| strip_tag(t)).filter(|t| !t.is_empty()).collect())
        .unwrap_or_default();
    let self_category = self_item
        .map(|item| taxonomy::category_from_tags(&item.tags, &item.sections))
        .filter(|c| c != "其他")
        .unwrap_or_else(|| taxonomy::category_title(&title));

    let mut scored: Vec<(f64, Value)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in pool {
        if is_self(item) {
            continue;
        }
        let key = taxonomy::core_key(&item.title);
        if key.is_empty() || !seen.insert(key.clone()) {
            continue;
        }
        if owned.contains(&key) || disliked.contains(&key) {
            continue;
        }
        let item_author = recommender::douban_author(item);
        let same_author = !author.trim().is_empty()
            && !item_author.is_empty()
            && taxonomy::authors_match(&author, &item_author);
        let item_tags: HashSet<String> = item
            .tags
            .iter()
            .map(|t| strip_tag(t))
            .filter(|t| !t.is_empty())
            .collect();
        let overlap = if self_tags.is_empty() || item_tags.is_empty() {
            0.0
        } else {
            let common = self_tags.intersection(&item_tags).count() as f64;
            let union = self_tags.union(&item_tags).count() as f64;
            if union > 0.0 { common / union } else { 0.0 }
        };
        let category = taxonomy::category_from_tags(&item.tags, &item.sections);
        let same_category = category != "其他" && category == self_category;
        // 没有任何相似信号（不同作者、标签不重合、分类也不同）就不算「相似」。
        if !same_author && overlap <= 0.0 && !same_category {
            continue;
        }
        let mut score = item.rating.clamp(0.0, 10.0) * 0.05;
        if same_author {
            score += 3.0;
        }
        score += overlap * 2.0;
        if same_category {
            score += 1.0;
        }
        score += (item.streak.max(0) as f64).min(12.0) * 0.01;
        let why = if same_author {
            "同一作者"
        } else if overlap > 0.0 {
            "题材相近"
        } else {
            "类型相近"
        };
        scored.push((
            score,
            json!({
                "title": item.title,
                "author": item_author,
                "cover": item.cover,
                "category": if category == "其他" { self_category.clone() } else { category },
                "rating": item.rating,
                "douban_rating": item.rating,
                "douban_votes": item.votes,
                "url": item.url,
                "source": "douban",
                "source_label": "相似书籍",
                "why": why,
                "why_source": "template",
            }),
        ));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let items: Vec<Value> = scored.into_iter().take(limit).map(|(_, v)| v).collect();
    Ok(json!({"ok": true, "items": items, "category": self_category}))
}

/// `books.enrich_content`：给今日书单补齐豆瓣简介 / 短评（缓存 30 天）。
fn books_enrich_content(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let day = get_opt_str(params, "day")?
        .filter(|d| !d.is_empty())
        .unwrap_or_else(store::today_local);
    let (enriched, failed, total) = enrich_booklist_content(&conn, &day)?;
    Ok(json!({
        "ok": true,
        "enriched": enriched,
        "failed": failed,
        "total": total,
    }))
}

/// 补齐某天书单里每本书的豆瓣简介 / 短评；返回 `(成功, 失败, 总数)`。
pub(crate) fn enrich_booklist_content(
    conn: &Connection,
    day: &str,
) -> Result<(usize, usize, usize), String> {
    let Some(list) = recommender::get_booklist(conn, day).map_err(|e| e.to_string())? else {
        return Ok((0, 0, 0));
    };
    let total = list.books.len();
    let mut enriched = 0usize;
    let mut failed = 0usize;
    for book in &list.books {
        let key = store::content_key(&book.title, &book.author);
        if key.is_empty() {
            failed += 1;
            continue;
        }
        if let Ok(Some(cached)) = store::get_douban_content(conn, &key) {
            if cached.is_fresh()
                && (!cached.summary.is_empty()
                    || cached
                        .reviews
                        .as_array()
                        .map(|a| !a.is_empty())
                        .unwrap_or(false))
            {
                continue;
            }
        }
        let url = douban_url_of(book);
        if url.is_empty() {
            failed += 1;
            continue;
        }
        let fetched = dailybooks_net::book_detail::fetch_douban(&url, 8.0);
        let summary = fetched
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let reviews = fetched
            .get("reviews")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        let rating = fetched.get("rating").and_then(Value::as_f64).unwrap_or(0.0);
        let votes = fetched.get("votes").and_then(Value::as_i64).unwrap_or(0);
        if summary.is_empty() && reviews.as_array().map(|a| a.is_empty()).unwrap_or(true) {
            failed += 1;
            continue;
        }
        if store::save_douban_content(conn, &key, &url, &summary, &reviews, rating, votes).is_ok() {
            enriched += 1;
        } else {
            failed += 1;
        }
    }
    Ok((enriched, failed, total))
}

/// 从书单条目里找豆瓣条目链接（评分来源或购买链接里带 `douban.com` 的那条）。
fn douban_url_of(book: &Book) -> String {
    if let Some(item) = book
        .ratings
        .iter()
        .find(|r| r.url.starts_with("http") && r.url.contains("douban.com"))
    {
        return item.url.clone();
    }
    if let Some(link) = book
        .buy_links
        .iter()
        .find(|l| l.url.starts_with("http") && l.url.contains("douban.com"))
    {
        return link.url.clone();
    }
    String::new()
}

/// `privacy.clear_history`：只删用户点名的历史，不碰书架 / 进度 / 已下载文件。
fn privacy_clear_history(svc: &AppService, params: &Value) -> Result<Value, String> {
    let targets = params
        .get("targets")
        .and_then(Value::as_array)
        .ok_or_else(|| "请提供要清除的项目（targets）".to_string())?;
    if targets.is_empty() {
        return Err("请至少选择一项要清除的内容".to_string());
    }
    // 先把所有清除项校验一遍，避免删到一半遇到不认识的项就报错（已删的收不回来）。
    for target in targets {
        let Some(name) = target.as_str() else {
            return Err("清除项必须是字符串".to_string());
        };
        if !["downloads", "booklists", "search", "reading_sessions"].contains(&name) {
            return Err(format!("不认识的清除项：{name}"));
        }
    }
    let conn = svc.conn()?;
    let mut removed = json!({
        "downloads": 0,
        "booklists": 0,
        "search": 0,
        "reading_sessions": 0,
    });
    for target in targets {
        let Some(name) = target.as_str() else {
            return Err("清除项必须是字符串".to_string());
        };
        let count = match name {
            "downloads" => conn
                .execute("DELETE FROM downloads", [])
                .map_err(|e| e.to_string())?,
            "booklists" => conn
                .execute("DELETE FROM booklists", [])
                .map_err(|e| e.to_string())?,
            "search" => store::clear_search_history(&conn).map_err(|e| e.to_string())?,
            "reading_sessions" => conn
                .execute("DELETE FROM reading_sessions", [])
                .map_err(|e| e.to_string())?,
            other => return Err(format!("不认识的清除项：{other}")),
        };
        removed[name] = json!(count);
    }
    Ok(json!({"ok": true, "removed": removed}))
}

fn books_fill_llm_why(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let day = match get_opt_str(params, "day")? {
        Some(d) if !d.is_empty() => d,
        _ => store::today_local(),
    };
    // v3.5 AC4：与后台线程共用同一套逻辑（`llm_why::run_once`），不再两套实现。
    let updated = crate::llm_why::run_once(&conn, &day)?;
    Ok(json!({"ok": true, "updated": updated}))
}

// ------------------------------------------------------------------ feedback

fn feedback_list(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let items = feedback::list_feedback(&conn).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "items": items}))
}

fn catalog_hint(conn: &Connection, title: &str) -> (String, String) {
    let like = format!("%{title}%");
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT category, author FROM catalog_books WHERE title = ?1 OR title LIKE ?2 LIMIT 1",
            rusqlite::params![title, like],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap_or(None);
    row.unwrap_or((String::new(), String::new()))
}

fn feedback_set(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let title = require_str(params, "title", "缺少书名 title")?;
    let verdict = require_str(params, "verdict", "缺少 verdict（只能是 like 或 dislike）")?;
    if !feedback::VALID_VERDICTS.contains(&verdict.as_str()) {
        return Err(format!(
            "verdict 只能是 like 或 dislike（收到 {verdict:?}）"
        ));
    }
    let title_key = get_opt_str(params, "title_key")?.unwrap_or_default();
    let family_param = get_opt_str(params, "family")?.unwrap_or_default();
    let (category, author) = catalog_hint(&conn, &title);
    let family = if !family_param.is_empty() {
        family_param
    } else if !category.trim().is_empty() {
        taxonomy::family_of(category.trim())
    } else {
        String::new()
    };

    let row =
        feedback::set_feedback(&conn, &title, &verdict, &family, &title_key).map_err(|e| e)?;
    // 多维口味学习：按书名 / 书库分类打标签后更新 α / β。
    let tag_list = tags::tag_book(&title, &author, &category);
    taste::update_tags(&conn, &tag_list, verdict == "like").map_err(|e| e.to_string())?;

    Ok(json!({
        "ok": true,
        "title_key": row.title_key,
        "verdict": row.verdict,
    }))
}

fn feedback_remove(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let title_key = require_str(params, "title_key", "缺少 title_key")?;
    feedback::remove_feedback(&conn, &title_key).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true}))
}

fn feedback_bias(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let map = feedback::family_bias(&conn).map_err(|e| e.to_string())?;
    let disliked = feedback::disliked_keys(&conn)
        .map_err(|e| e.to_string())?
        .len();
    Ok(json!({"ok": true, "family_bias": map, "disliked": disliked}))
}

// ------------------------------------------------------------------ catalog

fn catalog_tags(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let tags = catalog::tags(&conn).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "tags": tags}))
}

fn catalog_formats(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let disabled: Vec<String> = settings
        .get("format_disabled")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    let formats = catalog::formats(&conn, &disabled).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "formats": formats}))
}

fn catalog_search(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let tag = get_opt_str(params, "tag")?.unwrap_or_default();
    let q = get_opt_str(params, "q")?.unwrap_or_default();
    let format = get_opt_str(params, "format")?.unwrap_or_default();
    let page = get_i64_or(params, "page", 1)?;
    let default_page_size = settings
        .get("catalog_page_size")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
        })
        .unwrap_or(24);
    let page_size = get_i64_or(params, "page_size", default_page_size)?;
    let base_owned = settings
        .get("zlib_base")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let base = if base_owned.is_empty() {
        None
    } else {
        Some(base_owned.as_str())
    };
    let result = catalog::search(&conn, &tag, &q, page, page_size, false, &format, base)
        .map_err(|e| e.to_string())?;
    to_json(&result)
}

fn snapshot_from_value(value: &Value) -> Result<Snapshot, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "snapshot 必须是对象".to_string())?;
    let mut snap = Snapshot::default();
    if let Some(v) = obj.get("captured_at").filter(|v| !v.is_null()) {
        snap.captured_at = v
            .as_str()
            .ok_or_else(|| "snapshot.captured_at 必须是字符串".to_string())?
            .to_string();
    }
    if let Some(v) = obj.get("library").filter(|v| !v.is_null()) {
        snap.library = v
            .as_array()
            .cloned()
            .ok_or_else(|| "snapshot.library 必须是数组".to_string())?;
    }
    if let Some(v) = obj.get("downloads").filter(|v| !v.is_null()) {
        snap.downloads = v
            .as_array()
            .cloned()
            .ok_or_else(|| "snapshot.downloads 必须是数组".to_string())?;
    }
    if let Some(v) = obj.get("zrecommend").filter(|v| !v.is_null()) {
        snap.zrecommend = v
            .as_array()
            .cloned()
            .ok_or_else(|| "snapshot.zrecommend 必须是数组".to_string())?;
    }
    if let Some(v) = obj.get("zlib_hot_queries").filter(|v| !v.is_null()) {
        let map = v
            .as_object()
            .ok_or_else(|| "snapshot.zlib_hot_queries 必须是对象".to_string())?;
        let mut out: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for (key, item) in map {
            let arr = item
                .as_array()
                .cloned()
                .ok_or_else(|| format!("snapshot.zlib_hot_queries.{key} 必须是数组"))?;
            out.insert(key.clone(), arr);
        }
        snap.zlib_hot_queries = out;
    }
    Ok(snap)
}

fn catalog_import(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let mut library: Vec<Value> = Vec::new();
    let mut downloads: Vec<Value> = Vec::new();
    let mut library_given = false;
    let mut snapshot_meta: Option<Snapshot> = None;

    if let Some(snap) = params.get("snapshot").filter(|v| !v.is_null()) {
        if let Some(arr) = snap.as_array() {
            library = arr.clone();
            library_given = true;
        } else if snap.is_object() {
            let meta = snapshot_from_value(snap)?;
            if snap.get("library").is_some() {
                library = meta.library.clone();
                library_given = true;
            }
            downloads = meta.downloads.clone();
            snapshot_meta = Some(meta);
        } else {
            return Err("snapshot 必须是对象或数组".to_string());
        }
    }
    if let Some(lib) = params.get("library").filter(|v| !v.is_null()) {
        library = lib
            .as_array()
            .cloned()
            .ok_or_else(|| "library 必须是数组".to_string())?;
        library_given = true;
    }
    if let Some(dl) = params.get("downloads").filter(|v| !v.is_null()) {
        downloads = dl
            .as_array()
            .cloned()
            .ok_or_else(|| "downloads 必须是数组".to_string())?;
    }
    if !library_given {
        return Err("缺少 library 数组（请提供书库快照 JSON）".to_string());
    }
    if let Some(meta) = snapshot_meta.as_mut() {
        meta.library = library.clone();
        meta.downloads = downloads.clone();
    }
    let result = catalog::import_snapshot(&conn, &library, &downloads, snapshot_meta.as_ref())
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "ok": true,
        "imported": result.imported,
        "skipped": result.skipped,
    }))
}

fn catalog_stats(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let stats = catalog::stats(&conn).map_err(|e| e.to_string())?;
    to_json(&stats)
}

/// 抓取豆瓣榜单并落盘为候选池（`douban_pool.json`）。
fn save_douban_pool(svc: &AppService, pool: &[DoubanItem]) -> Result<(), String> {
    let text =
        serde_json::to_string_pretty(&pool).map_err(|e| format!("序列化豆瓣候选池失败：{e}"))?;
    let path = svc.data_home.join("douban_pool.json");
    let tmp = svc.data_home.join(".douban_pool.json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("写入豆瓣缓存失败：{e}"))?;
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    std::fs::rename(&tmp, &path).map_err(|e| format!("保存豆瓣缓存失败：{e}"))?;
    Ok(())
}

fn catalog_refresh_douban(svc: &AppService) -> Result<Value, String> {
    let pool = dailybooks_net::douban::fetch_douban_pool(dailybooks_net::douban::HTTP_TIMEOUT)?;
    save_douban_pool(svc, &pool)?;
    Ok(json!({"ok": true, "count": pool.len()}))
}

/// 首次启动冷启动：抓一份豆瓣榜单存成候选池。
///
/// 豆瓣书目**不**写进 `catalog_books`：那里的行代表「已拥有 / 可下载」的书，
/// 写进去会被推荐算法当成已拥有而排除。这里只落 `douban_pool.json`，
/// 由推荐模块当作候选来源使用（标题 / 评分 / 标签都是豆瓣原样数据）。
fn catalog_seed_douban(svc: &AppService) -> Result<Value, String> {
    // 当天已经抓过就直接复用，避免每次启动都等网络。
    let path = svc.data_home.join("douban_pool.json");
    if let Ok(meta) = std::fs::metadata(&path) {
        if let Ok(modified) = meta.modified() {
            let age = std::time::SystemTime::now()
                .duration_since(modified)
                .unwrap_or_default();
            if age.as_secs() < 6 * 3600 {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    if let Ok(pool) = serde_json::from_str::<Vec<DoubanItem>>(&text) {
                        if pool.iter().any(|item| !item.cover.is_empty()) {
                            return Ok(
                                json!({"ok": true, "count": pool.len() as i64, "cached": true}),
                            );
                        }
                    }
                }
            }
        }
    }
    let pool = dailybooks_net::douban::fetch_douban_pool(dailybooks_net::douban::HTTP_TIMEOUT)?;
    if pool.is_empty() {
        return Err("豆瓣榜单暂时没有返回内容，请检查网络后重试".to_string());
    }
    save_douban_pool(svc, &pool)?;
    Ok(json!({"ok": true, "count": pool.len() as i64}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_newer_compares_numeric_parts() {
        assert!(version_newer("3.2.0", "3.1.2"));
        assert!(version_newer("v3.1.10", "3.1.9"));
        assert!(!version_newer("3.1.2", "3.1.2.0"));
        assert!(!version_newer("3.1.2", "3.1.2"));
        assert!(!version_newer("v3.1.1", "3.1.2"));
        assert!(!version_newer("", "3.1.2"));
    }

    #[test]
    fn books_related_ranks_same_author_then_tags_and_excludes_self_and_owned() {
        let dir = tempfile::tempdir().unwrap();
        let svc = AppService::new(Some(dir.path().to_path_buf())).expect("初始化服务");
        let item = |title: &str, author: &str, rating: f64, tags: &[&str]| DoubanItem {
            title: title.to_string(),
            cover: format!("https://img/{title}.jpg"),
            url: format!("https://book.douban.com/subject/{title}/"),
            abstract_: format!("{author} / 出版社 / 2020 / 45"),
            rating,
            votes: 100,
            tags: tags.iter().map(|t| t.to_string()).collect(),
            sections: tags.iter().map(|t| format!("标签·{t}")).collect(),
            ..Default::default()
        };
        let pool = vec![
            item("三体", "刘慈欣", 8.9, &["科幻", "小说"]),
            item("三体Ⅱ", "刘慈欣", 9.0, &["科幻", "小说"]),
            item("流浪地球", "刘慈欣", 8.5, &["科幻"]),
            item("球状闪电", "别人", 8.0, &["科幻", "小说"]),
            item("无关的书", "别人", 9.5, &["历史"]),
            item("活着", "余华", 9.4, &["文学"]),
        ];
        let res = books_related_with_pool(
            &svc,
            &json!({"title": "三体", "author": "刘慈欣", "limit": 5}),
            &pool,
        )
        .unwrap();
        let items = res["items"].as_array().unwrap();
        let titles: Vec<&str> = items.iter().filter_map(|i| i["title"].as_str()).collect();
        assert!(!titles.contains(&"三体"), "不能推自己：{titles:?}");
        assert!(!titles.contains(&"无关的书"), "没有相似信号的不该进来：{titles:?}");
        // 同一作者排最前。
        assert_eq!(titles[0], "三体Ⅱ");
        assert_eq!(titles[1], "流浪地球");
        assert_eq!(items[0]["why"], "同一作者");
        // 同标签的书也在，且理由不是「同一作者」。
        assert!(titles.contains(&"球状闪电"));
        // 书库里已有的书不推。
        svc.conn()
            .unwrap()
            .execute(
                "INSERT INTO bookshelf(book_key, title, author, status) VALUES('三体Ⅱ', '三体Ⅱ', '刘慈欣', 'want')",
                [],
            )
            .unwrap();
        let res2 = books_related_with_pool(
            &svc,
            &json!({"title": "三体", "author": "刘慈欣", "limit": 5}),
            &pool,
        )
        .unwrap();
        let titles2: Vec<&str> = res2["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["title"].as_str())
            .collect();
        assert!(!titles2.contains(&"三体Ⅱ"), "已在书架的不推：{titles2:?}");
    }
}

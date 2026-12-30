//! TTS handlers：语音列表 / 播放控制 / 状态 / 设置，以及自动续章回调。
//!
//! 对应 `docs/API_V3.md` 的 TTS 小节：`tts.voices`、`tts.play`、`tts.pause`、
//! `tts.resume`、`tts.stop`、`tts.status`、`tts.settings`。

use crate::{err, get_f64_or, get_opt_bool, get_opt_f64, get_opt_str, ok_json, AppService};
use dailybooks_store as store;
use dailybooks_tts::{AutoNextCallback, SpeakOptions, TtsItem, TtsStatus};
use rusqlite::Connection;
use serde_json::{json, Map, Value};
use std::sync::Arc;

pub(crate) fn handle(svc: &AppService, method: &str, params: &Value) -> Option<Value> {
    let result = match method {
        "tts.voices" => tts_voices(svc),
        "tts.play" => tts_play(svc, params),
        "tts.pause" => tts_control(svc, "pause"),
        "tts.resume" => tts_control(svc, "resume"),
        "tts.stop" => tts_control(svc, "stop"),
        "tts.status" => tts_status(svc),
        "tts.settings" => tts_settings(svc, params),
        _ => return None,
    };
    Some(match result {
        Ok(value) => value,
        Err(message) => err(message),
    })
}

// ------------------------------------------------------------------ 状态序列化

/// 把 `TtsStatus` 序列化成 API 契约形状：
/// `{state, book_id?, chapter_index?, chapter_title?, index?, total?}`。
///
/// 不返回 `text_snippet`（正文片段）与 `started_at`，避免把章节原文外泄给前端。
pub(crate) fn status_json(status: TtsStatus) -> Value {
    let mut map = Map::new();
    map.insert("state".to_string(), Value::String(status.state.to_string()));
    if let Some(book_id) = status.book_id {
        map.insert("book_id".to_string(), Value::String(book_id));
    }
    if let Some(index) = status.chapter_index {
        map.insert("chapter_index".to_string(), Value::from(index));
    }
    if let Some(title) = status.chapter_title {
        map.insert("chapter_title".to_string(), Value::String(title));
    }
    map.insert("index".to_string(), Value::from(status.index));
    map.insert("total".to_string(), Value::from(status.total));
    Value::Object(map)
}

fn state_of(svc: &AppService) -> Value {
    status_json(svc.tts.status())
}

// ------------------------------------------------------------------ 语音列表

fn tts_voices(svc: &AppService) -> Result<Value, String> {
    let voices = svc.tts.voices().map_err(|e| e.to_string())?;
    let items: Vec<Value> = voices
        .into_iter()
        .map(|voice| {
            json!({"id": voice.id, "name": voice.name, "lang": voice.lang})
        })
        .collect();
    Ok(json!({"ok": true, "voices": items}))
}

// ------------------------------------------------------------------ 播放

struct PlaySource {
    source_id: String,
    book_url: String,
    total_chapters: i64,
    db_path: String,
}

/// 构造 `play` 的参数（items / 声速 / 书 id / 续章上下文）。
fn build_play_params(
    params: &Value,
) -> Result<(Vec<TtsItem>, SpeakOptions, Option<String>, Option<PlaySource>), String> {
    let raw_items = match params.get("items") {
        Some(value) if !value.is_null() => Some(value),
        _ => None,
    };
    if raw_items.is_none() {
        return Err("缺少参数 items".to_string());
    }
    let raw_items = raw_items.unwrap();
    let entries = raw_items
        .as_array()
        .ok_or_else(|| "items 必须是数组".to_string())?;

    let mut items: Vec<TtsItem> = Vec::with_capacity(entries.len());
    let mut next_index = 0i64;
    let mut book_id = String::new();
    for (position, entry) in entries.iter().enumerate() {
        let obj = entry
            .as_object()
            .ok_or_else(|| format!("items[{position}] 必须是对象"))?;
        // `chapter_index` 缺省时按数组顺序补齐（0,1,2,…）。
        let index = match entry.get("chapter_index") {
            Some(Value::Number(n)) => n
                .as_i64()
                .ok_or_else(|| format!("items[{position}].chapter_index 必须是整数"))?,
            _ => next_index,
        };
        next_index = index + 1;
        if index < 0 {
            return Err(format!("items[{position}].chapter_index 不能为负数"));
        }
        let title = obj
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let text = obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if text.trim().is_empty() {
            return Err(format!("items[{position}].text 不能为空"));
        }
        let item_book_id = obj
            .get("book_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if !item_book_id.is_empty() && book_id.is_empty() {
            book_id = item_book_id.to_string();
        }
        items.push(TtsItem::new(index, title, text));
    }
    if items.is_empty() {
        return Err("items 不能为空数组".to_string());
    }
    let book_id = if book_id.is_empty() {
        None
    } else {
        Some(book_id)
    };

    let voice = get_opt_str(params, "voice")?.unwrap_or_default();
    let rate = get_f64_or(params, "rate", SpeakOptions::default().rate)?;
    if !rate.is_finite() || rate <= 0.0 {
        return Err("rate 必须是大于 0 的数字".to_string());
    }
    let options = SpeakOptions {
        voice: if voice.is_empty() { None } else { Some(voice) },
        rate,
        volume: None,
    };

    let source = match params.get("source") {
        Some(value) if !value.is_null() => Some(parse_play_source(value)?),
        _ => None,
    };
    Ok((items, options, book_id, source))
}

fn parse_play_source(value: &Value) -> Result<PlaySource, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "source 必须是对象".to_string())?;
    let source_id = obj
        .get("source_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let book_url = obj
        .get("book_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let total = obj
        .get("total_chapters")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    if source_id.is_empty() || book_url.is_empty() {
        return Err("source 需要 source_id 和 book_url".to_string());
    }
    Ok(PlaySource {
        source_id,
        book_url,
        total_chapters: total,
        db_path: String::new(),
    })
}

fn tts_play(svc: &AppService, params: &Value) -> Result<Value, String> {
    let (items, options, book_id, parsed_source) = build_play_params(params)?;
    // 回调不能借用 `svc`（生命周期问题），只保留路径与不可变数据。
    let source = parsed_source.map(|value| PlaySource {
        db_path: svc.db_path().to_string_lossy().into_owned(),
        ..value
    });
    // 本次要朗读的书 id：条目自带时优先用条目里的，否则沿用上一次。
    svc.tts.set_current_book(match book_id {
        Some(id) => Some(id),
        None => svc.tts.current_book().clone(),
    });

    let callback = source.as_ref().map(build_auto_next_callback);
    svc.tts
        .speak_queue(items, options, callback)
        .map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "state": state_of(svc)}))
}

fn tts_control(svc: &AppService, action: &str) -> Result<Value, String> {
    match action {
        "pause" => svc.tts.pause().map_err(|e| e.to_string())?,
        "resume" => svc.tts.resume().map_err(|e| e.to_string())?,
        _ => svc.tts.stop().map_err(|e| e.to_string())?,
    }
    Ok(json!({"ok": true, "state": state_of(svc)}))
}

fn tts_status(svc: &AppService) -> Result<Value, String> {
    Ok(json!({"ok": true, "state": state_of(svc)}))
}

// ------------------------------------------------------------------ 自动续章

/// 打开独立的数据库连接（回调运行在后台线程，不能借用 [`AppService`]）。
fn open_callback_conn(db_path: &str) -> Option<Connection> {
    store::open(std::path::Path::new(db_path)).ok()
}

fn load_source_record(
    conn: &Connection,
    source_id: &str,
) -> Option<(store::BookSource, dailybooks_scraper::BookSource)> {
    let record = store::get_source(conn, source_id).ok()?.or_else(|| None)?;
    if !record.enabled {
        return None;
    }
    let mut rule: dailybooks_scraper::BookSource =
        dailybooks_scraper::validate_source(&record.rule_json).ok()?;
    rule.id = record.id.clone();
    if !record.name.trim().is_empty() {
        rule.name = record.name.clone();
    }
    if !record.group_name.trim().is_empty() {
        rule.group_name = record.group_name.clone();
    }
    rule.enabled = record.enabled;
    Some((record, rule))
}

/// 抓取下一章并返回 TTS 条目；任何一步失败都返回 `None`（不 panic）。
fn fetch_next_chapter(
    db_path: &str,
    source_id: &str,
    book_url: &str,
    next_index: i64,
    total_chapters: i64,
) -> Option<TtsItem> {
    let conn = open_callback_conn(db_path)?;
    if total_chapters > 0 && next_index > total_chapters {
        return None;
    }
    let cached = store::get_chapter_cache(&conn, source_id, book_url, next_index).ok();
    if let Some(Some(entry)) = cached {
        if !entry.content.trim().is_empty() {
            return Some(TtsItem::new(
                next_index,
                entry.title,
                entry.content,
            ));
        }
    }

    let (record, rule) = load_source_record(&conn, source_id)?;
    // 目录里按序号定位章节；定位不到就退化成「按位置取」，避免整段续章失败。
    let chapters = dailybooks_scraper::toc(&rule, book_url).ok()?;
    if chapters.is_empty() {
        return None;
    }
    let target = next_index as usize;
    let (chapter_url, fallback_title) = match chapters.iter().find(|chapter| chapter.index as i64 == next_index) {
        Some(chapter) => (chapter.url.clone(), chapter.title.clone()),
        None if target < chapters.len() => {
            let chapter = &chapters[target];
            (chapter.url.clone(), chapter.title.clone())
        }
        None => return None,
    };
    let result = dailybooks_scraper::content(&rule, &chapter_url, book_url).ok()?;
    if result.content.trim().is_empty() {
        return None;
    }
    let title = if !result.title.trim().is_empty() {
        result.title.trim().to_string()
    } else if !fallback_title.trim().is_empty() {
        fallback_title.trim().to_string()
    } else {
        format!("第 {} 章", next_index + 1)
    };
    let text = result.content;
    let settings = store::load_settings(&conn).ok();
    let auto_cache = settings
        .as_ref()
        .and_then(|s| s.get("source_auto_cache"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if auto_cache {
        let _ = store::put_chapter_cache(
            &conn,
            &store::ChapterCacheEntry {
                source_id: record.id.clone(),
                book_url: book_url.to_string(),
                chapter_index: next_index,
                title: title.clone(),
                content: text.clone(),
                cached_at: 0.0,
            },
        );
    }
    Some(TtsItem::new(next_index, title, text))
}

/// 构造自动续章回调：读数据库（不借用 `svc`）抓下一章，失败返回 `None`。
fn build_auto_next_callback(source: &PlaySource) -> AutoNextCallback {
    let source_id = source.source_id.clone();
    let book_url = source.book_url.clone();
    let db_path = source.db_path.clone();
    let total = source.total_chapters;
    Arc::new(move |last_index: i64| {
        let next_index = last_index + 1;
        if total > 0 && next_index > total {
            return None;
        }
        fetch_next_chapter(&db_path, &source_id, &book_url, next_index, total)
    })
}

// ------------------------------------------------------------------ 设置

/// 设置里的 TTS 项（全部非机密；`save_settings` 还会再做一次白名单过滤）。
fn tts_settings_patch(params: &Value) -> Result<Map<String, Value>, String> {
    let mut patch = Map::new();
    if let Some(enabled) = get_opt_bool(params, "enabled")? {
        patch.insert("tts_enabled".to_string(), Value::Bool(enabled));
    }
    if let Some(voice) = get_opt_str(params, "voice")? {
        patch.insert("tts_voice".to_string(), Value::String(voice));
    }
    if let Some(rate) = get_opt_f64(params, "rate")? {
        if !rate.is_finite() || rate <= 0.0 {
            return Err("rate 必须是大于 0 的数字".to_string());
        }
        patch.insert("tts_rate".to_string(), Value::from(rate));
    }
    if let Some(auto_next) = get_opt_bool(params, "auto_next")? {
        patch.insert("tts_auto_next".to_string(), Value::Bool(auto_next));
    }
    Ok(patch)
}

fn tts_settings(svc: &AppService, params: &Value) -> Result<Value, String> {
    let patch = tts_settings_patch(params)?;
    let conn = svc.conn()?;
    let settings = store::save_settings(&conn, &Value::Object(patch)).map_err(|e| e.to_string())?;
    svc.apply_tts_settings(&settings);
    let mut out = Map::new();
    for (out_key, settings_key) in [
        ("enabled", "tts_enabled"),
        ("voice", "tts_voice"),
        ("rate", "tts_rate"),
        ("auto_next", "tts_auto_next"),
        ("backend", "tts_backend"),
    ] {
        if let Some(v) = settings.get(settings_key) {
            out.insert(out_key.to_string(), v.clone());
        }
    }
    let mut body = Map::new();
    body.insert("settings".to_string(), Value::Object(out));
    Ok(ok_json(body))
}

// ------------------------------------------------------------------ 测试

#[cfg(test)]
mod tests {
    use super::*;

    /// 全局 `DAILY_BOOKS_HOME` 是进程级的，测试必须串行执行。
    fn svc() -> Result<AppService, String> {
        static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().map_err(|e| format!("创建临时目录失败：{e}"))?;
        let home = dir.path().join("home");
        AppService::new(Some(home)).map(|app| {
            std::mem::forget(dir);
            app
        })
    }

    #[test]
    fn status_shape_is_contract() {
        let s = svc().unwrap();
        let value = s.dispatch("tts.status", &json!({}));
        assert_eq!(value["ok"], true);
        let state = &value["state"];
        assert_eq!(state["state"], "idle");
        assert_eq!(state["index"], 0);
        assert_eq!(state["total"], 0);
        assert!(state.get("chapter_index").is_none());
        assert!(state.get("text_snippet").is_none());
        assert!(state.get("started_at").is_none());
    }

    #[test]
    fn settings_rejects_bad_rate_and_unknown_param() {
        let s = svc().unwrap();
        let bad = s.dispatch("tts.settings", &json!({"rate": "abc"}));
        assert_eq!(bad["ok"], false);
        assert!(bad["error"].as_str().unwrap().contains("rate"));

        // v3.14：tts_rate 统一成 0.5–2.0 倍速；1.0 现在就是正常语速。
        let normal = s.dispatch("tts.settings", &json!({"rate": 1.0}));
        assert_eq!(normal["ok"], true);
        assert_eq!(normal["settings"]["rate"], 1.0);

        // 大于 2 按旧口径「词/分钟」÷180 折算：720 → 4.0 倍 → 夹到 2.0 倍。
        let out_of_range = s.dispatch("tts.settings", &json!({"rate": 720.0}));
        assert_eq!(out_of_range["ok"], true);
        assert_eq!(out_of_range["settings"]["rate"], 2.0);

        // 旧口径「词/分钟」180 → 1.0 倍速。
        let legacy = s.dispatch("tts.settings", &json!({"rate": 180.0}));
        assert_eq!(legacy["ok"], true);
        assert_eq!(legacy["settings"]["rate"], 1.0);

        let unknown = s.dispatch("tts.settings", &json!({"unknown_key": 1}));
        assert_eq!(unknown["ok"], true);
        assert!(unknown["settings"].get("unknown_key").is_none());
    }

    #[test]
    fn play_requires_items_and_validates_shapes() {
        let s = svc().unwrap();
        let missing = s.dispatch("tts.play", &json!({}));
        assert_eq!(missing["ok"], false);

        let wrong_type = s.dispatch("tts.play", &json!({"items": "x"}));
        assert_eq!(wrong_type["ok"], false);
        assert!(wrong_type["error"].as_str().unwrap().contains("数组"));

        let empty_text = s.dispatch(
            "tts.play",
            &json!({"items": [{"chapter_index": 1, "title": "第一章", "text": "  "}], "voice": "A"}),
        );
        assert_eq!(empty_text["ok"], false);
        assert!(empty_text["error"].as_str().unwrap().contains("text"));

        let bad_source = s.dispatch(
            "tts.play",
            &json!({"items": [{"chapter_index": 1, "title": "一", "text": "正文"}],
                    "source": {"source_id": "src-1"}}),
        );
        assert_eq!(bad_source["ok"], false);
        assert!(bad_source["error"].as_str().unwrap().contains("book_url"));
    }

    #[test]
    fn pause_resume_stop_work_without_playback() {
        let s = svc().unwrap();
        for method in ["tts.pause", "tts.resume", "tts.stop"] {
            let value = s.dispatch(method, &json!({}));
            assert_eq!(value["ok"], true, "{method}: {value}");
            assert_eq!(value["state"]["state"], "idle");
        }
    }

    #[test]
    fn voices_returns_array() {
        let s = svc().unwrap();
        let value = s.dispatch("tts.voices", &json!({}));
        // 没装语音引擎的机器（如 CI 的 Ubuntu）会报错，但报错必须是中文、非空
        if value["ok"] == true {
            assert!(value["voices"].is_array());
        } else {
            let err = value["error"].as_str().unwrap_or("");
            assert!(!err.is_empty(), "{value}");
        }
    }

    #[test]
    fn settings_round_trip_persists() {
        let s = svc().unwrap();
        let saved = s.dispatch(
            "tts.settings",
            &json!({"enabled": true, "voice": "Tingting", "rate": 1.25, "auto_next": false}),
        );
        assert_eq!(saved["ok"], true);
        assert_eq!(saved["settings"]["voice"], "Tingting");
        assert_eq!(saved["settings"]["rate"], 1.25);
        assert_eq!(saved["settings"]["enabled"], true);
        assert_eq!(saved["settings"]["auto_next"], false);
    }
}
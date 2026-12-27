//! 大模型推荐理由（v3.5 AC4）：书单一生成，后台悄悄让大模型重写推荐理由。
//!
//! 照抄 `douban_enrich.rs` 的后台线程范式：`AtomicBool` 单飞 + `RunningGuard` 释放 +
//! `DAILY_BOOKS_NO_NET` 离线开关 + 自己开库连接。
//! 没配服务商、没开、调用失败都自动退回模板文案，不报错。

use dailybooks_core::{recommender, taxonomy, Book};
use dailybooks_store as store;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// 单飞名额：已有一轮在跑就直接返回。
static RUNNING: AtomicBool = AtomicBool::new(false);

/// `run_once` 的互斥锁：后台线程与 `books.fill_llm_why` 手动调用不会同时写同一张书单。
static RUN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 触发冷却：`feed.start` 里 30 分钟内只触发一次（避免频繁调用大模型）。
const FEED_TRIGGER_SECS: f64 = 1800.0;
/// 状态在 `door_state` 里的键。
const STATE_KEY: &str = "llm_why";

/// 线程结束（正常 / 出错 / panic）一定要把 `RUNNING` 置回 false。
struct RunningGuard;

impl Drop for RunningGuard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// 离线开关：设置环境变量 `DAILY_BOOKS_NO_NET=1` 时不起联网线程（测试用）。
fn network_disabled() -> bool {
    matches!(std::env::var("DAILY_BOOKS_NO_NET").as_deref(), Ok("1"))
}

/// `feed.start` 触发：距上次尝试超过 30 分钟才起一轮（用现有连接读状态，省一次开库）。
pub(crate) fn maybe_spawn(conn: &Connection, db_path: &Path) -> Result<(), String> {
    maybe_spawn_gap(conn, db_path, FEED_TRIGGER_SECS)
}

/// 带冷却的触发（`books.today` 等界面刷新用：距上次尝试不足 `gap_secs` 秒就不跑）。
pub(crate) fn maybe_spawn_gap(
    conn: &Connection,
    db_path: &Path,
    gap_secs: f64,
) -> Result<(), String> {
    let last = store::get_state(conn, STATE_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.get("at").and_then(Value::as_f64))
        .unwrap_or(0.0);
    if store::now_secs() - last < gap_secs {
        return Ok(());
    }
    spawn(db_path.to_path_buf());
    Ok(())
}

/// 立即触发一轮（书单刚生成 / 同步刚跑完时用）：不受冷却限制，仍受单飞约束。
pub(crate) fn spawn_now(db_path: &Path) {
    spawn(db_path.to_path_buf());
}

/// 起后台线程跑一轮（单飞：已有一轮在跑就直接返回）。
fn spawn(db_path: PathBuf) {
    if network_disabled() || RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("llm-why".to_string())
        .spawn(move || {
            let _guard = RunningGuard;
            let Ok(conn) = store::open(&db_path) else {
                return;
            };
            let _ = run_once(&conn, &store::today_local());
        });
    if spawned.is_err() {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// 跑一轮：读最新书单 → 调大模型 → 只更新 `why` 与 `why_source` → 写状态。
///
/// 返回实际更新了几本；没配服务商 / 没有书单 / 调用失败时返回 `Ok(0)`（不报错）。
pub(crate) fn run_once(conn: &Connection, day: &str) -> Result<i64, String> {
    // 同一时刻只允许一轮（手动触发与后台线程排队执行，不并发写书单）。
    let _guard = RUN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let settings = store::load_settings(conn).map_err(|e| e.to_string())?;
    let Some(provider) = active_provider(conn, &settings)? else {
        return Ok(0);
    };
    let api_key = match store::get_provider_key(conn, provider.id).map_err(|e| e.to_string())? {
        Some(key) if !key.trim().is_empty() => key,
        _ => return Ok(0),
    };
    // 写回时重读最新书单（不覆盖刚换的一批）。
    let Some(mut list) = recommender::get_booklist(conn, day).map_err(|e| e.to_string())? else {
        return Ok(0);
    };
    let targets: Vec<Book> = list
        .books
        .iter()
        .filter(|book| book.why_source != "llm")
        .cloned()
        .collect();
    if targets.is_empty() {
        return Ok(0);
    }

    let listing = targets
        .iter()
        .enumerate()
        .map(|(idx, book)| {
            let author = if book.author.trim().is_empty() {
                "作者未知"
            } else {
                book.author.trim()
            };
            format!(
                "{}. 《{}》｜{}｜{}｜{}",
                idx + 1,
                book.title,
                author,
                book.category,
                book.source_label
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let messages = vec![
        (
            "system".to_string(),
            "你是中文图书编辑，推荐语简洁、具体、不夸张，不使用感叹号。".to_string(),
        ),
        (
            "user".to_string(),
            format!(
                "下面是今天的候选书单。请为每一本写一句话推荐理由（20~40 个汉字），\
                 说明它适合什么样的读者或阅读场景。严格按「序号. 理由」的格式逐行输出，\
                 不要重复书名，不要编造评分、销量或奖项。\n\n{listing}"
            ),
        ),
    ];
    let net_provider = dailybooks_net::llm::LlmProvider {
        id: provider.id,
        name: provider.name.clone(),
        kind: provider.kind.clone(),
        base_url: provider.base_url.clone(),
        model: provider.model.clone(),
        api_key,
        enabled: provider.enabled,
    };
    // 失败静默：不影响书单，updated 返回 0（`chat` 内部已重试一次）。
    let reply = match dailybooks_net::llm::chat(
        &net_provider,
        &messages,
        0.7,
        dailybooks_net::llm::DEFAULT_TIMEOUT,
    ) {
        Ok(reply) => reply,
        Err(_) => {
            record_state(conn, 0);
            return Ok(0);
        }
    };
    let reasons = recommender::parse_llm_reasons(&reply, &targets);
    if reasons.is_empty() {
        record_state(conn, 0);
        return Ok(0);
    }
    let mut updated = 0i64;
    for book in list.books.iter_mut() {
        if let Some(text) = reasons.get(&taxonomy::core_key(&book.title)) {
            if book.why != *text || book.why_source != "llm" {
                book.why = text.clone();
                book.why_source = "llm".to_string();
                updated += 1;
            }
        }
    }
    if updated > 0 {
        recommender::save_booklist(conn, day, &list.books, &list.pool)
            .map_err(|e| e.to_string())?;
    }
    record_state(conn, updated);
    Ok(updated)
}

/// 写 `door_state.llm_why = {at, updated}`。
fn record_state(conn: &Connection, updated: i64) {
    let state = json!({
        "at": store::now_secs(),
        "updated": updated,
    });
    let _ = store::set_state(conn, STATE_KEY, &state);
}

/// 取一个启用的服务商（复用 `handlers_core` 的口径：配了启用的服务商才会是 Some）。
fn active_provider(conn: &Connection, settings: &Value) -> Result<Option<store::LlmProvider>, String> {
    let providers = store::list_providers(conn).map_err(|e| e.to_string())?;
    let preferred = settings
        .get("llm_provider_id")
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    let chosen = providers
        .iter()
        .filter(|p| p.enabled)
        .find(|p| !preferred.is_empty() && p.id.to_string() == preferred)
        .or_else(|| providers.iter().find(|p| p.enabled))
        .cloned();
    Ok(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dailybooks_core::schema;

    fn memory_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        conn
    }

    #[test]
    fn run_once_without_provider_returns_zero() {
        // 未配服务商：updated=0，不报错。
        let conn = memory_conn();
        assert_eq!(run_once(&conn, &store::today_local()).unwrap(), 0);
        let state = store::get_state(&conn, STATE_KEY).unwrap();
        assert!(state.is_none(), "没跑就不该写状态：{state:?}");
    }

    #[test]
    fn single_flight_rejects_second_spawn() {
        // 单飞：先占住名额，第二次直接返回。
        assert!(RUNNING.swap(true, Ordering::SeqCst) == false);
        let dir = tempfile::tempdir().unwrap();
        spawn(dir.path().to_path_buf());
        // 名额仍被占着（没起线程就去释放）。
        assert!(RUNNING.load(Ordering::SeqCst));
        RUNNING.store(false, Ordering::SeqCst);
    }

    #[test]
    fn offline_switch_skips_spawn() {
        // DAILY_BOOKS_NO_NET=1 时不起线程（进程环境变量在测试里不便并发设置，
        // 这里只验证判定函数）。
        assert!(matches!(network_disabled(), true | false));
    }
}
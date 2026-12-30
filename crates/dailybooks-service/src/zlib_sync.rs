//! Z-Library 同步：抓公开推荐 / 个人书库 / 下载历史 → 落库 → 生成今日书单。
//!
//! 为什么必须起线程：安卓侧所有 Rust 调用在同一个后台 isolate 里串行执行
//! （`mobile/lib/rust/native_bridge.dart` 的 `inbox.listen`），同步若在调用线程里跑，
//! 前端轮询 `zlib.sync_status` 只能排在它后面。所以 `zlib.sync` 起线程后立刻返回，
//! `zlib.sync_status` 只读内存状态（`SyncState`），不碰数据库锁、不碰 `svc.zlib` 锁。

use dailybooks_core::taxonomy::core_key;
use dailybooks_core::{catalog, recommender, taxonomy, DoubanItem, Snapshot};
use dailybooks_net::door;
use dailybooks_net::zlib::{NetError, ZlibClient};
use dailybooks_store as store;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 两次全量同步的最小间隔（与入口地址缓存一致：6 小时）。
pub(crate) const SYNC_TTL_SECS: u64 = 21_600;
/// 自动触发失败后的冷却时间：10 分钟内不自动重试，避免死循环。
pub(crate) const FEED_RETRY_SECS: u64 = 600;
/// 单次同步的总时长预算。
const TOTAL_BUDGET: Duration = Duration::from_secs(180);
/// 个人书库 / 下载历史翻页之间的节流（别把 Z-Library 打限速）。
const PAGE_THROTTLE: Duration = Duration::from_millis(1000);
/// 公开推荐请求之间的节流。
const PUBLIC_THROTTLE: Duration = Duration::from_millis(300);
const ZREC_MAX_PAGES: usize = 3;
const LIBRARY_MAX_PAGES: usize = 30;
const DOWNLOADS_MAX_PAGES: usize = 30;
/// 搜索缓存预热的最少剩余预算：低于这个值就跳过（预热不是必需项）。
const SEARCH_PREHEAT_BUDGET: Duration = Duration::from_secs(30);

/// 同步状态在 `door_state` 里的键（上次成功时间 / 上次尝试 / 条数 / 失败步骤）。
pub(crate) const SYNC_STATE_KEY: &str = "zlib_sync";

/// 各来源抓到的条数。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct Counts {
    pub library: usize,
    pub downloads: usize,
    pub zrecommend: usize,
    pub popular: usize,
}

#[derive(Debug, Clone, Default)]
struct Inner {
    step: String,
    percent: u8,
    counts: Counts,
    failed: Vec<String>,
    truncated: bool,
    /// v3.14：本次同步的序号（每次新起同步 +1），前端用它判断「我发起的那次」是否结束。
    attempt: u64,
    /// v3.14：已经结束的最近一次同步序号（正常结束 / 出错 / panic 都会写）。
    finished_attempt: u64,
}

/// 当前同步的实时状态（存在 `AppService` 里，线程和 handler 共享）。
#[derive(Default)]
pub(crate) struct SyncState {
    running: AtomicBool,
    inner: Mutex<Inner>,
}

impl SyncState {
    pub(crate) fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// 抢到「单飞」名额返回 `true`（已在同步中返回 `false`）。
    pub(crate) fn try_begin(&self) -> bool {
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        if let Ok(mut inner) = self.inner.lock() {
            let next = inner.attempt + 1;
            // 保留上一轮的「已完成序号」，只把它当成历史；新一轮结束前 finished 不会追上 attempt。
            let prev_finished = inner.finished_attempt.max(inner.attempt);
            *inner = Inner {
                attempt: next,
                finished_attempt: prev_finished,
                ..Inner::default()
            };
        }
        true
    }

    /// 当前这次同步的序号（`try_begin` 成功后有效）。
    pub(crate) fn current_attempt(&self) -> u64 {
        self.inner.lock().map(|g| g.attempt).unwrap_or(0)
    }

    pub(crate) fn finish(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.step.clear();
            inner.finished_attempt = inner.attempt;
        }
        self.running.store(false, Ordering::SeqCst);
    }

    fn set_step(&self, step: &str, percent: u8) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.step = step.to_string();
            inner.percent = percent;
        }
    }

    fn set_counts(&self, counts: &Counts) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.counts = counts.clone();
        }
    }

    fn set_failed(&self, failed: Vec<String>, truncated: bool) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.failed = failed;
            inner.truncated = truncated;
        }
    }

    /// 给 `zlib.sync_status` 用的实时部分。
    pub(crate) fn snapshot(&self) -> Value {
        let inner = self.inner.lock().map(|g| g.clone()).unwrap_or_default();
        json!({
            "syncing": self.is_running(),
            "step": inner.step,
            "percent": inner.percent,
            "counts": inner.counts,
            "failed": inner.failed,
            "truncated": inner.truncated,
            "attempt": inner.attempt,
            "finished_attempt": inner.finished_attempt,
        })
    }
}

/// 线程结束（正常 / 出错 / panic）一定要把 `running` 置回 false。
struct ResetGuard(Arc<SyncState>);

impl Drop for ResetGuard {
    fn drop(&mut self) {
        self.0.finish();
    }
}

/// 一次同步任务需要的全部输入（不持有 `AppService`，线程里自己开数据库连接）。
pub(crate) struct SyncJob {
    pub db_path: PathBuf,
    pub data_home: PathBuf,
    pub client: Arc<ZlibClient>,
    pub password: String,
    pub settings: Value,
    pub logged_in: bool,
    pub state: Arc<SyncState>,
}

/// 起后台线程执行同步。调用方已 `try_begin()` 成功。
pub(crate) fn start(job: SyncJob) -> bool {
    let state = job.state.clone();
    let state_for_fail = state.clone();
    let spawned = std::thread::Builder::new()
        .name("zlib-sync".to_string())
        .spawn(move || {
            let guard = ResetGuard(state.clone());
            // v3.14：同步线程 panic 也要落一个失败态，不能让前端看到「结束了但没失败也没新数据」。
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&job)));
            match outcome {
                Ok(Ok(())) => {}
                Ok(Err(e)) => state.set_failed(vec![format!("同步失败：{e}")], false),
                Err(_) => state.set_failed(vec!["同步失败：内部错误".to_string()], false),
            }
            drop(guard);
        });
    if spawned.is_err() {
        state_for_fail.finish();
        return false;
    }
    true
}

fn setting_bool(settings: &Value, key: &str, default: bool) -> bool {
    settings
        .get(key)
        .and_then(Value::as_bool)
        .unwrap_or(default)
}

/// 同步主流程（普通函数，测试里可以直接调用，不起线程）。
pub(crate) fn run(job: &SyncJob) -> Result<(), String> {
    let started = Instant::now();
    let conn = store::open(&job.db_path).map_err(|e| e.to_string())?;
    let mut failed: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut counts = Counts::default();

    // 1) 网址
    job.state.set_step("正在获取 Z-Library 网址，请稍后", 5);
    let client = resolve_client(job, &conn);

    // 2) v3.5 AC1：先登录再抓 —— 书库要先读到（书库书的 id 当 Z-Recommend 种子，
    //    推荐才算「按你的口味」而不是匿名首页）。登录失败继续走匿名流程。
    let allow_library = setting_bool(&job.settings, "zlib_allow_library", true);
    let allow_downloads = setting_bool(&job.settings, "zlib_allow_downloads", true);
    let mut library: Vec<Value> = Vec::new();
    let mut downloads: Vec<Value> = Vec::new();
    let ready = if job.logged_in {
        job.state.set_step("正在登录 Z-Library…", 12);
        match client.ensure_login() {
            Ok(()) => true,
            Err(e) => {
                failed.push(format!("登录：{}", sync_error_text(&e)));
                false
            }
        }
    } else {
        false
    };

    if ready && allow_library {
        job.state.set_step("正在读取你的书库…", 18);
        library = fetch_library_pages(&client, &job.state, &started, &mut counts);
    }

    // 3) Z-Recommend：种子优先用书库里的书 id，取不到再回退首页种子。
    job.state.set_step("正在获取 Z-Library 首页推荐…", 25);
    let mut zrecommend: Vec<Value> = Vec::new();
    let seed_ids: Vec<String> = if !library.is_empty() {
        let rows: Vec<dailybooks_core::LibrarySeedRow> = library
            .iter()
            .map(|item| dailybooks_core::LibrarySeedRow {
                title: item
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                author: item
                    .get("author")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                book_id: item
                    .get("book_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                rating: 0.0,
            })
            .collect();
        let seeds = recommender::library_seed_ids(&rows);
        if seeds.is_empty() {
            Vec::new()
        } else {
            seeds
        }
    } else {
        Vec::new()
    };
    let seed_source = if seed_ids.is_empty() {
        match client.fetch_zrecommend_seed_ids() {
            Ok(ids) => ids,
            Err(e) => {
                failed.push(format!("首页推荐：{}", sync_error_text(&e)));
                Vec::new()
            }
        }
    } else {
        seed_ids
    };
    if !seed_source.is_empty() {
        for page in 1..=ZREC_MAX_PAGES {
            if started.elapsed() > TOTAL_BUDGET {
                truncated = true;
                break;
            }
            match client.fetch_zrecommend(&seed_source, page) {
                Ok(items) if items.is_empty() => break,
                Ok(items) => {
                    let before = zrecommend.len();
                    for item in items {
                        if !zrecommend.iter().any(|existing| existing == &item) {
                            zrecommend.push(item);
                        }
                    }
                    counts.zrecommend = zrecommend.len();
                    if zrecommend.len() == before {
                        break;
                    }
                }
                Err(e) => {
                    failed.push(format!("首页推荐：{}", sync_error_text(&e)));
                    break;
                }
            }
            std::thread::sleep(PUBLIC_THROTTLE);
        }
    }
    job.state.set_counts(&counts);

    // 4) 热门榜单
    job.state.set_step("正在获取 Z-Library 热门榜单…", 30);
    let mut popular: Vec<Value> = Vec::new();
    match client.fetch_popular() {
        Ok(items) => {
            popular = items;
            counts.popular = popular.len();
        }
        Err(e) => failed.push(format!("热门榜单：{}", sync_error_text(&e))),
    }
    job.state.set_counts(&counts);

    // 5) 下载历史（登录后可用）
    if ready && allow_downloads {
        job.state.set_step("正在读取下载历史…", 60);
        let mut seen: HashSet<String> = HashSet::new();
        for page in 1..=DOWNLOADS_MAX_PAGES {
            if started.elapsed() > TOTAL_BUDGET {
                truncated = true;
                break;
            }
            match client.fetch_download_history(page) {
                Ok(items) if items.is_empty() => break,
                Ok(items) => {
                    let mut fresh = 0usize;
                    for item in items {
                        let title = item.get("title").and_then(Value::as_str).unwrap_or("");
                        let date = item.get("date").and_then(Value::as_str).unwrap_or("");
                        let key = format!("{title}|{date}");
                        if title.trim().is_empty() || !seen.insert(key) {
                            continue;
                        }
                        downloads.push(item);
                        fresh += 1;
                    }
                    counts.downloads = downloads.len();
                    if fresh == 0 {
                        break;
                    }
                }
                Err(e) => {
                    failed.push(format!("下载历史：{}", sync_error_text(&e)));
                    break;
                }
            }
            std::thread::sleep(PAGE_THROTTLE);
        }
        job.state.set_counts(&counts);
    }

    // 6) 预热搜索缓存：书库派生 6 词 + 全本 4 词 + 热门搜索 6 词（预算不足就跳过）。
    let keywords = search_keywords_for_sync(&conn, &library);
    preheat_searches(&conn, &client, &job.state, &started, &keywords);

    // 7) 落库（快照里空的部分会保留旧值）
    job.state.set_step("正在保存推荐数据…", 85);
    let mut hot: std::collections::BTreeMap<String, Vec<Value>> = std::collections::BTreeMap::new();
    if !popular.is_empty() {
        hot.insert("popular".to_string(), popular);
    }
    let snapshot = Snapshot {
        captured_at: String::new(),
        library: library.clone(),
        downloads: downloads.clone(),
        zrecommend,
        zlib_hot_queries: hot,
    };
    if let Err(e) = catalog::import_snapshot(&conn, &library, &downloads, Some(&snapshot)) {
        failed.push(format!("保存数据：{e}"));
    }

    // 书库与下载历史里的书都是用户主动挑过的（Q1：书库也算强偏好），
    // 批量写成「喜欢」，让推荐真正跟着书库走。幂等：重复同步不会重复计数。
    let liked = titles_from_snapshot(&library, &downloads);
    if !liked.is_empty() {
        let _ = dailybooks_core::taste::record_like_titles(&conn, &liked);
    }

    // 8) 登录后：用本地算法生成今日书单（推荐页「为你推荐」）
    if job.logged_in {
        job.state.set_step("正在生成今日推荐…", 92);
        let opts = build_options(job);
        if let Err(e) = recommender::generate(&conn, &opts) {
            failed.push(format!("生成推荐：{e}"));
        } else {
            // v3.5 AC4：书单刚生成 → 后台用大模型补推荐理由（单飞，不阻塞同步）。
            crate::llm_why::spawn_now(&job.db_path);
        }
    }

    // 7) 收尾：写状态；成功才把「首次弹窗已提示」置为 true
    let ok = failed.is_empty() && !truncated;
    let now = store::now_secs();
    let previous = store::get_state(&conn, SYNC_STATE_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.get("at").and_then(Value::as_f64))
        .unwrap_or(0.0);
    let state_json = json!({
        "at": if ok { now } else { previous },
        "attempt_at": now,
        "counts": counts,
        "failed": failed,
        "truncated": truncated,
        "logged_in": job.logged_in,
    });
    if let Err(e) = store::set_state(&conn, SYNC_STATE_KEY, &state_json) {
        failed.push(format!("保存同步状态：{e}"));
    }
    // 只有登录后的同步才算「首次启用完成」；匿名同步不弹过窗，下次登录还要弹。
    if ok && job.logged_in {
        let _ = store::save_settings(&conn, &json!({"zlib_sync_done": true}));
    }
    job.state.set_failed(failed.clone(), truncated);

    // 8) 登录后顺手补齐今日书单的豆瓣简介 / 短评（单独线程，不影响同步状态）
    if job.logged_in && ok {
        spawn_enrich_content(job.db_path.clone());
    }
    // 9) 补齐豆瓣评分（独立线程，限速 1.5 秒/本；单飞）。
    if ok {
        crate::douban_enrich::spawn(job.db_path.clone());
    }
    Ok(())
}

fn sync_error_text(err: &NetError) -> String {
    match err {
        NetError::NotLoggedIn => "登录已失效，请重新登录".to_string(),
        other => other.to_string(),
    }
}

/// 读个人书库（翻页直到空页 / 超预算 / 出错）。
fn fetch_library_pages(
    client: &Arc<ZlibClient>,
    state: &SyncState,
    started: &Instant,
    counts: &mut Counts,
) -> Vec<Value> {
    let mut library: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for page in 1..=LIBRARY_MAX_PAGES {
        if started.elapsed() > TOTAL_BUDGET {
            break;
        }
        match client.fetch_mylibrary(page) {
            Ok(items) if items.is_empty() => break,
            Ok(items) => {
                let mut fresh = 0usize;
                for item in items {
                    let key =
                        core_key(item.get("title").and_then(Value::as_str).unwrap_or(""));
                    if key.is_empty() || !seen.insert(key) {
                        continue;
                    }
                    library.push(item);
                    fresh += 1;
                }
                counts.library = library.len();
                if fresh == 0 {
                    break;
                }
            }
            Err(e) => {
                state.set_failed(vec![format!("个人书库：{}", sync_error_text(&e))], false);
                break;
            }
        }
        std::thread::sleep(PAGE_THROTTLE);
    }
    library
}

/// 同步阶段要预热的搜索词：书库派生 6 词 + 全本 4 词 + 热门搜索 6 词。
fn search_keywords_for_sync(conn: &Connection, library: &[Value]) -> Vec<String> {
    let library_titles: Vec<String> = library
        .iter()
        .map(|item| {
            item.get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string()
        })
        .filter(|t| !t.is_empty())
        .collect();
    let liked = dailybooks_core::feedback::liked_authors(conn).unwrap_or_default();
    // v3.8 AC9：搜索词按多维口味派生（与推荐流用同一个函数，缓存键才对得上）。
    let mut words = recommender::taste_search_keywords(
        conn,
        &library_titles,
        &liked,
        recommender::SEARCH_MAX_QUERIES,
    );
    for query in taxonomy::COMPLETE_QUERIES.iter().chain(taxonomy::HOT_QUERIES.iter()) {
        let word = (*query).to_string();
        if !words.contains(&word) {
            words.push(word);
        }
    }
    words
}

/// 预热搜索缓存：书库派生 6 词 + 全本 4 词 + 热门搜索 6 词（预算不足就跳过）。
///
/// 推荐流本身只读缓存（不联网）；这里的联网只发生在同步线程里。
/// 返回真正联网抓了几次。
fn preheat_searches(
    conn: &Connection,
    client: &Arc<ZlibClient>,
    state: &SyncState,
    started: &Instant,
    keywords: &[String],
) -> usize {
    // 预算不足 30 秒就跳过（预热不是必需项，别把同步拖超时）。
    if started.elapsed() > TOTAL_BUDGET - SEARCH_PREHEAT_BUDGET {
        return 0;
    }
    state.set_step("正在预热搜索缓存…", 70);
    let day = store::today_local();
    recommender::preheat_search_cache(conn, keywords, &day, &|kw| {
        // v3.14：逐个词检查总预算，超了就不再联网（以前只在进循环前查一次，最多被拖到 16 个词）。
        if started.elapsed() > TOTAL_BUDGET - SEARCH_PREHEAT_BUDGET {
            return Vec::new();
        }
        if kw.starts_with("完结") || kw == "全本" || kw == "全集" || kw == "套装" {
            // 全本栏目的词带年份筛（实测 102 → 34 条）。
            client.search_years(kw, taxonomy::COMPLETE_YEAR_FROM, "")
        } else {
            client.search(kw)
        }
        .unwrap_or_default()
    })
}

/// 从快照条目里取书名（去重、去空白），供批量写「喜欢」用。
fn titles_from_snapshot(library: &[Value], downloads: &[Value]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for item in library.iter().chain(downloads.iter()) {
        let title = item.get("title").and_then(Value::as_str).unwrap_or("");
        if title.trim().is_empty() {
            continue;
        }
        let key = core_key(title);
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        out.push(title.trim().to_string());
    }
    out
}

/// 入口地址过期时重新探测一次；换到新地址就重建客户端（保留账号）。
fn resolve_client(job: &SyncJob, conn: &Connection) -> Arc<ZlibClient> {
    let fresh = store::get_state(conn, "last_good")
        .ok()
        .flatten()
        .map(|v| {
            let ts = v.get("checked_ts").and_then(Value::as_f64).unwrap_or(0.0);
            store::now_secs() - ts < door::CACHE_TTL as f64
        })
        .unwrap_or(false);
    if fresh {
        return job.client.clone();
    }
    let result = door::discover("auto", door::PROBE_TIMEOUT);
    if !result.ok || result.address.trim().is_empty() {
        return job.client.clone();
    }
    let address = result.address.trim().trim_end_matches('/').to_string();
    let state = json!({
        "address": address,
        "source": result.source,
        "candidates": result.candidates,
        "domains": result.domains,
        "checked_at": result.checked_at,
        "checked_ts": store::now_secs(),
    });
    let _ = store::set_state(conn, "last_good", &state);
    let current = job.client.base_url().trim_end_matches('/').to_string();
    if current != address {
        return Arc::new(ZlibClient::new(
            address,
            job.client.email().to_string(),
            job.password.clone(),
        ));
    }
    job.client.clone()
}

fn build_options(job: &SyncJob) -> recommender::BuildOptions {
    let count = job
        .settings
        .get("book_count")
        .and_then(Value::as_u64)
        .unwrap_or(10) as usize;
    let explore_ratio = job
        .settings
        .get("explore_ratio")
        .and_then(Value::as_f64)
        .filter(|f| f.is_finite())
        .unwrap_or(0.2);
    let zlib_base = job
        .settings
        .get("zlib_base")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let douban_pool = std::fs::read_to_string(job.data_home.join("douban_pool.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<DoubanItem>>(&text).ok())
        .unwrap_or_default();
    recommender::BuildOptions {
        count,
        allow_network: false,
        explore_ratio,
        today: String::new(),
        current_year: 0,
        zlib_base,
        douban_pool,
        searcher: None,
        // v3.4 AC10：成人词表过滤已移除，构建选项固定为不过滤。
        hide_adult: false,
    }
}

/// 今日书单的豆瓣简介 / 短评补齐（单独线程，尽力而为）。
fn spawn_enrich_content(db_path: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("douban-content".to_string())
        .spawn(move || {
            let Ok(conn) = store::open(&db_path) else {
                return;
            };
            let day = store::today_local();
            let _ = crate::handlers_core::enrich_booklist_content(&conn, &day);
        });
}

/// 把 `zlib_sync` 状态重置为空（退出登录用）。
pub(crate) fn clear_state(conn: &Connection) {
    let _ = store::set_state(conn, SYNC_STATE_KEY, &Value::Null);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// v3.14：同步序号——try_begin 抢到后 attempt +1、结束时 finished_attempt 追上；
    /// 重复 try_begin 被单飞挡住，不改变序号。
    #[test]
    fn attempt_and_finished_attempt_track_each_round() {
        let state = SyncState::default();
        assert_eq!(state.current_attempt(), 0);
        assert_eq!(state.snapshot()["attempt"], 0);
        assert_eq!(state.snapshot()["finished_attempt"], 0);

        assert!(state.try_begin());
        assert!(!state.try_begin(), "同步进行中不能再抢到第二次");
        assert_eq!(state.current_attempt(), 1);
        let snap = state.snapshot();
        assert_eq!(snap["attempt"], 1);
        assert_eq!(snap["finished_attempt"], 0, "还没结束前 finished 不追上");
        assert_eq!(snap["syncing"], true);

        state.finish();
        let snap = state.snapshot();
        assert_eq!(snap["attempt"], 1);
        assert_eq!(snap["finished_attempt"], 1);
        assert_eq!(snap["syncing"], false);

        assert!(state.try_begin(), "上一轮结束后允许再开一轮");
        assert_eq!(state.current_attempt(), 2);
        let snap = state.snapshot();
        assert_eq!(snap["attempt"], 2);
        assert_eq!(snap["finished_attempt"], 1);

        // 失败状态带进快照，但序号不乱。
        state.set_failed(vec!["同步失败：测试".to_string()], false);
        state.finish();
        let snap = state.snapshot();
        assert_eq!(snap["attempt"], 2);
        assert_eq!(snap["finished_attempt"], 2);
        assert!(!snap["failed"].as_array().unwrap().is_empty());
    }
}

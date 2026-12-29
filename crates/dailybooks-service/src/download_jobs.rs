//! 后台下载任务：`download.run` 立即返回 `job_id`，真正下载在后台线程里跑。
//!
//! 对齐 v2.1.2 的修复：提交不再同步等下载完成（以前会一直卡在「正在提交」），
//! 额度读本地缓存、成功后本地扣减。

use dailybooks_net::zlib::{Quota, ZlibClient};
use dailybooks_store as store;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

/// 本地缓存额度用完时，队列工作线程直接跳过下载用的文案（与 `queue_download` 提交时一致）。
pub(crate) const QUOTA_EXHAUSTED_MSG: &str =
    "今日下载额度已用完，明天再试（额度按 Z-Library 每天 10 本计算）";

/// 单个下载任务的进度与结果。
#[derive(Debug, Clone, Default)]
pub(crate) struct JobState {
    /// 创建顺序号：超过上限时淘汰最早的那个。
    pub started: u64,
    pub running: bool,
    /// v3.11：还在排队中（未轮到工作线程执行）。
    pub queued: bool,
    /// v3.11：被要求取消（当前这本下完后停止，剩余本不下载）。
    pub cancelled: bool,
    /// v3.11：入队序号（用于排序；重启后按 `created_at` 重新编号）。
    pub created_seq: u64,
    /// v3.11：入队时间（Unix 秒，`download.queue` 的 `created_at`）。
    pub created_at: i64,
    /// v3.11：真正「正在下载」的书名（不是上一次完成的那本）。
    pub current: String,
    pub total: usize,
    pub done: usize,
    pub ok_count: usize,
    pub results: Vec<Value>,
    pub error: String,
    /// 正在进行的步骤说明（例如「正在换入口重试…」），界面优先显示它。
    pub note: String,
    /// 下载完成后剩余的今日额度；`None` 表示没扣（额度未知或账号已换）。
    pub quota_remaining: Option<i64>,
}

pub(crate) type JobHandle = Arc<Mutex<JobState>>;

/// 任务表：`job_id → 进度`。只保留最近 20 个，避免内存无限涨。
pub(crate) type JobMap = Arc<Mutex<HashMap<String, JobHandle>>>;

pub(crate) fn new_job_map() -> JobMap {
    Arc::new(Mutex::new(HashMap::new()))
}

/// 同时保留的任务数上限。
const MAX_JOBS: usize = 20;
/// 任务创建序号。
static JOB_SEQ: AtomicU64 = AtomicU64::new(1);

/// 注册一个任务并返回它的句柄。
pub(crate) fn insert_job(map: &JobMap, job_id: &str, total: usize) -> JobHandle {
    let seq = JOB_SEQ.fetch_add(1, Ordering::Relaxed);
    let handle = Arc::new(Mutex::new(JobState {
        started: seq,
        created_seq: seq,
        created_at: store::now_secs() as i64,
        running: true,
        total,
        ..Default::default()
    }));
    if let Ok(mut guard) = map.lock() {
        if guard.len() >= MAX_JOBS {
            // 先清掉已结束的；还不够就淘汰最早创建的那个，保证数量不超上限。
            guard.retain(|_, job| {
                job.lock()
                    .map(|state| state.running)
                    .unwrap_or(false)
            });
        }
        while guard.len() >= MAX_JOBS {
            let oldest = guard
                .iter()
                .min_by_key(|(_, job)| job.lock().map(|state| state.started).unwrap_or(u64::MAX))
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => {
                    guard.remove(&key);
                }
                None => break,
            }
        }
        guard.insert(job_id.to_string(), handle.clone());
    }
    handle
}

/// 读一个任务的状态（给 `download.status` 用）。
///
/// `queue` 用于计算排队位置：排队中为第几位（从 1 起），否则 0。
pub(crate) fn snapshot(map: &JobMap, queue: &DownloadQueue, job_id: &str) -> Option<Value> {
    let handle = {
        let guard = map.lock().ok()?;
        guard.get(job_id).cloned()?
    };
    let state = handle.lock().ok()?.clone();
    // 状态四态：排队中 / 运行中 / 完成 / 失败（全部失败时是 `failed`）。
    let state_name = if state.queued {
        "queued".to_string()
    } else if state.running {
        "running".to_string()
    } else if state.ok_count == 0 && state.total > 0 {
        "failed".to_string()
    } else {
        "done".to_string()
    };
    let progress = if state.total == 0 {
        1.0
    } else {
        (state.done as f64 / state.total as f64).min(1.0)
    };
    // 正在下载时给「正在下的那本」（通知栏标题用）；结束后留空。
    // 兜底：老任务没记 `current` 时回退到「上一次完成的那本」，避免通知栏空白。
    let current = if state.running {
        if state.current.is_empty() {
            state
                .results
                .last()
                .and_then(|item| item.get("title").and_then(Value::as_str))
                .unwrap_or("")
                .to_string()
        } else {
            state.current.clone()
        }
    } else {
        String::new()
    };
    let position = queue.position_of(job_id);
    Some(json!({
        "ok": true,
        "job_id": job_id,
        "state": state_name,
        "position": position,
        "progress": progress,
        "current": current,
        "done": state.done,
        "total": state.total,
        "results": state.results,
        "ok_count": state.ok_count,
        "quota_remaining": state.quota_remaining,
        "error": state.error,
        "note": state.note,
        "created_at": state.created_at,
    }))
}

/// 一次下载任务的输入（线程里自己开数据库连接）。
#[derive(Clone)]
pub(crate) struct DownloadJob {
    pub job_id: String,
    pub titles: Vec<String>,
    /// 每本书的附加信息（作者 / 封皮 / 指定格式）；下标与 `titles` 对齐，缺项为空。
    pub requests: Vec<DownloadRequest>,
    /// 下载成功后是否自动写进书架（`auto_shelve`，默认开）。
    pub auto_shelve: bool,
    /// 自动入架时用的状态（默认 `want`）。
    pub shelve_status: String,
    pub client: Arc<ZlibClient>,
    pub dest_dir: PathBuf,
    pub prefer: Option<String>,
    pub db_path: PathBuf,
    /// 换入口重试时重建客户端用（凭据不落盘）。
    pub password: String,
    pub quota: Arc<Mutex<Option<Quota>>>,
    pub handle: JobHandle,
    /// 提交任务时缓存额度的「检查时间」；下载期间若换了账号或退出登录，就不再往缓存里写。
    pub quota_stamp: String,
    /// 备用入口（`last_good.domains`）：被反爬诱饵页 / 403 / 503 拦时换一个再试。
    pub fallback_bases: Vec<String>,
    /// 共享的会话客户端：换入口成功后同步替换，后面的搜索 / 同步直接用新入口。
    pub session: Arc<Mutex<Option<Arc<ZlibClient>>>>,
    pub format_order: Vec<String>,
    pub disabled_formats: Vec<String>,
}

/// 一本书的下载请求（`download.run` 的 `items[]` 一项）。
#[derive(Debug, Clone, Default)]
pub(crate) struct DownloadRequest {
    pub title: String,
    pub author: String,
    pub cover: String,
    pub format: String,
}

/// 起后台线程执行下载；结束后写下载记录、扣减额度缓存。
///
/// v3.11：不再直接起线程，下载任务统一走 [`DownloadQueue::enqueue`] 串行执行
/// （同一时间只跑一个任务，后加入的排队等待）。

// ------------------------------------------------------------------ v3.11：串行下载队列

/// 排队中的任务：完整任务 + 入队时间。
struct QueuedJob {
    job: DownloadJob,
}

struct QueueInner {
    /// 等待执行的 job_id（队首最先）。
    pending: VecDeque<String>,
    /// 正在执行的 job_id（同一时间最多一个）。
    running: Option<String>,
    /// 排队中 + 运行中的任务（结束后移出；最近结果留在 `JobMap` 里供 `recent` 查询）。
    jobs: HashMap<String, QueuedJob>,
    /// 工作线程是否已启动（避免重复起线程）。
    worker_started: bool,
    /// 要求工作线程退出（`AppService` 析构时置位）。
    shutdown: bool,
}

/// v3.11：串行下载队列。
///
/// - 常驻工作线程 `zlib-download-queue`：同一时间只执行一个任务；
/// - 排队中 / 下载中的任务按「书名 + 作者」去重；
/// - 任务结束（成功 / 失败 / 取消）时删除 `download_queue` 表里对应行；
/// - 重启后由 `AppService::new` 读表重新入队（续跑）。
pub(crate) struct DownloadQueue {
    inner: Mutex<QueueInner>,
    cond: Condvar,
    /// 实际执行下载的函数；默认 `run_job`，测试可注入假实现（避免真联网）。
    runner: Mutex<Arc<dyn Fn(DownloadJob) + Send + Sync>>,
}

impl DownloadQueue {
    /// 用真实下载逻辑构造队列（生产路径）。
    pub(crate) fn with_real_runner() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(QueueInner {
                pending: VecDeque::new(),
                running: None,
                jobs: HashMap::new(),
                worker_started: false,
                shutdown: false,
            }),
            cond: Condvar::new(),
            runner: Mutex::new(Arc::new(|job: DownloadJob| run(job))),
        })
    }

    /// 测试用：换一个下载执行器（在入队前调用，避免真联网）。
    pub(crate) fn set_runner(&self, runner: Arc<dyn Fn(DownloadJob) + Send + Sync>) {
        if let Ok(mut guard) = self.runner.lock() {
            *guard = runner;
        }
    }

    /// 入队一个任务：标记 `queued`、写 `download_queue` 表、唤醒工作线程。
    ///
    /// `created_at` 传 `None` 时用当前时间（新任务）；重启续跑时传原来的值。
    pub(crate) fn enqueue(&self, job: DownloadJob, created_at: Option<i64>) {
        let created = created_at.unwrap_or_else(|| store::now_secs() as i64);
        if let Ok(mut state) = job.handle.lock() {
            state.queued = true;
            state.running = false;
            state.cancelled = false;
            state.created_at = created;
        }
        let job_id = job.job_id.clone();
        // 先落库（幂等：`INSERT OR REPLACE`，续跑时原行仍在，重写一次无害）。
        if let Ok(conn) = store::open(&job.db_path) {
            persist_enqueue(&conn, &job, created);
        }
        {
            let mut inner = self.inner.lock().unwrap();
            // 同任务已存在（重复入队）：不重复排。
            if inner.jobs.contains_key(&job_id) || inner.pending.contains(&job_id) {
                return;
            }
            inner.jobs.insert(job_id.clone(), QueuedJob { job });
            inner.pending.push_back(job_id);
        }
        self.cond.notify_all();
    }

    /// 按「书名 + 作者」去重：已有一个排队中 / 下载中任务含相同书名与作者时，返回它的 job_id。
    pub(crate) fn find_duplicate_job(&self, requests: &[DownloadRequest]) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        for (job_id, queued) in inner.jobs.iter() {
            let active = inner.running.as_deref() == Some(job_id)
                || inner.pending.iter().any(|id| id == job_id);
            if !active {
                continue;
            }
            for req in &queued.job.requests {
                for new_req in requests {
                    if dedupe_key(&req.title, &req.author)
                        == dedupe_key(&new_req.title, &new_req.author)
                    {
                        return Some(job_id.clone());
                    }
                }
            }
        }
        None
    }

    /// 排队位置：排队中为第几位（从 1 起），否则 0。
    pub(crate) fn position_of(&self, job_id: &str) -> usize {
        let inner = self.inner.lock().unwrap();
        if inner.running.as_deref() == Some(job_id) {
            return 0;
        }
        inner
            .pending
            .iter()
            .position(|id| id == job_id)
            .map(|index| index + 1)
            .unwrap_or(0)
    }

    /// 当前运行中的 job_id（没有则 `None`）。
    pub(crate) fn running_id(&self) -> Option<String> {
        self.inner.lock().unwrap().running.clone()
    }

    /// 排队中的 job_id（按顺序）。
    pub(crate) fn pending_ids(&self) -> Vec<String> {
        self.inner.lock().unwrap().pending.iter().cloned().collect()
    }

    /// 排队中 / 运行中任务的书名列表（`download.queue` 的 `titles`）。
    pub(crate) fn job_titles(&self, job_id: &str) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        inner
            .jobs
            .get(job_id)
            .map(|queued| queued.job.titles.clone())
            .unwrap_or_default()
    }

    /// 排队中 / 运行中任务的作者列表（与 `titles` 下标对齐；`download.queue` 的 `authors`）。
    ///
    /// 客户端按「书名 + 作者」匹配书架条目，同名不同作者不串。
    pub(crate) fn job_authors(&self, job_id: &str) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        let Some(queued) = inner.jobs.get(job_id) else {
            return Vec::new();
        };
        queued
            .job
            .titles
            .iter()
            .enumerate()
            .map(|(index, _)| {
                queued
                    .job
                    .requests
                    .get(index)
                    .map(|request| request.author.clone())
                    .unwrap_or_default()
            })
            .collect()
    }

    /// 取消一个任务。
    ///
    /// - 排队中：移出队列、标 `failed`、`error="已取消"`；
    /// - 下载中：置 `cancelled`，当前这本下完就停（由 `run_job` 检查）；
    /// - 找不到：返回 `NotFound`。
    pub(crate) fn cancel(&self, job_id: &str) -> CancelOutcome {
        let mut inner = self.inner.lock().unwrap();
        if inner.running.as_deref() == Some(job_id) {
            if let Some(queued) = inner.jobs.get(job_id) {
                if let Ok(mut state) = queued.job.handle.lock() {
                    state.cancelled = true;
                }
            }
            return CancelOutcome::Running;
        }
        if let Some(pos) = inner.pending.iter().position(|id| id == job_id) {
            inner.pending.remove(pos);
            if let Some(queued) = inner.jobs.remove(job_id) {
                if let Ok(mut state) = queued.job.handle.lock() {
                    state.queued = false;
                    state.running = false;
                    state.cancelled = true;
                    state.error = "已取消".to_string();
                }
                if let Ok(conn) = store::open(&queued.job.db_path) {
                    persist_delete(&conn, job_id);
                }
            }
            return CancelOutcome::Queued;
        }
        CancelOutcome::NotFound
    }

    /// 启动常驻工作线程（每个队列只起一次）。
    pub(crate) fn ensure_worker(self: &Arc<Self>) {
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.worker_started {
                return;
            }
            inner.worker_started = true;
        }
        let queue = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("zlib-download-queue".to_string())
            .spawn(move || worker_loop(queue));
    }

    /// 让工作线程在下一轮退出（`AppService` 析构时调用；不阻塞当前任务）。
    pub(crate) fn shutdown(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.shutdown = true;
        self.cond.notify_all();
    }
}

/// 取消的结果。
pub(crate) enum CancelOutcome {
    /// 排队中：已移出队列并标为失败（`error="已取消"`）。
    Queued,
    /// 下载中：已置 `cancelled`，当前这本下完后停止。
    Running,
    /// 找不到这个任务。
    NotFound,
}

/// 工作线程：串行取队头任务，额度够就跑，否则标失败跳过；收尾删除持久化行。
///
/// 任务从 `pending` 取出后仍留在 `jobs`（去重 / `download.queue` 的书名要用），
/// 跑完才移除。
fn worker_loop(queue: Arc<DownloadQueue>) {
    loop {
        let (job_id, job) = {
            let mut inner = queue.inner.lock().unwrap();
            loop {
                if inner.shutdown {
                    return;
                }
                if let Some(id) = inner.pending.pop_front() {
                    let job = match inner.jobs.get(&id) {
                        Some(queued) => {
                            if let Ok(mut state) = queued.job.handle.lock() {
                                state.queued = false;
                                state.running = true;
                            }
                            queued.job.clone()
                        }
                        None => continue,
                    };
                    inner.running = Some(id.clone());
                    break (id, job);
                }
                inner = queue.cond.wait(inner).unwrap();
            }
        };
        // 额度用完：直接标失败、用额度文案，不下载，继续下一个（队列不会卡住）。
        if quota_exhausted(&job) {
            if let Ok(mut state) = job.handle.lock() {
                state.running = false;
                state.queued = false;
                state.error = QUOTA_EXHAUSTED_MSG.to_string();
            }
        } else {
            let runner = queue.runner.lock().unwrap().clone();
            runner(job.clone());
        }
        // 任务结束（成功 / 失败 / 取消）：删掉持久化行，并移出活动表。
        if let Ok(conn) = store::open(&job.db_path) {
            persist_delete(&conn, &job.job_id);
        }
        let mut inner = queue.inner.lock().unwrap();
        inner.jobs.remove(&job_id);
        inner.running = None;
        queue.cond.notify_all();
    }
}

/// 本地缓存额度是否已用完（内存优先，冷启动回退读持久化；额度未知时不拦）。
fn quota_exhausted(job: &DownloadJob) -> bool {
    let quota = job
        .quota
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().cloned())
        .or_else(|| {
            let conn = store::open(&job.db_path).ok()?;
            store::get_state(&conn, "zlib_quota")
                .ok()
                .flatten()
                .and_then(|value| serde_json::from_value::<Quota>(value).ok())
        });
    quota
        .map(|q| q.limit > 0 && q.remaining <= 0)
        .unwrap_or(false)
}

/// 「书名 + 作者」去重键。
fn dedupe_key(title: &str, author: &str) -> String {
    format!(
        "{}|{}",
        title.trim().to_lowercase(),
        author.trim().to_lowercase()
    )
}

/// 入队时写 `download_queue` 表。
fn persist_enqueue(conn: &Connection, job: &DownloadJob, created_at: i64) {
    let items: Vec<Value> = job
        .requests
        .iter()
        .map(|r| {
            json!({
                "title": r.title,
                "author": r.author,
                "cover": r.cover,
                "format": r.format,
            })
        })
        .collect();
    let _ = conn.execute(
        "INSERT OR REPLACE INTO download_queue(job_id, items, auto_shelve, status, created_at) \
         VALUES(?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![
            job.job_id,
            serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string()),
            if job.auto_shelve { 1 } else { 0 },
            job.shelve_status,
            created_at,
        ],
    );
}

/// 任务结束时删 `download_queue` 表里对应行。
fn persist_delete(conn: &Connection, job_id: &str) {
    let _ = conn.execute("DELETE FROM download_queue WHERE job_id = ?1", [job_id]);
}

/// 是否已被要求取消（工作线程 / `run_job` 在每本书开始前检查）。
fn job_cancelled(job: &DownloadJob) -> bool {
    job.handle.lock().map(|state| state.cancelled).unwrap_or(false)
}

/// 被取消时给剩余书一条「已取消」的结果。
fn cancelled_outcome(title: &str) -> DownloadOutcome {
    DownloadOutcome {
        ok: false,
        title: title.to_string(),
        error: "已取消".to_string(),
        ..Default::default()
    }
}

/// 测试替身：不联网，把任务直接标成「失败（未执行真实下载）」。
/// 供 `handlers_net` / `handlers_bookshelf` 等用 `AppService` 的测试换掉默认 runner。
#[cfg(test)]
pub(crate) fn noop_runner() -> Arc<dyn Fn(DownloadJob) + Send + Sync> {
    Arc::new(|job: DownloadJob| {
        if let Ok(mut state) = job.handle.lock() {
            state.running = false;
            state.queued = false;
            state.done = job.titles.len();
            state.results = job
                .titles
                .iter()
                .map(|title| {
                    json!({
                        "ok": false,
                        "title": title,
                        "error": "测试替身：未执行真实下载",
                        "file": "",
                        "ext": "",
                        "author": "",
                        "cover": "",
                        "size": 0,
                        "rating": 0.0,
                        "seconds": 0.0,
                    })
                })
                .collect();
            state.error = "测试替身：未执行真实下载".to_string();
        }
    })
}

/// 一整批下载最多等 20 分钟。
const MAX_JOB_SECS: u64 = 1200;
/// 单本书遇到入口被拦时最多换几个备用入口（避免界面长时间转圈）。
const MAX_FALLBACK_TRIES: usize = 3;

fn run(job: DownloadJob) {
    let handle = job.handle.clone();
    let job_id = job.job_id.clone();
    let db_path = job.db_path.clone();
    // 后台线程万一 panic：把任务标成结束并写明原因，界面不会永远转圈。
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_job(job))).is_err() {
        eprintln!("[下载] 任务 {job_id} 线程异常退出");
        if let Ok(mut state) = handle.lock() {
            state.running = false;
            state.error = "下载中途出错，请稍后重试".to_string();
        }
        if let Ok(conn) = store::open(&db_path) {
            if let Ok(state) = handle.lock() {
                write_progress(&conn, &job_id, &state);
            }
        }
    }
}

/// 入口类失败（被跳到诱饵域名 / 403 / 503 / 网络错误）：值得换入口重试。
fn is_entry_failure(outcome: &Result<DownloadOutcome, dailybooks_net::zlib::NetError>) -> bool {
    match outcome {
        Ok(result) => !result.ok && is_entry_error(&result.error),
        Err(_) => true,
    }
}

type DownloadOutcome = dailybooks_net::zlib::DownloadResult;

/// 用指定入口新建一个客户端（沿用原客户端的账号与格式偏好）。
fn client_for(job: &DownloadJob, current: &ZlibClient, base: &str) -> Arc<ZlibClient> {
    let next = Arc::new(ZlibClient::new(
        base.to_string(),
        current.email().to_string(),
        job.password.clone(),
    ));
    next.set_format_priority(&job.format_order, &job.disabled_formats);
    next
}

fn set_session(session: &Arc<Mutex<Option<Arc<ZlibClient>>>>, client: &Arc<ZlibClient>) {
    if let Ok(mut guard) = session.lock() {
        *guard = Some(client.clone());
    }
}

/// 重新探测一个可用的 Z-Library 入口；探测不到返回 `None`。
fn refresh_entry(conn: &Connection) -> Option<String> {
    let settings = store::load_settings(conn).ok()?;
    let found = crate::handlers_net::discover_zlib_address(conn, &settings, "auto", true).ok()?;
    let base = found
        .get("address")
        .and_then(Value::as_str)?
        .trim()
        .trim_end_matches('/')
        .to_string();
    if base.is_empty() {
        None
    } else {
        Some(base)
    }
}

fn run_job(job: DownloadJob) {
    let conn = store::open(&job.db_path).ok();
    let mut client = job.client.clone();
    let mut fallback_index = 0usize;
    let mut results = Vec::with_capacity(job.titles.len());
    let started = Instant::now();
    for (index, title) in job.titles.iter().enumerate() {
        // 取消（v3.11）：当前这本已下完，剩余本不下载，统一标「已取消」。
        if job_cancelled(&job) {
            for remaining in job.titles.iter().skip(index) {
                results.push(Ok(cancelled_outcome(remaining)));
            }
            break;
        }
        // 记录「正在下的这本」（`download.status` 的 `current`）。
        if let Ok(mut state) = job.handle.lock() {
            state.current = title.clone();
        }
        // 整批限时：一本卡满 600 秒时，后面的书不再一本本硬等。
        if started.elapsed().as_secs() >= MAX_JOB_SECS {
            let remaining = job.titles.len() - index;
            results.push(Ok(DownloadOutcome {
                ok: false,
                title: title.clone(),
                error: format!(
                    "整批下载超时（已等 {} 分钟），剩下的 {remaining} 本没有下载，请稍后重试",
                    MAX_JOB_SECS / 60
                ),
                ..Default::default()
            }));
            continue;
        }
        // 每本书可以单独指定格式（搜索结果卡片上的格式）；没给时沿用全局偏好。
        let prefer = job
            .requests
            .get(index)
            .and_then(|request| {
                if request.format.trim().is_empty() {
                    None
                } else {
                    Some(request.format.clone())
                }
            })
            .or_else(|| job.prefer.clone());
        if let Ok(mut state) = job.handle.lock() {
            state.note.clear();
        }
        let mut outcome = client.download_title(title, &job.dest_dir, prefer.as_deref());
        // 入口类失败：先换备用入口（最多 3 个，避免界面长时间转圈）。
        if is_entry_failure(&outcome) {
            if let Ok(mut state) = job.handle.lock() {
                state.note = "当前入口被拦截或连不上，正在换入口重试…".to_string();
            }
            let mut tries = 0usize;
            while tries < MAX_FALLBACK_TRIES && fallback_index < job.fallback_bases.len() {
                let base = job.fallback_bases[fallback_index].clone();
                fallback_index += 1;
                if base.trim_end_matches('/') == client.base_url().trim_end_matches('/') {
                    continue;
                }
                tries += 1;
                let next = client_for(&job, &client, &base);
                match next.download_title(title, &job.dest_dir, prefer.as_deref()) {
                    Ok(result) if result.ok => {
                        record_last_good(conn.as_ref(), &base);
                        set_session(&job.session, &next);
                        client = next;
                        outcome = Ok(result);
                        break;
                    }
                    Ok(result) => outcome = Ok(result),
                    Err(_) => {}
                }
            }
        }
        // 备用入口都失败或没有备用入口：重新探测一次最新网址，换过去再试一次。
        if is_entry_failure(&outcome) {
            if let Ok(mut state) = job.handle.lock() {
                state.note = "备用入口都不行，正在重新探测最新网址…".to_string();
            }
            if let Some(conn) = conn.as_ref() {
                if let Some(base) = refresh_entry(conn) {
                    if base.trim_end_matches('/') != client.base_url().trim_end_matches('/') {
                        let next = client_for(&job, &client, &base);
                        if let Ok(result) = next.download_title(title, &job.dest_dir, prefer.as_deref()) {
                            if result.ok {
                                record_last_good(Some(conn), &base);
                                set_session(&job.session, &next);
                                client = next;
                            }
                            outcome = Ok(result);
                        }
                    }
                }
            }
        }
        if let Ok(mut state) = job.handle.lock() {
            state.note.clear();
        }
        results.push(outcome);
    }
    // 把硬错误也转成一条「失败结果」，界面上能看到具体原因。
    let normalized: Vec<DownloadOutcome> = results
        .into_iter()
        .enumerate()
        .map(|(index, outcome)| match outcome {
            Ok(item) => item,
            Err(err) => DownloadOutcome {
                ok: false,
                title: job.titles.get(index).cloned().unwrap_or_default(),
                error: err.to_string(),
                ..Default::default()
            },
        })
        .collect();
    let (out, ok_count, quota_remaining) = finish_job(&job, conn.as_ref(), &normalized);
    if let Ok(mut state) = job.handle.lock() {
        state.running = false;
        state.done = out.len();
        state.ok_count = ok_count;
        state.results = out;
        state.quota_remaining = quota_remaining;
        if state.cancelled {
            state.error = "已取消".to_string();
        } else if ok_count == 0 {
            state.error = "下载失败，请检查网络或稍后重试".to_string();
        }
    }
    // 任务快照留在 door_state，方便「有地方看进度」；不做进程被杀后的续传。
    if let Some(conn) = conn.as_ref() {
        let state = job.handle.lock().ok().map(|s| s.clone());
        if let Some(state) = state {
            write_progress(conn, &job.job_id, &state);
        }
    }
}

/// 下载线程收尾：写下载记录（含作者 / 封皮）、成功项写书架与书库、记「喜欢」、扣额度。
///
/// 抽成独立函数是为了离线测试：传入已经拿到的「下载结果」，不发起任何网络请求。
fn finish_job(
    job: &DownloadJob,
    conn: Option<&Connection>,
    normalized: &[dailybooks_net::zlib::DownloadResult],
) -> (Vec<Value>, usize, Option<i64>) {
    let mut ok_count = 0usize;
    let mut out: Vec<Value> = Vec::with_capacity(normalized.len());
    // 下载成功的书整批写一次 catalog（逐本写会每本全表扫描一遍 catalog_books）。
    let mut catalog_entries: Vec<Value> = Vec::new();
    for (index, item) in normalized.iter().enumerate() {
        let request = job.requests.get(index).cloned().unwrap_or_default();
        if let Some(conn) = conn {
            let _ = store::insert_download(
                conn,
                &store::NewDownload {
                    job_id: job.job_id.clone(),
                    title: item.title.clone(),
                    ok: item.ok,
                    file: item.file.clone(),
                    ext: item.ext.clone(),
                    rating: item.rating,
                    size: item.size as i64,
                    author: request.author.clone(),
                    cover: request.cover.clone(),
                    error: item.error.clone(),
                    created_at: 0.0,
                },
            );
            if item.ok {
                ok_count += 1;
                // 下载成功 = 用户主动挑过这本书（AC2）：同一次任务里同一本只写一次。
                // 幂等：feedback 按 core_key UPSERT，已点「不喜欢」的不覆盖。
                let _ = dailybooks_core::taste::record_like_titles(conn, &[item.title.clone()]);
                if job.auto_shelve {
                    shelve_downloaded(conn, item, &request, &job.shelve_status);
                }
                catalog_entries.push(catalog_entry(item, &request));
            }
        }
        out.push(json!({
            "ok": item.ok,
            "title": item.title,
            "file": item.file,
            "ext": item.ext,
            "rating": item.rating,
            "size": item.size,
            "author": request.author,
            "cover": request.cover,
            "error": item.error,
            "seconds": item.seconds,
        }));
    }
    if let Some(conn) = conn {
        if !catalog_entries.is_empty() {
            let _ = dailybooks_core::catalog::import_snapshot(conn, &[], &catalog_entries, None);
        }
    }
    let quota_remaining = if ok_count > 0 {
        decrement_quota(&job.quota, conn, ok_count as i64, &job.quota_stamp)
    } else {
        None
    };
    (out, ok_count, quota_remaining)
}

/// 下载成功后写进书架：带封皮、`status` 用任务指定值，按书名判重（幂等）。
fn shelve_downloaded(
    conn: &Connection,
    item: &dailybooks_net::zlib::DownloadResult,
    request: &DownloadRequest,
    status: &str,
) {
    if !item.ok {
        return;
    }
    let _ = store::add_book(
        conn,
        &store::NewBookshelfBook {
            title: item.title.clone(),
            author: request.author.clone(),
            cover: request.cover.clone(),
            format: item.ext.clone(),
            file_path: item.file.clone(),
            status: status.to_string(),
            ..Default::default()
        },
    );
}

/// 下载成功后把这本书写进 `catalog_books`（`origin='downloads'`）。
///
/// 推荐流的封皮按 `catalog_books` 查（`feed::catalog_cover`），不写这条就查不到封面。
/// 已有条目时只补缺的字段，不覆盖；txt 没有封皮就留空，不编造。
fn catalog_entry(
    item: &dailybooks_net::zlib::DownloadResult,
    request: &DownloadRequest,
) -> Value {
    json!({
        "title": item.title,
        "author": request.author,
        "extension": item.ext,
        "cover": request.cover,
        "rating": item.rating,
        "filesize": bytes_text(item.size),
    })
}

/// 文件大小的人类可读写法（书库展示用）；0 字节留空。
fn bytes_text(size: u64) -> String {
    if size == 0 {
        return String::new();
    }
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = size as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", value.round() as u64, UNITS[unit])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

/// 把任务进度留一份快照在 `door_state`（`download_progress`）。
fn write_progress(conn: &Connection, job_id: &str, state: &JobState) {
    let value = json!({
        "job_id": job_id,
        "state": if state.running { "running" } else { "done" },
        "done": state.done,
        "total": state.total,
        "ok_count": state.ok_count,
        "error": state.error,
        "updated_at": store::now_secs(),
    });
    let _ = store::set_state(conn, "download_progress", &value);
}

/// 这个失败是否属于「入口/反爬」问题（值得换入口重试）。
fn is_entry_error(message: &str) -> bool {
    message.contains("异常域名")
        || message.contains("人机验证")
        || message.contains("HTTP 403")
        || message.contains("HTTP 503")
        || message.contains("登录已失效")
}

/// 换入口成功后记住新地址（下次搜索 / 同步直接用它）。
fn record_last_good(conn: Option<&Connection>, base: &str) {
    let Some(conn) = conn else { return };
    // 保留原来的官方域名清单，换入口以后下次还能用它们兜底。
    let domains = store::get_state(conn, "last_good")
        .ok()
        .flatten()
        .and_then(|value| value.get("domains").cloned())
        .unwrap_or_else(|| json!([]));
    let value = json!({
        "address": base.trim_end_matches('/'),
        "source": "mirror",
        "candidates": [base],
        "domains": domains,
        "checked_at": "",
        "checked_ts": store::now_secs(),
    });
    let _ = store::set_state(conn, "last_good", &value);
}

/// 下载成功后本地扣减额度（缓存值，下一次 `zlib.quota` 会刷新成真实值）。
///
/// 以持久化值为准：内存里没有额度时（冷启动、只写过库）从 `door_state` 读；
/// 返回扣减后的剩余量，没扣（账号换了 / 退出登录）时返回 `None`。
fn decrement_quota(
    quota: &Arc<Mutex<Option<Quota>>>,
    conn: Option<&Connection>,
    used: i64,
    stamp: &str,
) -> Option<i64> {
    if used <= 0 {
        return None;
    }
    // 先拿到当前额度：内存有就用内存，内存为空时回退读持久化。
    let current = {
        let guard = quota.lock().ok()?;
        match guard.as_ref() {
            Some(q) => q.clone(),
            None => store::get_state(conn?, "zlib_quota")
                .ok()
                .flatten()
                .and_then(|value| serde_json::from_value::<Quota>(value).ok())?,
        }
    };
    // 账号对不上（提交任务后换号 / 退出登录）：这次下载不扣、不写回，只留一行日志。
    if current.checked_at != stamp {
        eprintln!(
            "[下载] 跳过扣额度：额度归属已变化（当前 {}，任务提交时 {}）",
            current.checked_at, stamp
        );
        return None;
    }
    let mut next = current.clone();
    next.used = (next.used + used).min(next.limit.max(next.used));
    next.remaining = (next.limit - next.used).max(0);
    if let Ok(mut guard) = quota.lock() {
        *guard = Some(next.clone());
    }
    if let Some(conn) = conn {
        let value = json!({
            "used": next.used,
            "limit": next.limit,
            "remaining": next.remaining,
            "reset_text": next.reset_text,
            "checked_at": next.checked_at,
        });
        let _ = store::set_state(conn, "zlib_quota", &value);
    }
    Some(next.remaining)
}

#[cfg(test)]
// ------------------------------------------------------------------ v3.11 队列测试替身（供本模块与 handlers_* 共用）

/// 放行闸门（`Mutex<bool>` + `Condvar`）：测试线程打开后，所有等待的 runner 继续。
#[cfg(test)]
pub(crate) type Gate = Arc<(Mutex<bool>, Condvar)>;

#[cfg(test)]
pub(crate) fn new_gate() -> Gate {
    Arc::new((Mutex::new(false), Condvar::new()))
}

#[cfg(test)]
pub(crate) fn open_gate(gate: &Gate) {
    let (lock, cond) = &**gate;
    *lock.lock().unwrap() = true;
    cond.notify_all();
}

/// 假 runner：把任务标成运行，通知测试，然后阻塞等待放行；放行后全部标成功。
#[cfg(test)]
pub(crate) fn blocking_runner(
    started: std::sync::mpsc::Sender<String>,
    gate: Gate,
) -> Arc<dyn Fn(DownloadJob) + Send + Sync> {
    Arc::new(move |job: DownloadJob| {
        if let Ok(mut state) = job.handle.lock() {
            state.running = true;
            state.queued = false;
            state.current = job.titles.first().cloned().unwrap_or_default();
        }
        let _ = started.send(job.job_id.clone());
        let (lock, cond) = &*gate;
        let mut open = lock.lock().unwrap();
        while !*open {
            open = cond.wait(open).unwrap();
        }
        if let Ok(mut state) = job.handle.lock() {
            state.running = false;
            state.done = job.titles.len();
            state.ok_count = job.titles.len();
            state.results = job
                .titles
                .iter()
                .map(|t| json!({"ok": true, "title": t, "error": ""}))
                .collect();
        }
    })
}

/// 构造一个测试下载任务（不联网；句柄注册进 `map`，便于 `snapshot` 查询）。
#[cfg(test)]
pub(crate) fn test_job(map: &JobMap, job_id: &str, titles: &[&str], db_path: PathBuf) -> DownloadJob {
    let requests: Vec<DownloadRequest> = titles
        .iter()
        .map(|t| DownloadRequest {
            title: t.to_string(),
            author: "作者".to_string(),
            cover: String::new(),
            format: "epub".to_string(),
        })
        .collect();
    DownloadJob {
        job_id: job_id.to_string(),
        titles: titles.iter().map(|s| s.to_string()).collect(),
        requests,
        auto_shelve: false,
        shelve_status: "want".to_string(),
        client: Arc::new(ZlibClient::new("https://z-lib.by", "t@example.com", "p")),
        dest_dir: PathBuf::from("/tmp/dailybooks-queue-test"),
        prefer: None,
        db_path,
        password: "p".to_string(),
        quota: Arc::new(Mutex::new(Some(Quota {
            used: 0,
            limit: 10,
            remaining: 10,
            checked_at: "2026-12-29 09:00".to_string(),
            ..Default::default()
        }))),
        handle: insert_job(map, job_id, titles.len()),
        quota_stamp: "2026-12-29 09:00".to_string(),
        fallback_bases: Vec::new(),
        session: Arc::new(Mutex::new(None)),
        format_order: Vec::new(),
        disabled_formats: Vec::new(),
    }
}

/// 用假 runner 直接构造一个队列（不联网）。
#[cfg(test)]
pub(crate) fn queue_with(
    runner: Arc<dyn Fn(DownloadJob) + Send + Sync>,
) -> Arc<DownloadQueue> {
    Arc::new(DownloadQueue {
        inner: Mutex::new(QueueInner {
            pending: VecDeque::new(),
            running: None,
            jobs: HashMap::new(),
            worker_started: false,
            shutdown: false,
        }),
        cond: Condvar::new(),
        runner: Mutex::new(runner),
    })
}

/// 轮询直到条件成立（最多 3 秒），否则 panic。
#[cfg(test)]
pub(crate) fn wait_until(cond: impl Fn() -> bool) {
    for _ in 0..150 {
        if cond() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("等待条件超时");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppService;

    #[test]
    fn job_map_prunes_finished_jobs() {
        let map = new_job_map();
        for i in 0..25 {
            let handle = insert_job(&map, &format!("job-{i}"), 1);
            if let Ok(mut state) = handle.lock() {
                state.running = false;
            };
        }
        let len = map.lock().unwrap().len();
        assert!(len <= MAX_JOBS, "任务表应有上限，实际 {len}");
    }

    #[test]
    fn job_map_never_exceeds_limit_even_when_all_running() {
        let map = new_job_map();
        for i in 0..30 {
            insert_job(&map, &format!("job-{i}"), 1);
        }
        let len = map.lock().unwrap().len();
        assert_eq!(len, MAX_JOBS, "全部运行中时也应严格封顶");
    }

    #[test]
    fn decrement_quota_skips_when_quota_changed() {
        let quota = Arc::new(Mutex::new(Some(Quota {
            used: 1,
            limit: 10,
            remaining: 9,
            checked_at: "2026-12-26 10:00".to_string(),
            ..Default::default()
        })));
        assert_eq!(
            decrement_quota(&quota, None, 2, "2026-12-26 09:00"),
            None,
            "检查时间对不上（换了账号）就不该扣"
        );
        let q = quota.lock().unwrap().clone().unwrap();
        assert_eq!(q.used, 1, "检查时间对不上（换了账号）就不该扣");
        assert_eq!(
            decrement_quota(&quota, None, 2, "2026-12-26 10:00"),
            Some(7),
            "扣减后应返回剩余量"
        );
        assert_eq!(quota.lock().unwrap().clone().unwrap().used, 3);
    }

    #[test]
    fn decrement_quota_falls_back_to_persisted_value() {
        // 内存为空（冷启动）：从 door_state 持久化值扣，并写回。
        let _home = TestHome::new();
        let conn = dailybooks_store::in_memory().unwrap();
        let _ = dailybooks_store::set_state(
            &conn,
            "zlib_quota",
            &json!({
                "used": 1,
                "limit": 10,
                "remaining": 9,
                "reset_text": "明日",
                "checked_at": "2026-12-27 09:00",
            }),
        );
        let quota = Arc::new(Mutex::new(None));
        assert_eq!(
            decrement_quota(&quota, Some(&conn), 2, "2026-12-27 09:00"),
            Some(7),
            "冷启动（内存为空）也要能扣"
        );
        let in_memory = quota.lock().unwrap().clone().unwrap();
        assert_eq!(in_memory.used, 3, "内存里要补上扣减后的额度");
        let persisted: Quota = dailybooks_store::get_state(&conn, "zlib_quota")
            .unwrap()
            .and_then(|value| serde_json::from_value(value).ok())
            .expect("持久化额度应写回");
        assert_eq!(persisted.used, 3, "持久化额度应写回");
        assert_eq!(persisted.remaining, 7);
    }

    #[test]
    fn decrement_quota_never_goes_negative() {
        let quota = Arc::new(Mutex::new(Some(Quota {
            used: 8,
            limit: 10,
            remaining: 2,
            checked_at: "2026-12-27 08:00".to_string(),
            ..Default::default()
        })));
        assert_eq!(
            decrement_quota(&quota, None, 5, "2026-12-27 08:00"),
            Some(0)
        );
        let q = quota.lock().unwrap().clone().unwrap();
        assert_eq!(q.used, 10);
        assert_eq!(q.remaining, 0);
    }

    // ---------------------------------------------------------- 收尾逻辑（离线，注入下载结果）

    /// 测试用临时数据目录：独占 `DAILY_BOOKS_HOME`，Drop 时还原。
    struct TestHome(tempfile::TempDir, Option<String>, std::sync::MutexGuard<'static, ()>);

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    impl TestHome {
        fn new() -> Self {
            let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let dir = tempfile::tempdir().expect("创建临时数据目录失败");
            let prev = std::env::var("DAILY_BOOKS_HOME").ok();
            std::env::set_var("DAILY_BOOKS_HOME", dir.path());
            Self(dir, prev, guard)
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            match &self.1 {
                Some(value) => std::env::set_var("DAILY_BOOKS_HOME", value),
                None => std::env::remove_var("DAILY_BOOKS_HOME"),
            }
        }
    }

    /// 离线构造一个下载任务：不联网，只用来测「下载完要干的事」。
    fn offline_job(
        results: Vec<dailybooks_net::zlib::DownloadResult>,
        quota: Quota,
    ) -> (DownloadJob, Vec<DownloadRequest>) {
        let requests: Vec<DownloadRequest> = results
            .iter()
            .map(|item| DownloadRequest {
                title: item.title.clone(),
                author: "作者".to_string(),
                cover: if item.title == "斗破苍穹" {
                    "https://img.example/a.jpg".to_string()
                } else {
                    String::new()
                },
                format: item.ext.clone(),
            })
            .collect();
        let titles: Vec<String> = results.iter().map(|item| item.title.clone()).collect();
        let job = DownloadJob {
            job_id: "job-offline".to_string(),
            titles,
            requests: requests.clone(),
            auto_shelve: true,
            shelve_status: "want".to_string(),
            client: Arc::new(ZlibClient::new("https://z-lib.by", "t@example.com", "p")),
            dest_dir: std::path::PathBuf::from("/tmp/dailybooks-test"),
            prefer: None,
            db_path: std::path::PathBuf::from("/tmp/dailybooks-offline.db"),
            password: "p".to_string(),
            quota: Arc::new(Mutex::new(Some(quota))),
            handle: insert_job(&new_job_map(), "job-offline", 1),
            quota_stamp: "2026-12-27 09:00".to_string(),
            fallback_bases: Vec::new(),
            session: Arc::new(Mutex::new(None)),
            format_order: Vec::new(),
            disabled_formats: Vec::new(),
        };
        (job, requests)
    }

    fn ok_result(title: &str, ext: &str) -> dailybooks_net::zlib::DownloadResult {
        dailybooks_net::zlib::DownloadResult {
            ok: true,
            title: title.to_string(),
            file: format!("/tmp/{title}.{ext}"),
            ext: ext.to_string(),
            size: 1024 * 1024,
            ..Default::default()
        }
    }

    /// 查 `catalog_books` 里这条书的 origin / 封皮（收尾写入的校验用）。
    fn catalog_row(conn: &Connection, title: &str) -> (String, String) {
        conn.query_row(
            "SELECT origin, cover FROM catalog_books WHERE title = ?1",
            [title],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .unwrap_or_else(|_| panic!("下载成功的书应写进 catalog_books（{title}）"))
    }

    #[test]
    fn finish_job_success_shelves_with_cover_and_charges_quota() {
        let _home = TestHome::new();
        let conn = dailybooks_store::in_memory().unwrap();
        let results = vec![ok_result("斗破苍穹", "epub")];
        let (job, _requests) = offline_job(results.clone(), Quota {
            used: 1,
            limit: 10,
            remaining: 9,
            checked_at: "2026-12-27 09:00".to_string(),
            ..Default::default()
        });
        // 没有结果时不该写任何东西。
        assert!(finish_job(&job, Some(&conn), &[]).0.is_empty());

        let (out, ok_count, remaining) = finish_job(&job, Some(&conn), &results);
        assert_eq!(ok_count, 1, "一本成功应计 1");
        assert_eq!(remaining, Some(8), "成功 1 本应扣 1 额度");
        assert_eq!(out[0]["cover"], "https://img.example/a.jpg", "结果要带封皮");
        assert_eq!(out[0]["author"], "作者");

        // 额度：一次成功扣 1，内存与持久化都更新。
        assert_eq!(job.quota.lock().unwrap().clone().unwrap().remaining, 8);
        let persisted: Quota = dailybooks_store::get_state(&conn, "zlib_quota")
            .unwrap()
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap();
        assert_eq!(persisted.remaining, 8, "下载结束要把额度写回");

        // 书架：有书、带封皮、状态 want、按书名幂等。
        let entries = dailybooks_store::list_bookshelf(
            &conn,
            &dailybooks_store::BookshelfFilter::default(),
        )
        .unwrap();
        assert_eq!(entries.len(), 1, "成功的书应进书架");
        assert_eq!(entries[0].title, "斗破苍穹");
        assert_eq!(entries[0].cover, "https://img.example/a.jpg", "书架应带真封皮");
        assert_eq!(entries[0].status, "want", "自动入架状态应为 want");
        // 书库：origin=downloads，封皮可查（推荐流靠它找封面）。
        let (origin, cover) = catalog_row(&conn, "斗破苍穹");
        assert_eq!(origin, "downloads");
        assert_eq!(cover, "https://img.example/a.jpg");
        // 记「喜欢」。
        let like = dailybooks_core::feedback::list_feedback(&conn).unwrap();
        assert!(
            like.iter().any(|row| row.verdict == "like"),
            "下载成功应记「喜欢」"
        );

        // 再跑一次同样的收尾：书架按书名判重，不会多出一条。
        let _ = finish_job(&job, Some(&conn), &results);
        assert_eq!(
            dailybooks_store::list_bookshelf(&conn, &dailybooks_store::BookshelfFilter::default())
                .unwrap()
                .len(),
            1,
            "按书名判重，重复下载不该多一条"
        );

        // 下载记录：作者与封皮都落库。
        let rows = dailybooks_store::list_downloads(&conn, 10).unwrap();
        let row = rows
            .iter()
            .find(|r| r.title == "斗破苍穹")
            .expect("应有一条下载记录");
        assert_eq!(row.author, "作者");
        assert_eq!(row.cover, "https://img.example/a.jpg");
    }

    #[test]
    fn finish_job_failure_skips_shelf_and_quota() {
        let _home = TestHome::new();
        let conn = dailybooks_store::in_memory().unwrap();
        let results = vec![dailybooks_net::zlib::DownloadResult {
            ok: false,
            title: "无源书".to_string(),
            error: "没有可下载的版本".to_string(),
            ..Default::default()
        }];
        let (job, _) = offline_job(results.clone(), Quota {
            used: 0,
            limit: 10,
            remaining: 10,
            checked_at: "2026-12-27 09:00".to_string(),
            ..Default::default()
        });
        let (out, ok_count, remaining) = finish_job(&job, Some(&conn), &results);
        assert_eq!(ok_count, 0, "失败项不计成功");
        assert_eq!(remaining, None, "失败不扣额度");
        assert_eq!(out[0]["ok"], false);
        assert_eq!(out[0]["error"], "没有可下载的版本", "失败原因要透出");
        assert_eq!(
            dailybooks_store::list_bookshelf(&conn, &dailybooks_store::BookshelfFilter::default())
                .unwrap()
                .len(),
            0,
            "失败项不该进书架"
        );
        assert_eq!(
            job.quota.lock().unwrap().clone().unwrap().remaining,
            10,
            "额度不变"
        );
        // 失败项也不该写进书库。
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM catalog_books", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "失败项不该写 catalog_books");
    }

    #[test]
    fn finish_job_partial_success_charges_only_ok() {
        let _home = TestHome::new();
        let conn = dailybooks_store::in_memory().unwrap();
        let results = vec![
            ok_result("剑来", "epub"),
            dailybooks_net::zlib::DownloadResult {
                ok: false,
                title: "找不到".to_string(),
                error: "搜索不到这本书".to_string(),
                ..Default::default()
            },
        ];
        let (job, _) = offline_job(results.clone(), Quota {
            used: 0,
            limit: 10,
            remaining: 10,
            checked_at: "2026-12-27 09:00".to_string(),
            ..Default::default()
        });
        let (_out, ok_count, remaining) = finish_job(&job, Some(&conn), &results);
        assert_eq!(ok_count, 1, "部分成功只算成功的本数");
        assert_eq!(remaining, Some(9), "按成功本数扣额度");
        let entries = dailybooks_store::list_bookshelf(
            &conn,
            &dailybooks_store::BookshelfFilter::default(),
        )
        .unwrap();
        assert_eq!(entries.len(), 1, "只成功的那本进书架");
        assert_eq!(entries[0].title, "剑来");
    }

    #[test]
    fn finish_job_no_cover_stays_blank() {
        // txt 搜索卡片没有封面：留空，不编造。
        let _home = TestHome::new();
        let conn = dailybooks_store::in_memory().unwrap();
        let results = vec![ok_result("纯文本", "txt")];
        let (job, _) = offline_job(results.clone(), Quota {
            used: 0,
            limit: 10,
            remaining: 10,
            checked_at: "2026-12-27 09:00".to_string(),
            ..Default::default()
        });
        let (out, _ok, _rest) = finish_job(&job, Some(&conn), &results);
        assert_eq!(out[0]["cover"], "", "没有封皮就留空");
        let entries = dailybooks_store::list_bookshelf(
            &conn,
            &dailybooks_store::BookshelfFilter::default(),
        )
        .unwrap();
        assert_eq!(entries[0].cover, "", "书架封皮留空，不编造");
        let (_origin, cover) = catalog_row(&conn, "纯文本");
        assert_eq!(cover, "", "书库封皮同样留空");
    }

    #[test]
    fn entry_failure_detects_blocked_errors_only() {
        let blocked = Ok(DownloadOutcome {
            ok: false,
            title: "某书".to_string(),
            error: "搜索被拦截：当前入口被人机验证拦截（HTTP 503）".to_string(),
            ..Default::default()
        });
        assert!(is_entry_failure(&blocked), "503 人机验证应算入口失败");
        let not_found = Ok(DownloadOutcome {
            ok: false,
            title: "某书".to_string(),
            error: "没找到《某书》的可下载版本（0 条结果）".to_string(),
            ..Default::default()
        });
        assert!(!is_entry_failure(&not_found), "搜不到书不算入口失败");
        let network = Err(dailybooks_net::zlib::NetError::Other("连接超时".to_string()));
        assert!(is_entry_failure(&network), "网络错误应算入口失败");
        let ok = Ok(DownloadOutcome { ok: true, ..Default::default() });
        assert!(!is_entry_failure(&ok));
    }

    #[test]
    fn record_last_good_keeps_existing_domains() {
        let _home = TestHome::new();
        let conn = dailybooks_store::in_memory().unwrap();
        dailybooks_store::set_state(
            &conn,
            "last_good",
            &json!({
                "address": "https://old.example",
                "source": "mirror",
                "candidates": ["https://old.example"],
                "domains": ["https://a.example", "https://b.example"],
                "checked_ts": 1.0,
            }),
        )
        .unwrap();
        record_last_good(Some(&conn), "https://new.example/");
        let state = dailybooks_store::get_state(&conn, "last_good")
            .unwrap()
            .unwrap();
        assert_eq!(state["address"], "https://new.example");
        assert_eq!(
            state["domains"],
            json!(["https://a.example", "https://b.example"]),
            "换入口后原来的备用域名清单不能丢"
        );
    }


    // ---------------------------------------------------------- v3.10 AC7
    // 「下载换入口成功」的端到端集成测试：主入口被 503 人机验证拦，备用入口给
    // 搜索页 / 书籍页 / 文件；断言下载成功、`last_good` 指向备用入口且 `domains`
    // 不丢（`record_last_good` 保留原域名清单）。

    /// 503「Checking your browser」挑战页。解不出答案时 `send_request` 会重发
    /// 同一请求 `MAX_CHALLENGE_SOLVES = 2` 次才返 503 → 每个路径约 3 次命中。
    const BROWSER_CHECK_HTML: &str = "<!DOCTYPE html><html><head><title>Checking your browser ...</title></head><body><p>Checking your browser</p></body></html>";

    /// 搜索页：一张 `<z-bookcard>`（`href` 指向书籍页、`download` 指向下载链接）。
    const SEARCH_HTML: &str = "<html><body>\
        <z-bookcard id=\"1\" href=\"/book/1/x.html\" download=\"/dl/tok\" \
        extension=\"epub\" rating=\"5.0\" language=\"chinese\">\
        <div slot=\"title\">测试书</div><div slot=\"author\">某作者</div>\
        </z-bookcard></body></html>";

    /// 书籍页：一个指向下载链接的 `<a>`。
    const BOOK_HTML: &str =
        "<html><body><a class=\"dlButton\" href=\"/dl/tok\">epub download</a></body></html>";

    /// 登录表单页（`login_session` 解析 CSRF token 用）。
    const LOGIN_HTML: &str = r#"<!doctype html><html><body>
        <form id="loginForm" action="/login" method="post">
          <input type="hidden" name="_token" value="csrf123">
          <input type="email" name="email" value="">
          <input type="password" name="password" value="">
          <button type="submit" name="submit" value="Login">登录</button>
        </form></body></html>"#;

    /// 下载文件的真实字节（非 HTML，`is_rejection` 按 Content-Type + 前 512 字节判）。
    const EPUB_BYTES: &[u8] = b"PK\x03\x04fake-epub-mirror-content";

    /// 记下一个 mock 服务器收到的路径（去 query）。
    #[derive(Clone, Default)]
    struct HitLog(Arc<Mutex<Vec<String>>>);

    impl HitLog {
        fn new() -> Self {
            Self(Arc::new(Mutex::new(Vec::new())))
        }

        fn record(&self, url: &str) {
            let path = url.split('?').next().unwrap_or("").to_string();
            self.0.lock().unwrap().push(path);
        }

        fn count(&self, prefix: &str) -> usize {
            self.0.lock().unwrap().iter().filter(|p| p.starts_with(prefix)).count()
        }

        fn has(&self, prefix: &str) -> bool {
            self.0.lock().unwrap().iter().any(|p| p.starts_with(prefix))
        }

        fn total(&self) -> usize {
            self.0.lock().unwrap().len()
        }
    }

    /// 测试用 mock 服务器（与 `zlib.rs` 里的 `MockServer` 同构）。
    struct MockServer {
        base: String,
        stop: Arc<std::sync::atomic::AtomicBool>,
        _handle: std::thread::JoinHandle<()>,
    }

    impl MockServer {
        fn start<F>(handler: F) -> Self
        where
            F: Fn(tiny_http::Request) + Send + Sync + 'static,
        {
            let server = tiny_http::Server::http("127.0.0.1:0").expect("启动 mock 服务失败");
            let base = match server.server_addr() {
                tiny_http::ListenAddr::IP(addr) => format!("http://{addr}"),
                _ => panic!("意外的监听地址"),
            };
            let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stop_thread = stop.clone();
            let handle = std::thread::spawn(move || {
                while !stop_thread.load(Ordering::SeqCst) {
                    match server.recv_timeout(std::time::Duration::from_millis(50)) {
                        Ok(Some(request)) => handler(request),
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
            });
            Self {
                base,
                stop,
                _handle: handle,
            }
        }
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
        }
    }

    fn respond_html(req: tiny_http::Request, status: u16, html: &str) {
        let response = tiny_http::Response::from_data(html.as_bytes().to_vec())
            .with_status_code(tiny_http::StatusCode(status))
            .with_header(
                tiny_http::Header::from_bytes(
                    &b"Content-Type"[..],
                    "text/html; charset=utf-8".as_bytes(),
                )
                .unwrap(),
            );
        let _ = req.respond(response);
    }

    fn respond_epub(req: tiny_http::Request) {
        let response = tiny_http::Response::from_data(EPUB_BYTES.to_vec())
            .with_status_code(tiny_http::StatusCode(200))
            .with_header(
                tiny_http::Header::from_bytes(
                    &b"Content-Type"[..],
                    "application/epub".as_bytes(),
                )
                .unwrap(),
            )
            .with_header(
                tiny_http::Header::from_bytes(
                    &b"Content-Disposition"[..],
                    b"attachment; filename=\"testbook.epub\"",
                )
                .unwrap(),
            );
        let _ = req.respond(response);
    }

    /// 登录在任何入口都要通（否则 `ensure_login` 直接报错，测不到换入口）；
    /// `good=false` 时搜索 / 书籍页 / 下载一律 503 挑战页。
    fn serve(req: tiny_http::Request, good: bool, hits: &HitLog) {
        let method = req.method().as_str();
        let path = req.url().split('?').next().unwrap_or("").to_string();
        hits.record(&path);
        if path == "/login" && method == "GET" {
            let response = tiny_http::Response::from_data(LOGIN_HTML.as_bytes().to_vec())
                .with_status_code(tiny_http::StatusCode(200))
                .with_header(
                    tiny_http::Header::from_bytes(
                        &b"Content-Type"[..],
                        "text/html; charset=utf-8".as_bytes(),
                    )
                    .unwrap(),
                )
                .with_header(
                    tiny_http::Header::from_bytes(
                        &b"Set-Cookie"[..],
                        "csrf=cookie123; Path=/".as_bytes(),
                    )
                    .unwrap(),
                );
            let _ = req.respond(response);
            return;
        }
        if path == "/login" {
            let response = tiny_http::Response::from_data(Vec::new())
                .with_status_code(tiny_http::StatusCode(302))
                .with_header(
                    tiny_http::Header::from_bytes(
                        &b"Location"[..],
                        "/profile/42".as_bytes(),
                    )
                    .unwrap(),
                )
                .with_header(
                    tiny_http::Header::from_bytes(
                        &b"Set-Cookie"[..],
                        "remix_userkey=secretkey; Path=/; HttpOnly".as_bytes(),
                    )
                    .unwrap(),
                )
                .with_header(
                    tiny_http::Header::from_bytes(
                        &b"Set-Cookie"[..],
                        "remix_userid=42; Path=/".as_bytes(),
                    )
                    .unwrap(),
                );
            let _ = req.respond(response);
            return;
        }
        if path == "/profile" || path.starts_with("/profile/") {
            respond_html(req, 200, "<html><body><h1>个人页</h1></body></html>");
            return;
        }
        if !good {
            respond_html(req, 503, BROWSER_CHECK_HTML);
            return;
        }
        if path.starts_with("/s/") {
            respond_html(req, 200, SEARCH_HTML);
        } else if path == "/book/1/x.html" {
            respond_html(req, 200, BOOK_HTML);
        } else if path == "/dl/tok" {
            respond_epub(req);
        } else {
            respond_html(req, 404, "<html>not found</html>");
        }
    }

    /// 按 `offline_job()` 的口径组装一个真实下载任务（不联网），
    /// 只把 `client` / `fallback_bases` / `dest_dir` / `db_path` 换成测试自己的。
    fn real_job(
        client: Arc<ZlibClient>,
        fallback_bases: Vec<String>,
        dest_dir: PathBuf,
        db_path: PathBuf,
        quota: Quota,
    ) -> DownloadJob {
        let title = "测试书".to_string();
        DownloadJob {
            job_id: "job-mirror".to_string(),
            titles: vec![title],
            requests: vec![DownloadRequest {
                title: "测试书".to_string(),
                author: "某作者".to_string(),
                cover: String::new(),
                format: "epub".to_string(),
            }],
            auto_shelve: true,
            shelve_status: "want".to_string(),
            client,
            dest_dir,
            prefer: Some("epub".to_string()),
            db_path,
            password: "p".to_string(),
            quota: Arc::new(Mutex::new(Some(quota))),
            handle: insert_job(&new_job_map(), "job-mirror", 1),
            quota_stamp: "2026-12-28 10:00".to_string(),
            fallback_bases,
            session: Arc::new(Mutex::new(None)),
            format_order: Vec::new(),
            disabled_formats: Vec::new(),
        }
    }

    fn stub_quota() -> Quota {
        Quota {
            used: 0,
            limit: 10,
            remaining: 10,
            checked_at: "2026-12-28 10:00".to_string(),
            ..Default::default()
        }
    }

    /// 同步跑一遍 `run_job` 的下载循环（不进后台线程），返回归一化后的结果。
    fn run_download(job: &DownloadJob) -> Vec<dailybooks_net::zlib::DownloadResult> {
        let conn = store::open(&job.db_path).ok();
        let mut cur = job.client.clone();
        let mut results = Vec::new();
        for title in &job.titles {
            let prefer = job.requests.first().and_then(|r| {
                if r.format.trim().is_empty() {
                    None
                } else {
                    Some(r.format.clone())
                }
            });
            let mut outcome = cur.download_title(title, &job.dest_dir, prefer.as_deref());
            if is_entry_failure(&outcome) {
                let mut tries = 0usize;
                let mut index = 0usize;
                while tries < MAX_FALLBACK_TRIES && index < job.fallback_bases.len() {
                    let base = job.fallback_bases[index].clone();
                    index += 1;
                    if base.trim_end_matches('/') == cur.base_url().trim_end_matches('/') {
                        continue;
                    }
                    tries += 1;
                    let next = client_for(job, &cur, &base);
                    match next.download_title(title, &job.dest_dir, prefer.as_deref()) {
                        Ok(result) if result.ok => {
                            record_last_good(conn.as_ref(), &base);
                            cur = next;
                            outcome = Ok(result);
                            break;
                        }
                        Ok(result) => outcome = Ok(result),
                        Err(_) => {}
                    }
                }
            }
            results.push(match outcome {
                Ok(item) => item,
                Err(err) => dailybooks_net::zlib::DownloadResult {
                    ok: false,
                    title: title.clone(),
                    error: err.to_string(),
                    ..Default::default()
                },
            });
        }
        results
    }

    #[test]
    fn mirror_switch_succeeds_and_keeps_domains() {
        let _home = TestHome::new();
        // 主入口（坏）：登录通，其余一律 503 挑战页。
        let hits_bad = HitLog::new();
        let bad = MockServer::start({
            let hits = hits_bad.clone();
            move |req| serve(req, false, &hits)
        });
        // 备用入口（好）：搜索页 + 书籍页 + 文件。
        let hits_good = HitLog::new();
        let good = MockServer::start({
            let hits = hits_good.clone();
            move |req| serve(req, true, &hits)
        });

        let home_dir = _home.0.path().to_path_buf();
        let db_path = home_dir.join("daily-books-mirror.db");
        let conn = store::open(&db_path).unwrap();
        let preseeded_domains = json!(["https://z-lib.example", "https://mirror.example"]);
        store::set_state(
            &conn,
            "last_good",
            &json!({
                "address": bad.base,
                "source": "mirror",
                "candidates": [bad.base],
                "domains": preseeded_domains,
                "checked_ts": 1.0,
            }),
        )
        .unwrap();

        // `password` 必须非空：`ensure_login` → `login_session` 在密码为空时直接报 `Config`。
        let client = Arc::new(ZlibClient::new(bad.base.clone(), "t@example.com", "p"));
        let dest_dir = home_dir.join("downloads");
        let job = real_job(
            client,
            vec![good.base.clone()],
            dest_dir.clone(),
            db_path.clone(),
            stub_quota(),
        );
        let results = run_download(&job);
        let (out, ok_count, _rest) = finish_job(&job, Some(&conn), &results);

        assert_eq!(ok_count, 1, "经备用入口应下载成功 1 本");
        assert_eq!(out[0]["ok"], true, "{out:?}");
        assert_eq!(out[0]["ext"], "epub");

        // 文件真的落盘、内容等于 mock 给的字节。
        let files: Vec<_> = std::fs::read_dir(&dest_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|e| e == "epub").unwrap_or(false))
            .collect();
        assert_eq!(files.len(), 1, "下载目录里应只有这一个 epub");
        assert_eq!(
            std::fs::read(&files[0]).unwrap(),
            EPUB_BYTES,
            "落盘内容应等于 mock 给的字节"
        );

        // `last_good` 指向备用入口（去尾斜杠），source=mirror，domains 保留。
        let state = store::get_state(&conn, "last_good").unwrap().unwrap();
        assert_eq!(
            state["address"],
            good.base.trim_end_matches('/'),
            "换入口成功后 last_good.address 应是备用入口"
        );
        assert_eq!(state["source"], "mirror");
        assert_eq!(
            state["domains"],
            preseeded_domains,
            "换入口后原来的域名清单不能丢"
        );

        // 主入口确实被先撞了（503 挑战页），备用入口三类路径都到了。
        assert!(
            hits_bad.count("/s/") >= 1,
            "应先撞主入口（至少一次搜索请求）"
        );
        // 主入口至少被请求 3 次：登录 + 搜索（`send_request` 解不出挑战答案时重发 2 次）。
        assert!(
            hits_bad.total() >= 3,
            "主入口应被反复撞（≥3 次），实际 {}",
            hits_bad.total()
        );
        assert!(hits_good.has("/s/"), "备用入口应收到搜索请求");
        assert!(hits_good.has("/book/"), "备用入口应收到书籍页请求");
        assert!(hits_good.has("/dl/"), "备用入口应收到下载请求");
    }

    #[test]
    fn mirror_switch_all_bad_yields_zero_and_keeps_address() {
        let _home = TestHome::new();
        let hits_bad = HitLog::new();
        let bad = MockServer::start({
            let hits = hits_bad.clone();
            move |req| serve(req, false, &hits)
        });
        let hits_bad2 = HitLog::new();
        let bad2 = MockServer::start({
            let hits = hits_bad2.clone();
            move |req| serve(req, false, &hits)
        });

        let home_dir = _home.0.path().to_path_buf();
        let db_path = home_dir.join("daily-books-mirror2.db");
        let conn = store::open(&db_path).unwrap();
        store::set_state(
            &conn,
            "last_good",
            &json!({
                "address": bad.base,
                "source": "mirror",
                "candidates": [bad.base],
                "domains": ["https://z-lib.example"],
                "checked_ts": 1.0,
            }),
        )
        .unwrap();

        let client = Arc::new(ZlibClient::new(bad.base.clone(), "t@example.com", "p"));
        let dest_dir = home_dir.join("downloads2");
        let job = real_job(
            client,
            vec![bad2.base.clone()],
            dest_dir,
            db_path.clone(),
            stub_quota(),
        );
        let results = run_download(&job);
        let (_out, ok_count, _rest) = finish_job(&job, Some(&conn), &results);

        assert_eq!(ok_count, 0, "备用入口全坏时 ok_count 应为 0");
        let state = store::get_state(&conn, "last_good").unwrap().unwrap();
        assert_eq!(
            state["address"],
            bad.base,
            "备用入口全坏时 last_good.address 不应被改"
        );
    }

    // ---------------------------------------------------------- v3.11 AC3：串行下载队列

    #[test]
    fn queue_runs_jobs_one_at_a_time() {
        let _home = TestHome::new();
        let db_path = _home.0.path().join("queue-serial.db");
        let _ = store::open(&db_path).unwrap();
        let map = new_job_map();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let gate = new_gate();
        let queue = queue_with(blocking_runner(started_tx, gate.clone()));
        queue.ensure_worker();

        queue.enqueue(test_job(&map, "job-a", &["书A"], db_path.clone()), None);
        queue.enqueue(test_job(&map, "job-b", &["书B"], db_path.clone()), None);

        // A 先跑；B 在 A 结束前不开始。
        assert_eq!(
            started_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            "job-a"
        );
        assert_eq!(queue.running_id().as_deref(), Some("job-a"), "A 应在运行");
        assert_eq!(
            queue.pending_ids(),
            vec!["job-b".to_string()],
            "B 应还在排队"
        );
        assert_eq!(queue.position_of("job-b"), 1, "排队位置从 1 起");
        assert_eq!(queue.position_of("job-a"), 0, "运行中的位置为 0");
        // 入队要写 `download_queue` 表（重启续跑靠它）。
        let conn = store::open(&db_path).unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM download_queue", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 2, "入队应把两个任务都写进表");

        // 放行 A，B 才开跑。
        open_gate(&gate);
        assert_eq!(
            started_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            "job-b"
        );
        assert_eq!(queue.running_id().as_deref(), Some("job-b"));

        wait_until(|| queue.running_id().is_none());
        queue.shutdown();
    }

    #[test]
    fn cancel_queued_job_marks_failed_and_skips() {
        let _home = TestHome::new();
        let db_path = _home.0.path().join("queue-cancel-queued.db");
        let _ = store::open(&db_path).unwrap();
        let map = new_job_map();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let gate = new_gate();
        let queue = queue_with(blocking_runner(started_tx, gate.clone()));
        queue.ensure_worker();

        queue.enqueue(test_job(&map, "job-a", &["书A"], db_path.clone()), None);
        queue.enqueue(test_job(&map, "job-b", &["书B"], db_path.clone()), None);
        assert_eq!(
            started_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            "job-a",
            "A 先跑"
        );

        // 取消排队中的 B。
        assert!(matches!(queue.cancel("job-b"), CancelOutcome::Queued));
        assert!(
            !queue.pending_ids().contains(&"job-b".to_string()),
            "B 应移出队列"
        );
        let snap = snapshot(&map, &queue, "job-b").expect("B 的状态应可查");
        assert_eq!(snap["state"], "failed", "{snap}");
        assert_eq!(snap["error"], "已取消", "{snap}");
        assert_eq!(snap["position"], 0);

        // 放行 A 后，B 不再被执行（只有 A 一个结果）。
        open_gate(&gate);
        wait_until(|| queue.running_id().is_none());
        let a_snap = snapshot(&map, &queue, "job-a").unwrap();
        assert_eq!(a_snap["state"], "done");
        queue.shutdown();
    }

    #[test]
    fn cancel_running_job_stops_after_current_book() {
        let _home = TestHome::new();
        let db_path = _home.0.path().join("queue-cancel-running.db");
        let _ = store::open(&db_path).unwrap();
        let map = new_job_map();
        let (after_first_tx, after_first_rx) = std::sync::mpsc::channel();
        let gate = new_gate();
        let wait_gate = gate.clone();
        // 模拟 `run_job`：每本开始前检查取消，下完第一本后等测试放行。
        let runner: Arc<dyn Fn(DownloadJob) + Send + Sync> = Arc::new(move |job: DownloadJob| {
            let mut results: Vec<DownloadOutcome> = Vec::new();
            for (index, title) in job.titles.iter().enumerate() {
                if job_cancelled(&job) {
                    for remaining in job.titles.iter().skip(index) {
                        results.push(cancelled_outcome(remaining));
                    }
                    break;
                }
                if let Ok(mut state) = job.handle.lock() {
                    state.current = title.clone();
                }
                results.push(DownloadOutcome {
                    ok: true,
                    title: title.clone(),
                    file: format!("/tmp/{title}.epub"),
                    ext: "epub".to_string(),
                    ..Default::default()
                });
                if index == 0 {
                    let _ = after_first_tx.send(());
                    let (lock, cond) = &*wait_gate;
                    let mut open = lock.lock().unwrap();
                    while !*open {
                        open = cond.wait(open).unwrap();
                    }
                }
            }
            let ok_count = results.iter().filter(|r| r.ok).count();
            if let Ok(mut state) = job.handle.lock() {
                state.running = false;
                state.queued = false;
                state.done = results.len();
                state.ok_count = ok_count;
                state.results = results
                    .iter()
                    .map(|r| {
                        json!({"ok": r.ok, "title": r.title, "error": r.error, "file": r.file, "ext": r.ext})
                    })
                    .collect();
                if state.cancelled {
                    state.error = "已取消".to_string();
                }
            }
        });
        let queue = queue_with(runner);
        queue.ensure_worker();

        queue.enqueue(test_job(&map, "job-run", &["书一", "书二"], db_path.clone()), None);
        assert!(
            after_first_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .is_ok(),
            "第一本应下完"
        );
        // 下载中取消：置 cancelled。
        assert!(matches!(queue.cancel("job-run"), CancelOutcome::Running));
        open_gate(&gate);

        wait_until(|| {
            snapshot(&map, &queue, "job-run")
                .map(|s| s["state"].as_str() != Some("running"))
                .unwrap_or(false)
        });
        let snap = snapshot(&map, &queue, "job-run").unwrap();
        assert_eq!(snap["ok_count"], 1, "第一本成功：{snap}");
        assert_eq!(snap["done"], 2, "两本都记录了（第二本标已取消）：{snap}");
        assert_eq!(snap["results"][1]["error"], "已取消", "{snap}");
        assert_eq!(snap["error"], "已取消", "{snap}");
        queue.shutdown();
    }

    #[test]
    fn queue_skips_job_when_quota_used_up() {
        let _home = TestHome::new();
        let db_path = _home.0.path().join("queue-quota.db");
        let conn = store::open(&db_path).unwrap();
        let map = new_job_map();
        let mut job = test_job(&map, "job-q", &["书X"], db_path.clone());
        job.quota = Arc::new(Mutex::new(Some(Quota {
            used: 10,
            limit: 10,
            remaining: 0,
            checked_at: "2026-12-29 09:00".to_string(),
            ..Default::default()
        })));
        // 若额度检查失效、runner 被调用，测试立即失败。
        let queue = queue_with(Arc::new(|_job: DownloadJob| {
            panic!("额度用完不应执行下载");
        }));
        queue.ensure_worker();
        queue.enqueue(job, None);

        wait_until(|| {
            snapshot(&map, &queue, "job-q")
                .map(|s| s["state"].as_str() == Some("failed"))
                .unwrap_or(false)
        });
        let snap = snapshot(&map, &queue, "job-q").unwrap();
        assert_eq!(snap["state"], "failed");
        assert!(
            snap["error"].as_str().unwrap().contains("额度已用完"),
            "{snap}"
        );
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM download_queue", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "额度用完的任务结束后应删表行");
        queue.shutdown();
    }

    #[test]
    fn download_queue_dedupes_same_title_author() {
        let _home = TestHome::new();
        let db_path = _home.0.path().join("queue-dedupe.db");
        let _ = store::open(&db_path).unwrap();
        let map = new_job_map();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let gate = new_gate();
        let queue = queue_with(blocking_runner(started_tx, gate.clone()));
        queue.ensure_worker();

        queue.enqueue(test_job(&map, "job-dup", &["同一本书"], db_path.clone()), None);
        assert_eq!(
            started_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            "job-dup"
        );
        // 同「书名 + 作者」再入队 → 返回已有 job_id。
        let dup_req = vec![DownloadRequest {
            title: "同一本书".to_string(),
            author: "作者".to_string(),
            ..Default::default()
        }];
        assert_eq!(
            queue.find_duplicate_job(&dup_req).as_deref(),
            Some("job-dup"),
            "同书名同作者应去重"
        );
        // 不同作者不串。
        let diff_req = vec![DownloadRequest {
            title: "同一本书".to_string(),
            author: "别的作者".to_string(),
            ..Default::default()
        }];
        assert!(
            queue.find_duplicate_job(&diff_req).is_none(),
            "作者不同不应去重"
        );
        open_gate(&gate);
        wait_until(|| queue.running_id().is_none());
        queue.shutdown();
    }

    #[test]
    fn queue_persists_and_resumes_after_restart() {
        // 入队后重建 AppService（同一临时库），断言任务重新出现且状态 queued。
        let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().expect("创建临时数据目录失败");
        let db = dir.path().to_path_buf();
        let job_id = "resume-job-123".to_string();
        {
            // 第一个服务：模拟「上次运行入队后进程退出」——直接往表里留一行。
            let svc = AppService::new(Some(db.clone())).expect("创建服务失败");
            seed_zlib_for_queue_test(&svc);
            let conn = svc.conn().expect("连接失败");
            conn.execute(
                "INSERT INTO download_queue(job_id, items, auto_shelve, status, created_at) \
                 VALUES(?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    job_id,
                    json!([{"title": "斗破苍穹", "author": "天蚕土豆", "cover": "", "format": "epub"}]).to_string(),
                    1,
                    "want",
                    store::now_secs() as i64,
                ],
            )
            .expect("写表失败");
        }
        // 第二个服务（模拟重启）：续跑同一任务，job_id 沿用。
        let release_gate = new_gate();
        let svc2 = crate::AppService::new_with_runner(
            Some(db),
            blocking_runner(std::sync::mpsc::channel().0, release_gate.clone()),
        )
        .expect("重启服务失败");
        let snap = svc2.dispatch("download.status", &json!({"job_id": job_id}));
        assert_eq!(snap["job_id"], job_id, "{snap}");
        let state = snap["state"].as_str().unwrap_or("");
        assert!(
            state == "queued" || state == "running",
            "重启后任务应重新出现（queued/running），实际 {state}：{snap}"
        );
        assert_eq!(snap["total"], 1, "{snap}");
        // 额度：重启后任务被工作线程接走前，仍留在队列里。
        assert!(
            svc2.download_queue.running_id().as_deref() == Some(job_id.as_str())
                || svc2.download_queue.pending_ids().contains(&job_id),
            "任务应在活动队列里"
        );
        open_gate(&release_gate); // 放行，让任务收尾（不阻塞测试结束）
        drop(svc2);
        drop(guard);
    }

    /// 给队列续跑测试种子一个「已登录」的账号与可用额度（不联网）。
    fn seed_zlib_for_queue_test(svc: &AppService) {
        let conn = svc.conn().expect("连接失败");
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
                "checked_at": "2026-12-29 09:00",
            }),
        )
        .expect("写额度失败");
    }
}

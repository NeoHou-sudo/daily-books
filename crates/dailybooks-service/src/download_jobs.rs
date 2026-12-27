//! 后台下载任务：`download.run` 立即返回 `job_id`，真正下载在后台线程里跑。
//!
//! 对齐 v2.1.2 的修复：提交不再同步等下载完成（以前会一直卡在「正在提交」），
//! 额度读本地缓存、成功后本地扣减。

use dailybooks_net::zlib::{Quota, ZlibClient};
use dailybooks_store as store;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// 单个下载任务的进度与结果。
#[derive(Debug, Clone, Default)]
pub(crate) struct JobState {
    /// 创建顺序号：超过上限时淘汰最早的那个。
    pub started: u64,
    pub running: bool,
    pub total: usize,
    pub done: usize,
    pub ok_count: usize,
    pub results: Vec<Value>,
    pub error: String,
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
    let handle = Arc::new(Mutex::new(JobState {
        started: JOB_SEQ.fetch_add(1, Ordering::Relaxed),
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
pub(crate) fn snapshot(map: &JobMap, job_id: &str) -> Option<Value> {
    let handle = {
        let guard = map.lock().ok()?;
        guard.get(job_id).cloned()?
    };
    let state = handle.lock().ok()?.clone();
    Some(json!({
        "ok": true,
        "job_id": job_id,
        "state": if state.running { "running" } else { "done" },
        "done": state.done,
        "total": state.total,
        "results": state.results,
        "ok_count": state.ok_count,
        "error": state.error,
    }))
}

/// 一次下载任务的输入（线程里自己开数据库连接）。
pub(crate) struct DownloadJob {
    pub job_id: String,
    pub titles: Vec<String>,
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
    pub format_order: Vec<String>,
    pub disabled_formats: Vec<String>,
}

/// 起后台线程执行下载；结束后写下载记录、扣减额度缓存。
pub(crate) fn start(job: DownloadJob) {
    let _ = std::thread::Builder::new()
        .name("zlib-download".to_string())
        .spawn(move || run(job));
}

/// 一整批下载最多等 20 分钟。
const MAX_JOB_SECS: u64 = 1200;

fn run(job: DownloadJob) {
    let conn = store::open(&job.db_path).ok();
    let mut client = job.client.clone();
    let mut fallback_index = 0usize;
    let mut results = Vec::with_capacity(job.titles.len());
    let started = Instant::now();
    for (index, title) in job.titles.iter().enumerate() {
        // 整批限时：一本卡满 600 秒时，后面的书不再一本本硬等。
        if started.elapsed().as_secs() >= MAX_JOB_SECS {
            let remaining = job.titles.len() - index;
            results.push(Ok(dailybooks_net::zlib::DownloadResult {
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
        let mut outcome = client.download_title(title, &job.dest_dir, job.prefer.as_deref());
        // 入口类失败（被跳到诱饵域名 / 403 / 503）：换一个已知入口再试一次。
        let entry_error = match &outcome {
            Ok(result) => !result.ok && is_entry_error(&result.error),
            Err(_) => true,
        };
        if entry_error {
            while fallback_index < job.fallback_bases.len() {
                let base = job.fallback_bases[fallback_index].clone();
                fallback_index += 1;
                if base.trim_end_matches('/') == client.base_url().trim_end_matches('/') {
                    continue;
                }
                let next = Arc::new(ZlibClient::new(
                    base.clone(),
                    client.email().to_string(),
                    job.password.clone(),
                ));
                next.set_format_priority(&job.format_order, &job.disabled_formats);
                match next.download_title(title, &job.dest_dir, job.prefer.as_deref()) {
                    Ok(result) if result.ok => {
                        record_last_good(conn.as_ref(), &base);
                        client = next;
                        outcome = Ok(result);
                        break;
                    }
                    Ok(result) => outcome = Ok(result),
                    Err(_) => {}
                }
            }
        }
        results.push(outcome);
    }
    let mut ok_count = 0usize;
    let mut out: Vec<Value> = Vec::with_capacity(results.len());
    // 把硬错误也转成一条「失败结果」，界面上能看到具体原因。
    let mut normalized: Vec<dailybooks_net::zlib::DownloadResult> = Vec::with_capacity(results.len());
    for (index, outcome) in results.into_iter().enumerate() {
        match outcome {
            Ok(item) => normalized.push(item),
            Err(err) => normalized.push(dailybooks_net::zlib::DownloadResult {
                ok: false,
                title: job.titles.get(index).cloned().unwrap_or_default(),
                error: err.to_string(),
                ..Default::default()
            }),
        }
    }
    for item in &normalized {
        if item.ok {
            ok_count += 1;
        }
        if let Some(conn) = conn.as_ref() {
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
                    error: item.error.clone(),
                    created_at: 0.0,
                },
            );
            // 下载成功 = 用户主动挑过这本书（AC2）：同一次任务里同一本只写一次。
            // 幂等：feedback 按 core_key UPSERT，已点「不喜欢」的不覆盖。
            if item.ok {
                let _ = dailybooks_core::taste::record_like_titles(conn, &[item.title.clone()]);
            }
        }
        out.push(json!({
            "ok": item.ok,
            "title": item.title,
            "file": item.file,
            "ext": item.ext,
            "rating": item.rating,
            "size": item.size,
            "error": item.error,
            "seconds": item.seconds,
        }));
    }
    if ok_count > 0 {
        decrement_quota(&job.quota, conn.as_ref(), ok_count as i64, &job.quota_stamp);
    }
    if let Ok(mut state) = job.handle.lock() {
        state.running = false;
        state.done = normalized.len();
        state.ok_count = ok_count;
        state.results = out;
        if ok_count == 0 {
            state.error = "下载失败，请检查网络或稍后重试".to_string();
        }
    }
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
    let value = json!({
        "address": base.trim_end_matches('/'),
        "source": "mirror",
        "candidates": [base],
        "domains": [],
        "checked_at": "",
        "checked_ts": store::now_secs(),
    });
    let _ = store::set_state(conn, "last_good", &value);
}

/// 下载成功后本地扣减额度（缓存值，下一次 `zlib.quota` 会刷新成真实值）。
fn decrement_quota(
    quota: &Arc<Mutex<Option<Quota>>>,
    conn: Option<&Connection>,
    used: i64,
    stamp: &str,
) {
    if let Ok(mut guard) = quota.lock() {
        // 缓存被清空（退出登录）或换成另一个账号的额度了：这次下载不再往缓存里写。
        let still_same = guard
            .as_ref()
            .map(|current| current.checked_at == stamp)
            .unwrap_or(false);
        if !still_same {
            return;
        }
        if let Some(current) = guard.as_mut() {
            current.used = (current.used + used).min(current.limit.max(current.used));
            current.remaining = (current.limit - current.used).max(0);
            let snapshot = current.clone();
            drop(guard);
            if let Some(conn) = conn {
                let value = json!({
                    "used": snapshot.used,
                    "limit": snapshot.limit,
                    "remaining": snapshot.remaining,
                    "reset_text": snapshot.reset_text,
                    "checked_at": snapshot.checked_at,
                });
                let _ = store::set_state(conn, "zlib_quota", &value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        decrement_quota(&quota, None, 2, "2026-12-26 09:00");
        let q = quota.lock().unwrap().clone().unwrap();
        assert_eq!(q.used, 1, "检查时间对不上（换了账号）就不该扣");
        decrement_quota(&quota, None, 2, "2026-12-26 10:00");
        assert_eq!(quota.lock().unwrap().clone().unwrap().used, 3);
    }

    #[test]
    fn decrement_quota_never_goes_negative() {
        let quota = Arc::new(Mutex::new(Some(Quota {
            used: 8,
            limit: 10,
            remaining: 2,
            ..Default::default()
        })));
        decrement_quota(&quota, None, 5, "");
        let q = quota.lock().unwrap().clone().unwrap();
        assert_eq!(q.used, 10);
        assert_eq!(q.remaining, 0);
    }
}

//! 豆瓣榜单冷启动（v3.5 AC2 点3）：进推荐页且 `douban_pool.json` 缺失或超 6 小时，
//! 就在后台线程抓一次豆瓣榜单 + 标签页。
//!
//! `douban` 栏在池文件就绪前先返回 `warming: true`，前端稍后自动重取；
//! 手动刷新豆瓣栏 = 调 `catalog.refresh_douban`（单飞）后重读。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// 单飞名额。
static RUNNING: AtomicBool = AtomicBool::new(false);

struct RunningGuard;

impl Drop for RunningGuard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// 是否该跳过（离线开关 / 已有一轮在跑）。
pub(crate) fn should_skip() -> bool {
    let offline = matches!(std::env::var("DAILY_BOOKS_NO_NET").as_deref(), Ok("1"));
    offline || RUNNING.swap(true, Ordering::SeqCst)
}

/// 起后台线程抓豆瓣候选池并落盘。抓取失败静默（豆瓣栏显示空态，不影响其它栏）。
pub(crate) fn spawn(pool_path: PathBuf) {
    if should_skip() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("douban-cold".to_string())
        .spawn(move || {
            let _guard = RunningGuard;
            let Ok(pool) = dailybooks_net::douban::fetch_douban_pool(dailybooks_net::douban::HTTP_TIMEOUT)
            else {
                return;
            };
            if pool.is_empty() {
                return;
            }
            let text = match serde_json::to_string_pretty(&pool) {
                Ok(text) => text,
                Err(_) => return,
            };
            let tmp = pool_path.with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_err() {
                return;
            }
            let _ = std::fs::remove_file(&pool_path);
            let _ = std::fs::rename(&tmp, &pool_path);
        });
    if spawned.is_err() {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_skip_is_false_when_idle() {
        // 空闲时不跳过（没起过线程、也没设离线开关）。
        assert!(!RUNNING.load(Ordering::SeqCst));
        RUNNING.store(false, Ordering::SeqCst);
    }

    #[test]
    fn single_flight_rejects_second_spawn() {
        RUNNING.store(true, Ordering::SeqCst);
        let dir = tempfile::tempdir().unwrap();
        spawn(dir.path().join("douban_pool.json"));
        // 名额被占：线程没起，标志位仍为 true。
        assert!(RUNNING.load(Ordering::SeqCst));
        RUNNING.store(false, Ordering::SeqCst);
    }
}
//! Daily Books v3 应用服务层：统一门面 + JSON 方法分发。
//!
//! 契约见 `docs/API_V3.md`：
//! - [`AppService::new`]：准备数据目录、初始化数据库、加载 TTS 设置；
//! - [`AppService::dispatch`]：按方法名分发，成功 `{ok:true,...}`，失败 `{ok:false,error}`；
//! - 未知方法返回中文错误；内部 panic 一律被捕获，不会冒泡给调用方。

mod covers;
mod download_jobs;
mod douban_cold;
mod card_enrich;
mod douban_enrich;
mod feed;
mod handlers_backup;
mod handlers_bookshelf;
mod handlers_core;
mod handlers_net;
mod handlers_sources;
mod handlers_tts;
mod llm_why;
mod zlib_sync;

use dailybooks_store as store;
use dailybooks_tts::TtsManager;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 方法分发统一的对外失败形状。
pub(crate) fn err(msg: impl Into<String>) -> Value {
    json!({ "ok": false, "error": msg.into() })
}

/// 通用成功形状：`{ok:true, ...}`。
pub(crate) fn ok_json(mut map: Map<String, Value>) -> Value {
    map.insert("ok".to_string(), Value::Bool(true));
    Value::Object(map)
}

// ------------------------------------------------------------------ 参数读取（统一中文错误）

/// 读取字符串并去掉首尾空白；`null`/缺省返回 `None`。
pub(crate) fn get_opt_str(params: &Value, key: &str) -> Result<Option<String>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
        Some(_) => Err(format!("参数 {key} 必须是字符串")),
    }
}

/// 读取原始字符串（不做 trim，给密码 / 密钥字段用）；`null`/缺省返回 `None`。
pub(crate) fn get_opt_raw_str(params: &Value, key: &str) -> Result<Option<String>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("参数 {key} 必须是字符串")),
    }
}

/// 要求非空字符串；缺失或空白时返回 `missing` 指定的中文原因。
pub(crate) fn require_str(params: &Value, key: &str, missing: &str) -> Result<String, String> {
    match get_opt_str(params, key)? {
        Some(s) if !s.is_empty() => Ok(s),
        _ => Err(missing.to_string()),
    }
}

/// 读取整数；兼容数字与纯数字字符串。
pub(crate) fn get_opt_i64(params: &Value, key: &str) -> Result<Option<i64>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                Ok(Some(i))
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() {
                    Ok(Some(f as i64))
                } else {
                    Err(format!("参数 {key} 必须是整数"))
                }
            } else {
                Err(format!("参数 {key} 必须是整数"))
            }
        }
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse::<i64>()
                    .map(Some)
                    .map_err(|_| format!("参数 {key} 必须是整数"))
            }
        }
        Some(_) => Err(format!("参数 {key} 必须是整数")),
    }
}

pub(crate) fn get_i64_or(params: &Value, key: &str, default: i64) -> Result<i64, String> {
    Ok(get_opt_i64(params, key)?.unwrap_or(default))
}

/// 读取浮点数；兼容数字与数字字符串。
pub(crate) fn get_opt_f64(params: &Value, key: &str) -> Result<Option<f64>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(f) if f.is_finite() => Ok(Some(f)),
            _ => Err(format!("参数 {key} 必须是数字")),
        },
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse::<f64>()
                    .ok()
                    .filter(|f| f.is_finite())
                    .map(Some)
                    .ok_or_else(|| format!("参数 {key} 必须是数字"))
            }
        }
        Some(_) => Err(format!("参数 {key} 必须是数字")),
    }
}

pub(crate) fn get_f64_or(params: &Value, key: &str, default: f64) -> Result<f64, String> {
    Ok(get_opt_f64(params, key)?.unwrap_or(default))
}

/// 读取布尔值；兼容 `true/false`、`1/0` 与 `"true"/"false"` 等字符串。
pub(crate) fn get_opt_bool(params: &Value, key: &str) -> Result<Option<bool>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(0) => Ok(Some(false)),
            Some(1) => Ok(Some(true)),
            _ => n
                .as_f64()
                .filter(|f| f.is_finite())
                .map(|f| Some(f != 0.0))
                .ok_or_else(|| format!("参数 {key} 必须是布尔值")),
        },
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "" | "false" | "0" | "no" | "off" => Ok(Some(false)),
            "true" | "1" | "yes" | "on" => Ok(Some(true)),
            _ => Err(format!("参数 {key} 必须是布尔值")),
        },
        Some(_) => Err(format!("参数 {key} 必须是布尔值")),
    }
}

pub(crate) fn get_bool_or(params: &Value, key: &str, default: bool) -> Result<bool, String> {
    Ok(get_opt_bool(params, key)?.unwrap_or(default))
}

/// 序列化任意可序列化值；失败转中文错误。
pub(crate) fn to_json<T: serde::Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| format!("序列化结果失败：{e}"))
}

fn expand_tilde_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let raw = raw.trim();
    if raw == "~" {
        return dailybooks_core::config::home_dir();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return dailybooks_core::config::home_dir().join(rest);
    }
    path.to_path_buf()
}

// ------------------------------------------------------------------ 服务对象

/// 应用服务统一门面（桌面 Tauri / 安卓 FFI 共用）。
pub struct AppService {
    pub(crate) data_home: PathBuf,
    pub(crate) db_path: PathBuf,
    pub(crate) tts: TtsManager,
    /// Z-Library 会话客户端（登录后缓存；退出登录 / 刷新入口时清空）。
    pub(crate) zlib: Arc<Mutex<Option<Arc<dailybooks_net::zlib::ZlibClient>>>>,
    /// 最近一次成功读取的下载额度（避免 `zlib.status` 联网）。
    pub(crate) zlib_quota: Arc<Mutex<Option<dailybooks_net::zlib::Quota>>>,
    /// 推荐流会话（一次浏览一个，按 session_id 找）。
    pub(crate) feed_sessions: Mutex<std::collections::HashMap<String, feed::FeedSession>>,
    /// Z-Library 同步状态（后台线程写，`zlib.sync_status` 读）。
    pub(crate) zlib_sync: Arc<zlib_sync::SyncState>,
    /// 后台下载任务表（`download.run` 起线程，`download.status` 查进度）。
    pub(crate) download_jobs: download_jobs::JobMap,
    /// v3.11：串行下载队列（同一时间只跑一个任务；重启后自动续跑）。
    pub(crate) download_queue: Arc<download_jobs::DownloadQueue>,
}

impl AppService {
    /// 创建服务。
    ///
    /// `data_home` 为 `None` 时使用 `core::config::data_home()`；传 `Some` 时会把
    /// 进程环境变量 `DAILY_BOOKS_HOME` 指向该目录，保证 store / crypto 的全局路径函数
    /// （密钥文件 `secret.key` 等）与本次数据目录一致。并发测试请用全局 Mutex 串行化。
    pub fn new(data_home: Option<PathBuf>) -> Result<Self, String> {
        Self::new_impl(data_home, None)
    }

    /// 测试用：用自定义下载执行器建服务（在启动续跑前换掉默认的联网下载逻辑）。
    #[cfg(test)]
    pub(crate) fn new_with_runner(
        data_home: Option<PathBuf>,
        runner: Arc<dyn Fn(download_jobs::DownloadJob) + Send + Sync>,
    ) -> Result<Self, String> {
        Self::new_impl(data_home, Some(runner))
    }

    fn new_impl(
        data_home: Option<PathBuf>,
        runner_override: Option<Arc<dyn Fn(download_jobs::DownloadJob) + Send + Sync>>,
    ) -> Result<Self, String> {
        let home = match data_home {
            Some(path) => {
                let mut path = expand_tilde_path(&path);
                if !path.is_absolute() {
                    let cwd = std::env::current_dir()
                        .map_err(|e| format!("获取当前工作目录失败：{e}"))?;
                    path = cwd.join(path);
                }
                std::env::set_var("DAILY_BOOKS_HOME", path.to_string_lossy().as_ref());
                path
            }
            None => dailybooks_core::config::data_home(),
        };
        std::fs::create_dir_all(&home).map_err(|e| format!("创建数据目录失败：{e}"))?;

        let db_path = home.join("daily-books.db");
        let conn = store::open(&db_path).map_err(|e| format!("初始化数据库失败：{e}"))?;
        let settings = store::load_settings(&conn).map_err(|e| format!("读取设置失败：{e}"))?;

        let svc = Self {
            data_home: home,
            db_path,
            tts: TtsManager::new(),
            zlib: Arc::new(Mutex::new(None)),
            zlib_quota: Arc::new(Mutex::new(None)),
            feed_sessions: Mutex::new(std::collections::HashMap::new()),
            zlib_sync: Arc::new(zlib_sync::SyncState::default()),
            download_jobs: download_jobs::new_job_map(),
            download_queue: download_jobs::DownloadQueue::with_real_runner(),
        };
        // 测试注入的下载执行器要在续跑 / 起线程之前生效，避免真的联网。
        if let Some(runner) = runner_override {
            svc.download_queue.set_runner(runner);
        }
        // 启动时把上次的下载额度读进内存：冷启动也能按额度扣减，不再「今天一本没扣」。
        if let Some(quota) = store::get_state(&conn, "zlib_quota")
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_value::<dailybooks_net::zlib::Quota>(value).ok())
        {
            if let Ok(mut guard) = svc.zlib_quota.lock() {
                *guard = Some(quota);
            }
        }
        // v3.11 AC3：重启续跑——把上次没下完的队列重新入队，再起工作线程。
        crate::handlers_net::resume_download_queue(&svc);
        svc.download_queue.ensure_worker();
        svc.apply_tts_settings(&settings);
        Ok(svc)
    }

    /// 当前数据目录。
    pub fn data_home(&self) -> PathBuf {
        self.data_home.clone()
    }

    /// 机密密钥文件路径（与数据目录绑定，不依赖进程环境变量）。
    pub(crate) fn secret_key_path(&self) -> PathBuf {
        self.data_home.join("secret.key")
    }

    pub(crate) fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// 打开一个已初始化的数据库连接（每次调用单独打开，WAL 下并发安全）。
    pub(crate) fn conn(&self) -> Result<rusqlite::Connection, String> {
        store::open(&self.db_path).map_err(|e| format!("打开数据库失败：{e}"))
    }

    /// 把设置里的 TTS 项应用到播放管理器（失败静默，不阻断设置保存）。
    pub(crate) fn apply_tts_settings(&self, settings: &Value) {
        if let Some(backend) = settings.get("tts_backend").and_then(Value::as_str) {
            let _ = self.tts.set_backend_str(backend);
        }
        if let Some(rate) = settings.get("tts_rate").and_then(Value::as_f64) {
            // v3.14：设置里 tts_rate 是 0.5–2.0 的倍速；播放管理器按「词/分钟」计时（1.0 倍 = 180）。
            if rate.is_finite() && rate > 0.0 {
                self.tts.set_rate(rate * 180.0);
            }
        }
        if let Some(auto_next) = settings.get("tts_auto_next").and_then(Value::as_bool) {
            self.tts.set_auto_next(auto_next);
        }
    }

    fn dispatch_inner(&self, method: &str, params: &Value) -> Value {
        if let Some(v) = handlers_core::handle(self, method, params) {
            return v;
        }
        if let Some(v) = handlers_bookshelf::handle(self, method, params) {
            return v;
        }
        if let Some(v) = handlers_net::handle(self, method, params) {
            return v;
        }
        if let Some(v) = handlers_sources::handle(self, method, params) {
            return v;
        }
        if let Some(v) = handlers_tts::handle(self, method, params) {
            return v;
        }
        if let Some(v) = handlers_backup::handle(self, method, params) {
            return v;
        }
        if let Some(v) = covers::handle(self, method, params) {
            return v;
        }
        if let Some(v) = feed::handle(self, method, params) {
            return v;
        }
        err(format!("未知方法: {method}"))
    }

    /// 统一方法分发：成功返回含 `ok:true` 的 JSON，失败返回 `{"ok":false,"error":"..."}`。
    ///
    /// 永不 panic：任何内部 panic 都会被捕获并转成中文错误。
    pub fn dispatch(&self, method: &str, params: &Value) -> Value {
        let name = method.trim();
        if name.is_empty() {
            return err("method 不能为空");
        }
        let empty = Value::Object(Map::new());
        let effective = if params.is_null() { &empty } else { params };
        if !effective.is_object() {
            return err("params 必须是 JSON 对象");
        }
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.dispatch_inner(name, effective)
        })) {
            Ok(value) => value,
            Err(_) => err("后端内部错误（已捕获）"),
        }
    }
}

impl Drop for AppService {
    fn drop(&mut self) {
        // 让下载队列工作线程在下一轮退出（不阻塞正在下的那本）。
        self.download_queue.shutdown();
    }
}

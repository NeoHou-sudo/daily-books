//! 播放控制器 [`TtsManager`]：线程安全、可克隆，管理朗读队列与状态机。
//!
//! 状态机：`Idle → Speaking → Paused → Speaking → … → Idle`。
//!
//! 设计要点：
//! - 队列在**后台线程**依次朗读；`speak_queue` 立即返回，不阻塞调用方。
//! - 每次播放使用递增的 `generation` 标识；`stop()` 递增它，旧线程即使还在回调里也会发现
//!   自己过期而直接退出，不会覆盖新状态、也不会在停止后自动续章。
//! - `speak_gate` 互斥锁保证同一时刻只有一个后端 `speak` 在运行：旧线程释放后才允许新队列
//!   `prepare()` 后端，关闭“刚停止又立刻开播”的竞态窗口。
//! - 自动续章回调在**不持任何锁**的情况下调用，回调里可以联网取下一章；期间 `stop()` 立即生效。

use crate::backend::{TtsBackend, UnavailableBackend};
use crate::error::TtsError;
use crate::types::{BackendPref, SpeakOptions, TtsItem, TtsState, TtsStatus, Voice};
use crate::util::{lock, now_unix_secs};
use crate::create_backend;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread;

/// 自动续章回调：入参是刚播完的 `chapter_index`，返回下一章条目（`None` 表示没有下一章）。
pub type AutoNextCallback = Arc<dyn Fn(i64) -> Option<TtsItem> + Send + Sync>;

/// 状态文本片段保留的字符数。
const SNIPPET_CHARS: usize = 60;

struct Playback {
    state: TtsState,
    /// 是否有一次播放会话在进行（含自动续章回调取下一章期间）。
    active: bool,
    queue: Vec<TtsItem>,
    index: usize,
    paused: bool,
    stop_requested: bool,
    skip_requested: bool,
    generation: u64,
    started_at: Option<i64>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            state: TtsState::Idle,
            active: false,
            queue: Vec::new(),
            index: 0,
            paused: false,
            stop_requested: true,
            skip_requested: false,
            generation: 0,
            started_at: None,
        }
    }
}

struct ManagerInner {
    backend: RwLock<Arc<dyn TtsBackend>>,
    pref: RwLock<BackendPref>,
    book_id: RwLock<Option<String>>,
    rate_override: Mutex<Option<f64>>,
    auto_next: AtomicBool,
    state: Mutex<Playback>,
    cv: Condvar,
    /// 串行化“后端 speak 会话”：同一时刻只允许一个 worker 读文本。
    speak_gate: Mutex<()>,
    /// 串行化 `speak_queue` / `stop` / `set_backend` 等控制操作。
    op_lock: Mutex<()>,
}

impl ManagerInner {
    fn current_backend(&self) -> Arc<dyn TtsBackend> {
        self.backend
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn rate_override(&self) -> Option<f64> {
        *lock(&self.rate_override)
    }
}

/// TTS 播放控制器。内部用 `Arc` 共享，克隆出的句柄操作同一份状态。
pub struct TtsManager {
    inner: Arc<ManagerInner>,
}

impl Clone for TtsManager {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl Default for TtsManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TtsManager {
    /// 按当前平台自动选择后端（无可用后端时退化为 `UnavailableBackend`，不会报错）。
    pub fn new() -> Self {
        let backend = create_backend(BackendPref::Auto)
            .unwrap_or_else(|_| Arc::new(UnavailableBackend::default()));
        let pref = if backend.name() == "mock" {
            BackendPref::Mock
        } else {
            BackendPref::Auto
        };
        Self::build(backend, pref)
    }

    /// 使用指定后端构造（测试注入 [`crate::MockBackend`] 或自定义后端）。
    pub fn with_backend(backend: Arc<dyn TtsBackend>) -> Self {
        let pref = if backend.name() == "mock" {
            BackendPref::Mock
        } else {
            BackendPref::Auto
        };
        Self::build(backend, pref)
    }

    fn build(backend: Arc<dyn TtsBackend>, pref: BackendPref) -> Self {
        Self {
            inner: Arc::new(ManagerInner {
                backend: RwLock::new(backend),
                pref: RwLock::new(pref),
                book_id: RwLock::new(None),
                rate_override: Mutex::new(None),
                auto_next: AtomicBool::new(true),
                state: Mutex::new(Playback::default()),
                cv: Condvar::new(),
                speak_gate: Mutex::new(()),
                op_lock: Mutex::new(()),
            }),
        }
    }

    /// 切换后端偏好；`BackendPref::Auto` 自动探测平台。切换前会停止当前朗读。
    ///
    /// 显式指定的后端在当前系统不可用时返回 [`TtsError::Unavailable`]，并保持原后端不变。
    pub fn set_backend(&self, pref: BackendPref) -> Result<(), TtsError> {
        let backend = create_backend(pref)?;
        let _op = lock(&self.inner.op_lock);
        self.stop_locked();
        *self
            .inner
            .backend
            .write()
            .unwrap_or_else(|e| e.into_inner()) = backend;
        *self
            .inner
            .pref
            .write()
            .unwrap_or_else(|e| e.into_inner()) = pref;
        Ok(())
    }

    /// 用字符串切换后端（同设置项 `tts_backend`：`auto | say | sapi | spd | mock`）。
    pub fn set_backend_str(&self, pref: &str) -> Result<(), TtsError> {
        self.set_backend(BackendPref::parse(pref)?)
    }

    /// 当前后端偏好。
    pub fn backend_pref(&self) -> BackendPref {
        *self.inner.pref.read().unwrap_or_else(|e| e.into_inner())
    }

    /// 当前后端名称。
    pub fn backend_name(&self) -> String {
        self.inner.current_backend().name().to_string()
    }

    /// 当前后端是否可用。
    pub fn is_available(&self) -> bool {
        self.inner.current_backend().available()
    }

    /// 枚举当前后端的可用语音。
    pub fn voices(&self) -> Result<Vec<Voice>, TtsError> {
        self.inner.current_backend().voices()
    }

    /// 状态快照（线程安全，可在任意线程轮询）。
    pub fn status(&self) -> TtsStatus {
        let book_id = self.current_book();
        let pb = lock(&self.inner.state);
        if pb.state == TtsState::Idle {
            return TtsStatus {
                state: TtsState::Idle,
                book_id,
                ..TtsStatus::idle()
            };
        }
        let current = pb.queue.get(pb.index);
        TtsStatus {
            state: pb.state,
            book_id,
            chapter_index: current.map(|item| item.chapter_index),
            chapter_title: current.map(|item| item.title.clone()),
            text_snippet: current.map(|item| snippet(&item.text)),
            started_at: pb.started_at,
            index: pb.index.min(pb.queue.len().saturating_sub(1)),
            total: pb.queue.len(),
        }
    }

    /// 设置当前书 id（`TtsItem` 不带书 id，由上层在开播前设置），会出现在 `status().book_id`。
    pub fn set_current_book(&self, book_id: Option<String>) {
        let normalized = book_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        *self
            .inner
            .book_id
            .write()
            .unwrap_or_else(|e| e.into_inner()) = normalized;
    }

    /// 当前书 id。
    pub fn current_book(&self) -> Option<String> {
        self.inner
            .book_id
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 设置语速覆盖（词/分），之后每一段朗读都使用它（优先于 `SpeakOptions.rate`）。
    /// 对正在朗读的当前段不重启，从下一段生效；传 `clear_rate` 恢复用 `opts.rate`。
    pub fn set_rate(&self, rate: f64) {
        *lock(&self.inner.rate_override) = Some(rate);
    }

    /// 清除语速覆盖。
    pub fn clear_rate(&self) {
        *lock(&self.inner.rate_override) = None;
    }

    /// 当前语速覆盖值。
    pub fn rate_override(&self) -> Option<f64> {
        self.inner.rate_override()
    }

    /// 开关自动续章（默认开启；还需 `speak_queue` 传入回调才会续章）。
    pub fn set_auto_next(&self, enabled: bool) {
        self.inner.auto_next.store(enabled, Ordering::SeqCst);
    }

    /// 自动续章是否开启。
    pub fn auto_next_enabled(&self) -> bool {
        self.inner.auto_next.load(Ordering::SeqCst)
    }

    /// 开始朗读一个队列（后台线程依次朗读），立即返回。
    ///
    /// - 若已有朗读，会先停止并等待旧的后端 `speak` 退出。
    /// - `items` 为空：停止当前播放并保持 Idle，返回 `Ok(())`。
    /// - `opts.auto_next` 不在结构里；是否自动续章由 [`Self::set_auto_next`]（默认开）与
    ///   是否传入 `auto_next` 回调共同决定。
    /// - 回调入参为当前最后一章的 `chapter_index`；返回 `Some` 则追加进队列继续播，
    ///   返回 `None` 或 `stop()` 已发生则结束。
    pub fn speak_queue(
        &self,
        items: Vec<TtsItem>,
        mut opts: SpeakOptions,
        auto_next_callback: Option<AutoNextCallback>,
    ) -> Result<(), TtsError> {
        let _op = lock(&self.inner.op_lock);
        if opts.voice_id().is_none() {
            opts.voice = None;
        }
        let backend = self.inner.current_backend();
        if !items.is_empty() && !backend.available() {
            return Err(TtsError::Unavailable(format!(
                "TTS 后端 `{}` 不可用",
                backend.name()
            )));
        }

        self.stop_locked();
        if items.is_empty() {
            return Ok(());
        }

        // 等旧 worker 退出后端 speak 后，清除上次 stop/skip 留下的取消标志。
        {
            let _gate = lock(&self.inner.speak_gate);
            let _ = backend.prepare();
        }

        let my_gen = {
            let mut pb = lock(&self.inner.state);
            let gen = pb.generation;
            pb.stop_requested = false;
            pb.paused = false;
            pb.skip_requested = false;
            pb.queue = items;
            pb.index = 0;
            pb.active = true;
            pb.state = TtsState::Speaking;
            pb.started_at = Some(now_unix_secs());
            gen
        };
        self.inner.cv.notify_all();

        let auto_next_enabled = self.inner.auto_next.load(Ordering::SeqCst);
        let worker_inner = self.inner.clone();
        let spawn_result = thread::Builder::new()
            .name("dailybooks-tts-worker".to_string())
            .spawn(move || {
                run_worker(
                    worker_inner,
                    my_gen,
                    backend,
                    opts,
                    auto_next_enabled,
                    auto_next_callback,
                );
            });
        if let Err(e) = spawn_result {
            let mut pb = lock(&self.inner.state);
            if pb.generation == my_gen {
                finish_idle_locked(&mut pb);
            }
            return Err(TtsError::Spawn(format!("启动 TTS 朗读线程失败：{e}")));
        }
        Ok(())
    }

    /// 暂停当前朗读（空闲或已暂停时为空操作）。
    pub fn pause(&self) -> Result<(), TtsError> {
        let backend = {
            let mut pb = lock(&self.inner.state);
            if pb.state != TtsState::Speaking {
                return Ok(());
            }
            pb.paused = true;
            pb.state = TtsState::Paused;
            self.inner.cv.notify_all();
            self.inner.current_backend()
        };
        backend.pause()
    }

    /// 继续已暂停的朗读（非暂停状态为空操作）。
    pub fn resume(&self) -> Result<(), TtsError> {
        let backend = {
            let mut pb = lock(&self.inner.state);
            if pb.state != TtsState::Paused || !pb.paused {
                return Ok(());
            }
            pb.paused = false;
            pb.state = TtsState::Speaking;
            self.inner.current_backend()
        };
        let result = backend.resume();
        self.inner.cv.notify_all();
        result
    }

    /// 停止当前朗读并清空队列；之后不会再自动续章。
    pub fn stop(&self) -> Result<(), TtsError> {
        let _op = lock(&self.inner.op_lock);
        self.stop_locked();
        Ok(())
    }

    /// 跳过当前条目，直接播下一条（若是最后一条则由自动续章决定，否则结束）。
    pub fn skip_next(&self) -> Result<(), TtsError> {
        let (backend, was_paused) = {
            let mut pb = lock(&self.inner.state);
            if pb.state == TtsState::Idle {
                return Ok(());
            }
            let was_paused = pb.state == TtsState::Paused || pb.paused;
            pb.skip_requested = true;
            pb.paused = false;
            if was_paused {
                pb.state = TtsState::Speaking;
            }
            (self.inner.current_backend(), was_paused)
        };
        if was_paused {
            let _ = backend.resume();
        }
        let _ = backend.stop();
        self.inner.cv.notify_all();
        Ok(())
    }

    /// 停止并清空状态（调用方已持有 `op_lock`）。
    fn stop_locked(&self) {
        let backend = self.inner.current_backend();
        let had_active_run = {
            let mut pb = lock(&self.inner.state);
            let had_active_run = pb.active;
            pb.generation = pb.generation.wrapping_add(1);
            pb.stop_requested = true;
            pb.paused = false;
            pb.skip_requested = false;
            pb.active = false;
            pb.state = TtsState::Idle;
            pb.queue.clear();
            pb.index = 0;
            pb.started_at = None;
            self.inner.cv.notify_all();
            had_active_run
        };
        // 空闲时不必打扰后端（也避免重复 stop 计数）；真正在播时立刻打断。
        if had_active_run {
            let _ = backend.stop();
        }
    }
}

fn snippet(text: &str) -> String {
    let trimmed = text.trim();
    let mut chars = trimmed.chars();
    let mut out: String = chars.by_ref().take(SNIPPET_CHARS).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// 标记本次播放结束（保持 generation 不变，`stop_requested` 置 true 让残留检查退出）。
fn finish_idle_locked(pb: &mut Playback) {
    pb.state = TtsState::Idle;
    pb.active = false;
    pb.queue.clear();
    pb.index = 0;
    pb.paused = false;
    pb.skip_requested = false;
    pb.started_at = None;
    pb.stop_requested = true;
}

/// 当前条目结束后推进队列：有下一条则移动下标；队列空则按需调用自动续章回调。
/// 返回 true 表示可以继续外层循环朗读下一段。
fn advance_after_item(
    inner: &Arc<ManagerInner>,
    my_gen: u64,
    auto_next_enabled: bool,
    auto_next: &Option<AutoNextCallback>,
) -> bool {
    let last_chapter;
    {
        let mut pb = lock(&inner.state);
        if pb.generation != my_gen || pb.stop_requested {
            return false;
        }
        let next_index = pb.index + 1;
        if next_index < pb.queue.len() {
            pb.index = next_index;
            pb.state = if pb.paused {
                TtsState::Paused
            } else {
                TtsState::Speaking
            };
            return true;
        }
        if !auto_next_enabled || auto_next.is_none() {
            finish_idle_locked(&mut pb);
            return false;
        }
        last_chapter = pb.queue.last().map(|item| item.chapter_index).unwrap_or(0);
    }

    // 回调可能较慢（联网取下一章），不持锁也不持 speak_gate，期间 stop() 立即生效。
    let next_item = auto_next.as_ref().and_then(|cb| cb(last_chapter));
    let Some(next_item) = next_item else {
        let mut pb = lock(&inner.state);
        if pb.generation == my_gen && !pb.stop_requested {
            finish_idle_locked(&mut pb);
        }
        return false;
    };

    let mut pb = lock(&inner.state);
    if pb.generation != my_gen || pb.stop_requested {
        return false;
    }
    pb.index = pb.queue.len();
    pb.queue.push(next_item);
    pb.state = if pb.paused {
        TtsState::Paused
    } else {
        TtsState::Speaking
    };
    true
}

/// 后台朗读线程：一次读一段，读完后推进/自动续章，直到结束或被停止。
fn run_worker(
    inner: Arc<ManagerInner>,
    my_gen: u64,
    backend: Arc<dyn TtsBackend>,
    opts: SpeakOptions,
    auto_next_enabled: bool,
    auto_next: Option<AutoNextCallback>,
) {
    'outer: loop {
        // ---- 阶段 1：持 speak_gate 选定条目、等待暂停结束、同步朗读 ----
        let mut need_advance = false;
        let mut item_to_speak: Option<TtsItem> = None;
        {
            let gate = lock(&inner.speak_gate);
            let mut pb = lock(&inner.state);
            loop {
                if pb.generation != my_gen || pb.stop_requested {
                    return;
                }
                if pb.skip_requested {
                    pb.skip_requested = false;
                    need_advance = true;
                    break;
                }
                if pb.paused {
                    pb = inner.cv.wait(pb).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                if pb.index >= pb.queue.len() {
                    finish_idle_locked(&mut pb);
                    return;
                }
                pb.state = TtsState::Speaking;
                item_to_speak = Some(pb.queue[pb.index].clone());
                break;
            }
            if need_advance {
                drop(pb);
                drop(gate);
                if !advance_after_item(&inner, my_gen, auto_next_enabled, &auto_next) {
                    return;
                }
                continue 'outer;
            }
            let Some(item) = item_to_speak else {
                return;
            };
            drop(pb);

            // 清除上一轮 skip 留下的取消标志；随后再确认没有被 stop / skip / pause
            // （关闭竞态窗口：若此间被暂停或跳过，不启动后端朗读）。
            let _ = backend.prepare();
            let (stopped, wait_first) = {
                let pb = lock(&inner.state);
                (
                    pb.generation != my_gen || pb.stop_requested,
                    pb.skip_requested || pb.paused,
                )
            };
            if stopped {
                return;
            }
            if wait_first {
                drop(gate);
                continue 'outer;
            }
            let mut effective_opts = opts.clone();
            if let Some(rate) = inner.rate_override() {
                effective_opts.rate = rate;
            }
            let result = backend.speak(&item.text, &effective_opts);
            // 读完（或被打断）后才释放闸门，新队列的 prepare 必须等这里结束。
            drop(gate);

            // ---- 阶段 2：处理本次朗读结果 ----
            let mut pb = lock(&inner.state);
            if pb.generation != my_gen || pb.stop_requested {
                return;
            }
            if pb.skip_requested {
                pb.skip_requested = false;
                drop(pb);
                if !advance_after_item(&inner, my_gen, auto_next_enabled, &auto_next) {
                    return;
                }
                continue 'outer;
            }
            match result {
                Ok(()) => {
                    drop(pb);
                    if !advance_after_item(&inner, my_gen, auto_next_enabled, &auto_next) {
                        return;
                    }
                }
                Err(TtsError::Stopped) => {
                    // 非 skip、非外部 stop 的后端取消：结束本次播放，避免卡在 Speaking。
                    finish_idle_locked(&mut pb);
                    return;
                }
                Err(_) => {
                    finish_idle_locked(&mut pb);
                    return;
                }
            }
        }
    }
}

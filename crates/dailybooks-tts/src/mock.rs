//! 测试用假后端：可配置每段文本的朗读耗时，支持真实的暂停/继续/停止语义。
//!
//! 不发声、不依赖系统组件；记录开始朗读过的文本、完整读完的文本和收到的选项，
//! 供 `TtsManager` 状态机测试断言。

use crate::backend::TtsBackend;
use crate::error::TtsError;
use crate::types::{SpeakOptions, Voice};
use crate::util::lock;
use std::sync::Condvar;
use std::time::{Duration, Instant};

/// 默认朗读每段文本的耗时。
pub const DEFAULT_MOCK_DELAY: Duration = Duration::from_millis(50);

#[derive(Default)]
struct MockInner {
    paused: bool,
    cancelled: bool,
    current: Option<String>,
    spoken: Vec<String>,
    completed: Vec<String>,
    options: Vec<SpeakOptions>,
    pause_count: u32,
    resume_count: u32,
    stop_count: u32,
}

/// 假 TTS 后端。线程安全，可多线程共享。
pub struct MockBackend {
    delay: Duration,
    voices: Vec<Voice>,
    inner: std::sync::Mutex<MockInner>,
    cv: Condvar,
}

impl MockBackend {
    /// 每段文本耗时 `delay`。
    pub fn new(delay: Duration) -> Self {
        Self {
            delay,
            voices: default_voices(),
            inner: std::sync::Mutex::new(MockInner::default()),
            cv: Condvar::new(),
        }
    }

    /// 立即完成（耗时 0）。
    pub fn instant() -> Self {
        Self::new(Duration::ZERO)
    }

    /// 替换语音列表。
    pub fn with_voices(mut self, voices: Vec<Voice>) -> Self {
        self.voices = voices;
        self
    }

    /// 每段文本的模拟耗时。
    pub fn delay(&self) -> Duration {
        self.delay
    }

    /// 已经开始朗读的文本（含被打断的）。
    pub fn spoken(&self) -> Vec<String> {
        lock(&self.inner).spoken.clone()
    }

    /// 完整读完的文本（被打断的不算）。
    pub fn completed(&self) -> Vec<String> {
        lock(&self.inner).completed.clone()
    }

    /// 每次 `speak` 收到的选项副本。
    pub fn received_options(&self) -> Vec<SpeakOptions> {
        lock(&self.inner).options.clone()
    }

    /// 当前正在朗读的文本。
    pub fn current_text(&self) -> Option<String> {
        lock(&self.inner).current.clone()
    }

    /// 是否有正在朗读的文本。
    pub fn is_speaking(&self) -> bool {
        lock(&self.inner).current.is_some()
    }

    /// 当前是否处于暂停中。
    pub fn is_paused(&self) -> bool {
        lock(&self.inner).paused
    }

    /// `pause()` 被调用次数。
    pub fn pause_count(&self) -> u32 {
        lock(&self.inner).pause_count
    }

    /// `resume()` 被调用次数。
    pub fn resume_count(&self) -> u32 {
        lock(&self.inner).resume_count
    }

    /// `stop()` 被调用次数。
    pub fn stop_count(&self) -> u32 {
        lock(&self.inner).stop_count
    }
}

impl Default for MockBackend {
    fn default() -> Self {
        Self::new(DEFAULT_MOCK_DELAY)
    }
}

fn default_voices() -> Vec<Voice> {
    vec![
        Voice::new("mock-zh", "Mock 中文", "zh_CN"),
        Voice::new("mock-en", "Mock English", "en_US"),
    ]
}

impl TtsBackend for MockBackend {
    fn name(&self) -> &str {
        "mock"
    }

    fn available(&self) -> bool {
        true
    }

    fn voices(&self) -> Result<Vec<Voice>, TtsError> {
        Ok(self.voices.clone())
    }

    fn speak(&self, text: &str, opts: &SpeakOptions) -> Result<(), TtsError> {
        let total = self.delay;
        {
            let mut inner = lock(&self.inner);
            if inner.cancelled {
                return Err(TtsError::Stopped);
            }
            inner.spoken.push(text.to_string());
            inner.options.push(opts.clone());
            inner.current = Some(text.to_string());
        }
        if total.is_zero() {
            let mut inner = lock(&self.inner);
            if inner.cancelled {
                inner.current = None;
                return Err(TtsError::Stopped);
            }
            inner.completed.push(text.to_string());
            inner.current = None;
            return Ok(());
        }

        // 累计“非暂停”的播放时间；暂停期间不计时，stop() 立即唤醒。
        let mut played = Duration::ZERO;
        let mut running_since: Option<Instant> = Some(Instant::now());
        loop {
            let mut inner = lock(&self.inner);
            if inner.cancelled {
                inner.current = None;
                return Err(TtsError::Stopped);
            }
            if inner.paused {
                if let Some(since) = running_since.take() {
                    played += since.elapsed();
                }
                let _guard = self
                    .cv
                    .wait(inner)
                    .unwrap_or_else(|e| e.into_inner());
                continue;
            }
            if running_since.is_none() {
                running_since = Some(Instant::now());
            }
            let used = played + running_since.map(|s| s.elapsed()).unwrap_or_default();
            if used >= total {
                inner.completed.push(text.to_string());
                inner.current = None;
                return Ok(());
            }
            let wait = (total - used).min(Duration::from_millis(5));
            let _ = self
                .cv
                .wait_timeout(inner, wait)
                .unwrap_or_else(|e| e.into_inner());
        }
    }

    fn pause(&self) -> Result<(), TtsError> {
        let mut inner = lock(&self.inner);
        inner.pause_count += 1;
        inner.paused = true;
        self.cv.notify_all();
        Ok(())
    }

    fn resume(&self) -> Result<(), TtsError> {
        let mut inner = lock(&self.inner);
        inner.resume_count += 1;
        inner.paused = false;
        self.cv.notify_all();
        Ok(())
    }

    fn stop(&self) -> Result<(), TtsError> {
        let mut inner = lock(&self.inner);
        inner.stop_count += 1;
        inner.cancelled = true;
        inner.paused = false;
        self.cv.notify_all();
        Ok(())
    }

    fn prepare(&self) -> Result<(), TtsError> {
        let mut inner = lock(&self.inner);
        inner.cancelled = false;
        inner.paused = false;
        self.cv.notify_all();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn wait_until<F: FnMut() -> bool>(timeout: Duration, mut cond: F) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if cond() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn metadata_and_voices() {
        let mock = MockBackend::new(Duration::from_millis(10));
        assert_eq!(mock.name(), "mock");
        assert!(mock.available());
        assert_eq!(mock.delay(), Duration::from_millis(10));
        let voices = mock.voices().unwrap();
        assert_eq!(voices.len(), 2);
        assert_eq!(voices[0].lang, "zh_CN");
        assert!(voices.iter().any(|v| v.lang == "en_US"));
    }

    #[test]
    fn stop_before_speak_cancels_and_prepare_resets() {
        let mock = MockBackend::instant();
        mock.stop().unwrap();
        let err = mock.speak("a", &SpeakOptions::default()).unwrap_err();
        assert!(err.is_stopped());
        assert!(mock.spoken().is_empty());

        mock.prepare().unwrap();
        mock.speak("a", &SpeakOptions::default()).unwrap();
        assert_eq!(mock.completed(), vec!["a"]);
    }

    #[test]
    fn pause_freezes_countdown_and_resume_finishes() {
        let mock = Arc::new(MockBackend::new(Duration::from_millis(120)));
        let m2 = mock.clone();
        let handle = std::thread::spawn(move || m2.speak("正文", &SpeakOptions::default()));
        assert!(wait_until(Duration::from_secs(1), || mock.is_speaking()));
        mock.pause().unwrap();
        assert!(mock.is_paused());
        // 暂停时长远超原定 120ms，不应完成。
        std::thread::sleep(Duration::from_millis(90));
        assert_eq!(mock.completed(), Vec::<String>::new());
        mock.resume().unwrap();
        assert!(!mock.is_paused());
        assert!(handle.join().unwrap().is_ok());
        assert_eq!(mock.completed(), vec!["正文"]);
        assert_eq!(mock.pause_count(), 1);
        assert_eq!(mock.resume_count(), 1);
        assert!(!mock.is_speaking());
    }

    #[test]
    fn pause_before_speak_delays_progress_until_resume() {
        let mock = Arc::new(MockBackend::new(Duration::from_millis(60)));
        mock.pause().unwrap();
        let m2 = mock.clone();
        let handle = std::thread::spawn(move || m2.speak("正文", &SpeakOptions::default()));
        assert!(wait_until(Duration::from_secs(1), || mock.spoken().len() == 1));
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(mock.completed(), Vec::<String>::new());
        assert_eq!(mock.current_text().as_deref(), Some("正文"));
        mock.resume().unwrap();
        assert!(handle.join().unwrap().is_ok());
        assert_eq!(mock.completed(), vec!["正文"]);
    }

    #[test]
    fn stop_interrupts_in_flight_speech() {
        let mock = Arc::new(MockBackend::new(Duration::from_millis(500)));
        let m2 = mock.clone();
        let handle = std::thread::spawn(move || m2.speak("正文", &SpeakOptions::default()));
        assert!(wait_until(Duration::from_secs(1), || mock.is_speaking()));
        let t = Instant::now();
        mock.stop().unwrap();
        let res = handle.join().unwrap();
        assert!(matches!(res, Err(TtsError::Stopped)));
        assert!(t.elapsed() < Duration::from_secs(1), "stop 应立即打断");
        assert_eq!(mock.completed(), Vec::<String>::new());
        assert_eq!(mock.spoken(), vec!["正文"]);
        assert!(!mock.is_speaking());
    }
}

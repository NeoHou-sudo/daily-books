//! Daily Books v3 平台原生 TTS。
//!
//! - [`TtsBackend`]：平台后端的统一抽象（`available` / `voices` / 阻塞式 `speak` /
//!   `pause` / `resume` / `stop` / `name`）。
//! - 平台实现：
//!   - macOS：[`SayBackend`]（系统 `say`，底层 AVSpeechSynthesizer；`kill -STOP/-CONT` 暂停继续）
//!   - Windows：[`SapiBackend`]（PowerShell + `System.Speech.Synthesis.SpeechSynthesizer`）
//!   - Linux：[`SpdSayBackend`]（`spd-say`）、[`EspeakBackend`]（`espeak-ng`/`espeak`），
//!     以及自动回退的 [`LinuxBackend`]
//! - [`MockBackend`]：任何平台可用的测试后端，支持可配置延迟与真实的暂停/继续/停止。
//! - [`TtsManager`]：线程安全播放控制器（`Clone`），管理队列、自动续章与
//!   `Idle | Speaking | Paused` 状态机。
//!
//! ```no_run
//! use dailybooks_tts::{SpeakOptions, TtsItem, TtsManager};
//!
//! let manager = TtsManager::new(); // 自动探测平台后端
//! manager.set_current_book(Some("book-42".to_string()));
//! let items = vec![TtsItem::new(1, "第一章", "正文……")];
//! manager
//!     .speak_queue(items, SpeakOptions::default(), None)
//!     .expect("应能开始朗读");
//! let status = manager.status();
//! println!("{} / {} - {:?}", status.index, status.total, status.chapter_title);
//! manager.stop().unwrap();
//! ```

pub mod backend;
pub mod error;
pub mod linux;
pub mod macos;
pub mod manager;
pub mod mock;
pub mod types;
pub mod windows;

mod process;
mod util;

use std::sync::Arc;

pub use backend::{TtsBackend, UnavailableBackend};
pub use error::TtsError;
pub use linux::{EspeakBackend, LinuxBackend, SpdSayBackend};
pub use macos::SayBackend;
pub use manager::{AutoNextCallback, TtsManager};
pub use mock::{MockBackend, DEFAULT_MOCK_DELAY};
pub use types::{
    clamp_rate, default_rate, BackendPref, SpeakOptions, TtsItem, TtsState, TtsStatus, Voice,
    DEFAULT_RATE, MAX_RATE, MIN_RATE,
};
pub use windows::SapiBackend;

/// 按偏好创建后端。
///
/// - [`BackendPref::Auto`]：按当前平台探测（macOS → say，Windows → SAPI，
///   Linux → spd-say 否则 espeak）。都不可用时返回一个 `available() == false` 的
///   [`UnavailableBackend`]，方便上层优雅降级；不会返回 `Err`。
/// - [`BackendPref::Mock`]：任何平台都可用。
/// - 其余显式后端：当前系统不可用时返回 [`TtsError::Unavailable`]。
pub fn create_backend(pref: BackendPref) -> Result<Arc<dyn TtsBackend>, TtsError> {
    match pref {
        BackendPref::Auto => {
            #[cfg(target_os = "macos")]
            {
                let b = SayBackend::new();
                if b.available() {
                    return Ok(Arc::new(b));
                }
            }
            #[cfg(target_os = "windows")]
            {
                let b = SapiBackend::new();
                if b.available() {
                    return Ok(Arc::new(b));
                }
            }
            #[cfg(target_os = "linux")]
            {
                let b = LinuxBackend::auto();
                if b.available() {
                    return Ok(Arc::new(b));
                }
            }
            Ok(Arc::new(UnavailableBackend::new(
                "当前平台没有可用的系统 TTS（macOS 需要 say，Linux 需要 spd-say 或 espeak，\
                 Windows 需要 PowerShell + SAPI）",
            )))
        }
        BackendPref::Mock => Ok(Arc::new(MockBackend::default())),
        BackendPref::Say => {
            let b = SayBackend::new();
            if b.available() {
                Ok(Arc::new(b))
            } else {
                Err(TtsError::Unavailable(
                    "macOS say 不可用（仅 macOS 系统可用）".to_string(),
                ))
            }
        }
        BackendPref::Sapi => {
            let b = SapiBackend::new();
            if b.available() {
                Ok(Arc::new(b))
            } else {
                Err(TtsError::Unavailable(
                    "Windows SAPI 不可用（仅 Windows 且需 PowerShell）".to_string(),
                ))
            }
        }
        BackendPref::SpdSay => {
            let b = SpdSayBackend::new();
            if b.available() {
                Ok(Arc::new(b))
            } else {
                Err(TtsError::Unavailable(
                    "spd-say 不可用（仅 Linux，需安装 speech-dispatcher）".to_string(),
                ))
            }
        }
        BackendPref::Espeak => {
            let b = EspeakBackend::detect();
            if b.available() {
                Ok(Arc::new(b))
            } else {
                Err(TtsError::Unavailable(
                    "espeak-ng / espeak 不可用（仅 Linux，需安装 espeak）".to_string(),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_mock_backend_is_always_available() {
        let backend = create_backend(BackendPref::Mock).unwrap();
        assert_eq!(backend.name(), "mock");
        assert!(backend.available());
        assert!(!backend.voices().unwrap().is_empty());
    }

    #[test]
    fn create_auto_never_errors() {
        let backend = create_backend(BackendPref::Auto).unwrap();
        // 探测不到时必须退化为 UnavailableBackend，而不是 panic/Err。
        if !backend.available() {
            assert_eq!(backend.name(), "unavailable");
            assert!(matches!(
                backend.speak("hi", &SpeakOptions::default()),
                Err(TtsError::Unavailable(_))
            ));
        }
    }

    #[test]
    fn explicit_platform_backend_errors_when_unavailable() {
        let cases = [
            (BackendPref::Say, cfg!(target_os = "macos")),
            (BackendPref::Sapi, cfg!(target_os = "windows")),
            (BackendPref::SpdSay, cfg!(target_os = "linux")),
            (BackendPref::Espeak, cfg!(target_os = "linux")),
        ];
        for (pref, might_exist) in cases {
            match create_backend(pref) {
                Ok(backend) => {
                    assert!(might_exist, "{pref:?} 不应在其它平台可用");
                    assert!(backend.available(), "{pref:?} 返回的后端应可用");
                }
                Err(err) => assert!(
                    err.is_unavailable() || !might_exist,
                    "{pref:?} 意外错误：{err}"
                ),
            }
        }
    }

    #[test]
    fn unavailable_backend_degrades_gracefully() {
        let b = UnavailableBackend::new("没有 TTS");
        assert!(!b.available());
        assert_eq!(b.reason(), "没有 TTS");
        assert!(b.voices().is_err());
        assert!(b.speak("hi", &SpeakOptions::default()).is_err());
        assert!(b.pause().is_ok());
        assert!(b.resume().is_ok());
        assert!(b.stop().is_ok());
    }
}

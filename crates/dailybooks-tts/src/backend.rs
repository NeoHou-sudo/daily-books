//! 平台 TTS 后端统一抽象。

use crate::error::TtsError;
use crate::types::{SpeakOptions, Voice};

/// 平台语音合成后端的统一接口。
///
/// 约定：
/// - `speak` 是**阻塞**调用：一直阻塞到这段文本读完，或被 `stop()` 打断；
///   被打断时返回 [`TtsError::Stopped`]。
/// - `pause`/`resume` 只影响当前正在朗读的文本；后端若无法真正暂停（如 espeak、Windows 同步
///   `Speak`），会尽力而为（当前段落读完，管理器在下一段前保持暂停）。
/// - `stop` 必须能从**任意线程**打断正在阻塞的 `speak`，并取消待开始的朗读。
/// - `prepare` 在开始新的播放会话（或跳过当前条目）前由 [`crate::TtsManager`] 调用，
///   用于清除上一次 `stop` 留下的取消标志；单独使用后端时，每次新一轮 `speak` 前也应调用。
pub trait TtsBackend: Send + Sync {
    /// 后端短名称（`say` / `sapi` / `spd-say` / `espeak` / `mock` …）。
    fn name(&self) -> &str;

    /// 当前平台是否真的可以使用该后端（命令/组件存在）。
    fn available(&self) -> bool;

    /// 枚举可用语音。后端不支持枚举时返回空列表。
    fn voices(&self) -> Result<Vec<Voice>, TtsError>;

    /// 同步朗读一段文本，直到读完或被停止。
    fn speak(&self, text: &str, opts: &SpeakOptions) -> Result<(), TtsError>;

    /// 暂停当前朗读（尽力而为）。
    fn pause(&self) -> Result<(), TtsError>;

    /// 继续当前朗读（尽力而为）。
    fn resume(&self) -> Result<(), TtsError>;

    /// 停止当前朗读并取消未开始的朗读。
    fn stop(&self) -> Result<(), TtsError>;

    /// 清除上一次停止留下的取消标志。默认无状态后端无需实现。
    fn prepare(&self) -> Result<(), TtsError> {
        Ok(())
    }
}

/// 占位后端：当前平台没有任何可用 TTS 时使用，`available()` 为 false，`speak` 返回
/// [`TtsError::Unavailable`]，让上层优雅降级而不是崩溃。
#[derive(Debug, Clone)]
pub struct UnavailableBackend {
    reason: String,
}

impl UnavailableBackend {
    /// 创建一个不可用后端并记录原因。
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    /// 不可用原因。
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

impl Default for UnavailableBackend {
    fn default() -> Self {
        Self::new("当前平台没有可用的系统 TTS")
    }
}

impl TtsBackend for UnavailableBackend {
    fn name(&self) -> &str {
        "unavailable"
    }

    fn available(&self) -> bool {
        false
    }

    fn voices(&self) -> Result<Vec<Voice>, TtsError> {
        Err(TtsError::Unavailable(self.reason.clone()))
    }

    fn speak(&self, _text: &str, _opts: &SpeakOptions) -> Result<(), TtsError> {
        Err(TtsError::Unavailable(self.reason.clone()))
    }

    fn pause(&self) -> Result<(), TtsError> {
        Ok(())
    }

    fn resume(&self) -> Result<(), TtsError> {
        Ok(())
    }

    fn stop(&self) -> Result<(), TtsError> {
        Ok(())
    }
}

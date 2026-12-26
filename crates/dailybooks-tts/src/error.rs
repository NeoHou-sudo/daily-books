//! TTS 错误类型。

use thiserror::Error;

/// TTS 模块统一错误。
#[derive(Debug, Error)]
pub enum TtsError {
    /// 后端在当前平台不存在或依赖的命令/组件缺失。
    #[error("TTS 后端不可用：{0}")]
    Unavailable(String),

    /// 当前朗读被 `stop`/`skip_next` 打断（后端内部的正常取消信号）。
    #[error("朗读已被停止")]
    Stopped,

    /// 启动朗读子进程失败。
    #[error("启动 TTS 进程失败：{0}")]
    Spawn(String),

    /// 后端命令执行失败（非零退出码等）。
    #[error("TTS 后端执行失败：{0}")]
    Backend(String),

    /// 当前平台或后端不支持该操作。
    #[error("当前平台不支持该操作：{0}")]
    Unsupported(String),

    /// 本地文件/IO 错误。
    #[error("IO 错误：{0}")]
    Io(#[from] std::io::Error),
}

impl TtsError {
    /// 是否为“被停止”的正常取消。
    pub fn is_stopped(&self) -> bool {
        matches!(self, TtsError::Stopped)
    }

    /// 是否为后端不可用。
    pub fn is_unavailable(&self) -> bool {
        matches!(self, TtsError::Unavailable(_))
    }
}

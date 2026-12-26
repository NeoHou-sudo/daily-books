//! 内部小工具：互斥锁取锁、时间戳、在 PATH 中查找可执行文件。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// 取互斥锁；锁中毒时也继续使用内部数据（TTS 线程 panic 不应让全模块不可用）。
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 当前 Unix 时间戳（秒）。
pub(crate) fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 在 `PATH` 中查找可执行文件。
pub(crate) fn find_in_path(program: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if let Some(found) = probe_in_dir(&dir, program) {
            return Some(found);
        }
    }
    None
}

fn probe_in_dir(dir: &Path, program: &str) -> Option<PathBuf> {
    let direct = dir.join(program);
    if is_executable(&direct) {
        return Some(direct);
    }
    #[cfg(target_os = "windows")]
    {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        for ext in pathext.split(';').filter(|e| !e.trim().is_empty()) {
            let candidate = dir.join(format!("{program}{ext}"));
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// 判断路径是否存在且可执行。
pub(crate) fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// 截断过长的错误文本，便于放进状态/日志。
pub(crate) fn truncate_text(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_in_path_locates_standard_shell_or_nonexistent() {
        // 在 macOS/Linux 上 sh 一定在 PATH；不强制 Windows 也有。
        if cfg!(unix) {
            let sh = find_in_path("sh").expect("PATH 里应有 sh");
            assert!(sh.is_file());
        }
        assert!(find_in_path("definitely-not-a-real-tts-binary-xyz").is_none());
    }

    #[test]
    fn truncate_text_respects_char_boundaries() {
        assert_eq!(truncate_text("  你好  ", 10), "你好");
        assert_eq!(truncate_text("你好世界", 2), "你好…");
        assert_eq!(truncate_text("abc", 3), "abc");
    }
}

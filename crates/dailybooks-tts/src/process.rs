//! 受管子进程：保存子进程句柄，支持从其他线程 kill 并等待退出。

use crate::error::TtsError;
use crate::util::lock;
use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::time::Duration;

/// 轮询 `try_wait` 的间隔。比直接 `wait()` 多几毫秒延迟，但能随时响应 `stop()`。
const POLL_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Default)]
struct ProcState {
    child: Option<Child>,
    cancelled: bool,
}

/// 一次只运行一个子进程的后端公共实现。
///
/// `start` 与 `stop` 共用同一把锁：`stop` 若发生在 `start` 之前，`start` 会看到取消标志并直接
/// 返回 [`TtsError::Stopped`]；发生在之后则会 `kill` 已保存的子进程，关闭竞态窗口。
#[derive(Default)]
pub(crate) struct ChildProcess {
    state: Mutex<ProcState>,
}

impl ChildProcess {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 启动子进程（同步，仅 spawn，不等待）。启动前若已收到停止请求则返回 `Stopped`。
    pub(crate) fn start(&self, cmd: &mut Command) -> Result<(), TtsError> {
        let mut state = lock(&self.state);
        if state.cancelled {
            return Err(TtsError::Stopped);
        }
        // 若上一次的子进程还没被回收（理论上由 gate 串行化，不应出现），先清掉。
        if let Some(mut stale) = state.child.take() {
            let _ = stale.kill();
            let _ = stale.wait();
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let child = cmd.spawn().map_err(|e| {
            TtsError::Spawn(format!("启动 {:?} 失败：{e}", cmd.get_program()))
        })?;
        state.child = Some(child);
        Ok(())
    }

    /// 阻塞等待子进程退出；若被 `stop()` 取消，kill 并回收子进程后返回 `Stopped`。
    pub(crate) fn wait(&self) -> Result<(), TtsError> {
        loop {
            {
                let mut state = lock(&self.state);
                if state.cancelled {
                    if let Some(mut child) = state.child.take() {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                    return Err(TtsError::Stopped);
                }
                let exited = match state.child.as_mut() {
                    Some(child) => match child.try_wait() {
                        Ok(Some(_)) => true,
                        Ok(None) => false,
                        Err(e) => {
                            state.child = None;
                            return Err(TtsError::Io(e));
                        }
                    },
                    // 没有子进程（被 stop 取走或未启动）：视为已停止
                    None => return Err(TtsError::Stopped),
                };
                if exited {
                    let mut child = state.child.take().expect("exited child exists");
                    let status: ExitStatus = child.wait().map_err(TtsError::Io)?;
                    let stderr = read_stderr(&mut child);
                    drop(state);
                    if status.success() {
                        return Ok(());
                    }
                    let detail = if stderr.is_empty() {
                        format!("退出码 {:?}", status.code())
                    } else {
                        format!("退出码 {:?}：{}", status.code(), stderr)
                    };
                    return Err(TtsError::Backend(detail));
                }
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    /// 从其他线程停止：设置取消标志并 kill 正在运行的子进程（由 `wait` 负责回收）。
    pub(crate) fn stop(&self) {
        let mut state = lock(&self.state);
        state.cancelled = true;
        if let Some(child) = state.child.as_mut() {
            let _ = child.kill();
        }
    }

    /// 清除取消标志；若残留子进程则先杀掉回收。
    pub(crate) fn prepare(&self) {
        let mut state = lock(&self.state);
        state.cancelled = false;
        if let Some(mut child) = state.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// 正在运行的子进程 pid（无法暂停的后端可用于尽力而为）。
    pub(crate) fn pid(&self) -> Option<u32> {
        let state = lock(&self.state);
        state.child.as_ref().map(|c| c.id())
    }
}

fn read_stderr(child: &mut Child) -> String {
    let mut buf = String::new();
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut buf);
    }
    crate::util::truncate_text(&buf, 400)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    #[cfg(unix)]
    fn stop_before_start_cancels_and_prepare_resets() {
        let proc = ChildProcess::new();
        proc.stop();
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("true");
        assert!(matches!(proc.start(&mut cmd), Err(TtsError::Stopped)));

        proc.prepare();
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("exit 0");
        proc.start(&mut cmd).unwrap();
        proc.wait().unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn wait_reports_nonzero_exit_and_stderr() {
        let proc = ChildProcess::new();
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("echo boom >&2; exit 3");
        proc.start(&mut cmd).unwrap();
        match proc.wait() {
            Err(TtsError::Backend(msg)) => {
                assert!(msg.contains("3"), "msg={msg}");
                assert!(msg.contains("boom"), "msg={msg}");
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    #[cfg(unix)]
    fn stop_interrupts_long_running_child_quickly() {
        if !cfg!(unix) {
            return;
        }
        let proc = Arc::new(ChildProcess::new());
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("sleep 5");
        proc.start(&mut cmd).unwrap();
        let p2 = proc.clone();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            p2.stop();
        });
        let started = Instant::now();
        let res = proc.wait();
        stopper.join().unwrap();
        assert!(matches!(res, Err(TtsError::Stopped)));
        assert!(started.elapsed() < Duration::from_secs(3), "停止耗时过长");
    }
}

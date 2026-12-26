//! Linux 原生 TTS：
//!
//! - 优先 `spd-say`（speech-dispatcher）：
//!   - 朗读：`spd-say -l <voice> -r <rate> -w -- <text>`（`-w` 等待读完）；
//!   - 语速：词/分 100..400 线性映射到 `-r -100..100`；
//!   - 暂停/继续：`spd-say -P` / `spd-say -R`；
//!   - 停止：`spd-say -S` 并杀掉 `-w` 等待中的子进程。
//! - 找不到 `spd-say` 时回退 `espeak-ng`，再不行 `espeak`：
//!   - 朗读：`espeak -v <voice> -s <wpm> -a <0..200> -- <text>`；
//!   - 暂停/继续：espeak 无暂停接口，尽力而为（当前段落读完，管理器在下一段前等待）；
//!   - 停止：杀掉子进程。

use crate::backend::TtsBackend;
use crate::error::TtsError;
use crate::process::ChildProcess;
use crate::types::{clamp_rate, SpeakOptions, Voice};
use crate::util::find_in_path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

// ---------------------------------------------------------------------------
// spd-say（speech-dispatcher）
// ---------------------------------------------------------------------------

/// 把语速（词/分）映射到 `spd-say -r` 的 -100..=100。
///
/// 线性映射：100 → -100，250 → 0，400 → 100；非有限值按默认 180 处理。
pub fn map_spd_rate(rate: f64) -> i32 {
    let normalized = clamp_rate(rate);
    let mapped = ((normalized - 250.0) / 150.0 * 100.0).round() as i32;
    mapped.clamp(-100, 100)
}

/// 构造 `spd-say` 参数：`[-l <voice>] -r <rate> -w -- <text>`。
pub fn build_spd_args(text: &str, opts: &SpeakOptions) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(voice) = opts.voice_id() {
        args.push("-l".to_string());
        args.push(voice.to_string());
    }
    args.push("-r".to_string());
    args.push(map_spd_rate(opts.rate).to_string());
    args.push("-w".to_string());
    args.push("--".to_string());
    args.push(text.to_string());
    args
}

/// Linux `spd-say` 后端。
pub struct SpdSayBackend {
    bin: Option<PathBuf>,
    proc: ChildProcess,
    paused: AtomicBool,
}

impl SpdSayBackend {
    /// 探测 `spd-say`。
    pub fn new() -> Self {
        let bin = if cfg!(target_os = "linux") {
            find_in_path("spd-say")
        } else {
            None
        };
        Self {
            bin,
            proc: ChildProcess::new(),
            paused: AtomicBool::new(false),
        }
    }

    fn require_bin(&self) -> Result<&PathBuf, TtsError> {
        if !cfg!(target_os = "linux") {
            return Err(TtsError::Unavailable(
                "spd-say 后端只能在 Linux 上使用".to_string(),
            ));
        }
        self.bin
            .as_ref()
            .ok_or_else(|| TtsError::Unavailable("未找到 spd-say（speech-dispatcher）".to_string()))
    }

    fn run_control(&self, flag: &str) -> Result<(), TtsError> {
        let bin = self.require_bin()?;
        // 控制命令的退出码可能表示“当前没在说话”，这里只保证能把命令发出去。
        Command::new(bin)
            .arg(flag)
            .output()
            .map_err(|e| TtsError::Spawn(format!("执行 spd-say {flag} 失败：{e}")))?;
        Ok(())
    }
}

impl Default for SpdSayBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl TtsBackend for SpdSayBackend {
    fn name(&self) -> &str {
        "spd-say"
    }

    fn available(&self) -> bool {
        cfg!(target_os = "linux") && self.bin.is_some()
    }

    fn voices(&self) -> Result<Vec<Voice>, TtsError> {
        self.require_bin()?;
        // spd-say 没有稳定的语音枚举接口，返回空列表由前端用语言代码指定。
        Ok(Vec::new())
    }

    fn speak(&self, text: &str, opts: &SpeakOptions) -> Result<(), TtsError> {
        let bin = self.require_bin()?;
        if text.trim().is_empty() {
            return Ok(());
        }
        let mut cmd = Command::new(bin);
        cmd.args(build_spd_args(text, opts));
        self.proc.start(&mut cmd)?;
        // 若在子进程启动前就收到了 pause，补发一次 -P（与 pause() 互相兜底）。
        if self.paused.load(Ordering::SeqCst) {
            let _ = self.run_control("-P");
        }
        let result = self.proc.wait();
        self.paused.store(false, Ordering::SeqCst);
        result
    }

    fn pause(&self) -> Result<(), TtsError> {
        self.paused.store(true, Ordering::SeqCst);
        if self.proc.pid().is_some() {
            self.run_control("-P")?;
        }
        Ok(())
    }

    fn resume(&self) -> Result<(), TtsError> {
        self.paused.store(false, Ordering::SeqCst);
        if self.proc.pid().is_some() {
            self.run_control("-R")?;
        }
        Ok(())
    }

    fn stop(&self) -> Result<(), TtsError> {
        self.paused.store(false, Ordering::SeqCst);
        // 先杀等待中的子进程，再通知 speech-dispatcher 停止当前朗读。
        self.proc.stop();
        if self.bin.is_some() && cfg!(target_os = "linux") {
            let _ = self.run_control("-S");
        }
        Ok(())
    }

    fn prepare(&self) -> Result<(), TtsError> {
        self.paused.store(false, Ordering::SeqCst);
        self.proc.prepare();
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// espeak-ng / espeak
// ---------------------------------------------------------------------------

/// 把 0.0~1.0 音量映射到 espeak 的 `-a`（0..=200）；`None` 或非有限值不传 `-a`。
pub fn map_espeak_volume(volume: Option<f64>) -> Option<u32> {
    match volume {
        Some(v) if v.is_finite() => Some((v.clamp(0.0, 1.0) * 200.0).round() as u32),
        _ => None,
    }
}

/// 把语速规范化到 espeak `-s`（100..=400 词/分）。
pub fn normalize_espeak_rate(rate: f64) -> u32 {
    clamp_rate(rate).round() as u32
}

/// 构造 espeak 参数：`[-v <voice>] -s <wpm> [-a <0..200>] -- <text>`。
pub fn build_espeak_args(text: &str, opts: &SpeakOptions) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(voice) = opts.voice_id() {
        args.push("-v".to_string());
        args.push(voice.to_string());
    }
    args.push("-s".to_string());
    args.push(normalize_espeak_rate(opts.rate).to_string());
    if let Some(volume) = map_espeak_volume(opts.volume) {
        args.push("-a".to_string());
        args.push(volume.to_string());
    }
    args.push("--".to_string());
    args.push(text.to_string());
    args
}

/// Linux `espeak-ng` / `espeak` 后端。
pub struct EspeakBackend {
    bin: Option<PathBuf>,
    proc: ChildProcess,
}

impl EspeakBackend {
    /// 探测 `espeak-ng`，否则退回 `espeak`。
    pub fn detect() -> Self {
        let bin = if cfg!(target_os = "linux") {
            find_in_path("espeak-ng").or_else(|| find_in_path("espeak"))
        } else {
            None
        };
        Self {
            bin,
            proc: ChildProcess::new(),
        }
    }

    /// 用指定可执行文件路径构造（测试/自定义安装路径）。
    pub fn with_bin(path: impl Into<PathBuf>) -> Self {
        Self {
            bin: Some(path.into()),
            proc: ChildProcess::new(),
        }
    }

    fn require_bin(&self) -> Result<&PathBuf, TtsError> {
        if !cfg!(target_os = "linux") {
            return Err(TtsError::Unavailable(
                "espeak 后端只能在 Linux 上使用".to_string(),
            ));
        }
        self.bin
            .as_ref()
            .ok_or_else(|| TtsError::Unavailable("未找到 espeak-ng / espeak".to_string()))
    }
}

impl Default for EspeakBackend {
    fn default() -> Self {
        Self::detect()
    }
}

impl TtsBackend for EspeakBackend {
    fn name(&self) -> &str {
        match self.bin.as_ref().and_then(|p| p.file_name()) {
            Some(name) if name.to_string_lossy().contains("espeak-ng") => "espeak-ng",
            _ => "espeak",
        }
    }

    fn available(&self) -> bool {
        cfg!(target_os = "linux") && self.bin.is_some()
    }

    fn voices(&self) -> Result<Vec<Voice>, TtsError> {
        self.require_bin()?;
        // 不解析 `--voices` 的表格输出（列宽/本地化不稳定）；返回空列表。
        Ok(Vec::new())
    }

    fn speak(&self, text: &str, opts: &SpeakOptions) -> Result<(), TtsError> {
        let bin = self.require_bin()?;
        if text.trim().is_empty() {
            return Ok(());
        }
        let mut cmd = Command::new(bin);
        cmd.args(build_espeak_args(text, opts));
        self.proc.start(&mut cmd)?;
        self.proc.wait()
    }

    fn pause(&self) -> Result<(), TtsError> {
        self.require_bin()?;
        // 尽力而为：espeak 命令行没有暂停/继续接口，当前段落会继续读完；
        // 管理器把状态记为 Paused 并在下一段（含自动续章）前等待 resume。
        Ok(())
    }

    fn resume(&self) -> Result<(), TtsError> {
        self.require_bin()?;
        Ok(())
    }

    fn stop(&self) -> Result<(), TtsError> {
        self.proc.stop();
        Ok(())
    }

    fn prepare(&self) -> Result<(), TtsError> {
        self.proc.prepare();
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Linux 自动选择
// ---------------------------------------------------------------------------

enum LinuxInner {
    Spd(SpdSayBackend),
    Espeak(EspeakBackend),
}

/// Linux 自动后端：优先 `spd-say`，不可用时回退 `espeak-ng` / `espeak`。
pub struct LinuxBackend {
    inner: LinuxInner,
}

impl LinuxBackend {
    /// 自动探测。若两者都没有，返回的实例 `available()` 为 false。
    pub fn auto() -> Self {
        let spd = SpdSayBackend::new();
        if spd.available() {
            Self {
                inner: LinuxInner::Spd(spd),
            }
        } else {
            Self {
                inner: LinuxInner::Espeak(EspeakBackend::detect()),
            }
        }
    }

    /// 当前实际选中的后端名称。
    pub fn name(&self) -> &str {
        match &self.inner {
            LinuxInner::Spd(b) => b.name(),
            LinuxInner::Espeak(b) => b.name(),
        }
    }
}

impl Default for LinuxBackend {
    fn default() -> Self {
        Self::auto()
    }
}

impl TtsBackend for LinuxBackend {
    fn name(&self) -> &str {
        match &self.inner {
            LinuxInner::Spd(b) => b.name(),
            LinuxInner::Espeak(b) => b.name(),
        }
    }

    fn available(&self) -> bool {
        match &self.inner {
            LinuxInner::Spd(b) => b.available(),
            LinuxInner::Espeak(b) => b.available(),
        }
    }

    fn voices(&self) -> Result<Vec<Voice>, TtsError> {
        match &self.inner {
            LinuxInner::Spd(b) => b.voices(),
            LinuxInner::Espeak(b) => b.voices(),
        }
    }

    fn speak(&self, text: &str, opts: &SpeakOptions) -> Result<(), TtsError> {
        match &self.inner {
            LinuxInner::Spd(b) => b.speak(text, opts),
            LinuxInner::Espeak(b) => b.speak(text, opts),
        }
    }

    fn pause(&self) -> Result<(), TtsError> {
        match &self.inner {
            LinuxInner::Spd(b) => b.pause(),
            LinuxInner::Espeak(b) => b.pause(),
        }
    }

    fn resume(&self) -> Result<(), TtsError> {
        match &self.inner {
            LinuxInner::Spd(b) => b.resume(),
            LinuxInner::Espeak(b) => b.resume(),
        }
    }

    fn stop(&self) -> Result<(), TtsError> {
        match &self.inner {
            LinuxInner::Spd(b) => b.stop(),
            LinuxInner::Espeak(b) => b.stop(),
        }
    }

    fn prepare(&self) -> Result<(), TtsError> {
        match &self.inner {
            LinuxInner::Spd(b) => b.prepare(),
            LinuxInner::Espeak(b) => b.prepare(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn opts(voice: Option<&str>, rate: f64, volume: Option<f64>) -> SpeakOptions {
        SpeakOptions {
            voice: voice.map(str::to_string),
            rate,
            volume,
        }
    }

    #[test]
    fn spd_rate_mapping_covers_range() {
        assert_eq!(map_spd_rate(100.0), -100);
        assert_eq!(map_spd_rate(80.0), -100);
        assert_eq!(map_spd_rate(180.0), -47);
        assert_eq!(map_spd_rate(250.0), 0);
        assert_eq!(map_spd_rate(400.0), 100);
        assert_eq!(map_spd_rate(500.0), 100);
        assert_eq!(map_spd_rate(f64::NAN), -47);
    }

    #[test]
    fn spd_args_include_voice_rate_wait_and_separator() {
        assert_eq!(
            build_spd_args("你好", &opts(Some("zh"), 180.0, None)),
            vec!["-l", "zh", "-r", "-47", "-w", "--", "你好"]
        );
        assert_eq!(
            build_spd_args("hello", &opts(None, 250.0, Some(0.5))),
            vec!["-r", "0", "-w", "--", "hello"]
        );
        // 空白音色忽略，越界语速 clamp
        assert_eq!(
            build_spd_args("x", &opts(Some(" "), 500.0, None)),
            vec!["-r", "100", "-w", "--", "x"]
        );
    }

    #[test]
    fn espeak_volume_mapping() {
        assert_eq!(map_espeak_volume(None), None);
        assert_eq!(map_espeak_volume(Some(0.0)), Some(0));
        assert_eq!(map_espeak_volume(Some(0.5)), Some(100));
        assert_eq!(map_espeak_volume(Some(1.0)), Some(200));
        assert_eq!(map_espeak_volume(Some(3.0)), Some(200));
        assert_eq!(map_espeak_volume(Some(f64::NAN)), None);
    }

    #[test]
    fn espeak_args_include_voice_rate_volume_and_separator() {
        assert_eq!(
            build_espeak_args("你好", &opts(Some("zh"), 120.0, Some(0.5))),
            vec!["-v", "zh", "-s", "120", "-a", "100", "--", "你好"]
        );
        assert_eq!(
            build_espeak_args("hello", &opts(None, 80.0, None)),
            vec!["-s", "100", "--", "hello"]
        );
        assert_eq!(
            build_espeak_args("hi", &opts(Some("en-us"), 450.0, Some(0.0))),
            vec!["-v", "en-us", "-s", "400", "-a", "0", "--", "hi"]
        );
    }

    #[test]
    fn espeak_name_reflects_binary() {
        let ng = EspeakBackend::with_bin("/usr/bin/espeak-ng");
        assert_eq!(ng.name(), "espeak-ng");
        let classic = EspeakBackend::with_bin("/usr/bin/espeak");
        assert_eq!(classic.name(), "espeak");
    }

    #[test]
    fn backends_unavailable_off_linux() {
        if cfg!(target_os = "linux") {
            return;
        }
        let spd = SpdSayBackend::new();
        assert!(!spd.available());
        assert!(matches!(spd.speak("hi", &opts(None, 180.0, None)), Err(TtsError::Unavailable(_))));
        assert!(matches!(spd.voices(), Err(TtsError::Unavailable(_))));

        let espeak = EspeakBackend::detect();
        assert!(!espeak.available());
        assert!(matches!(espeak.speak("hi", &opts(None, 180.0, None)), Err(TtsError::Unavailable(_))));

        let auto = LinuxBackend::auto();
        assert!(!auto.available());
        assert!(matches!(auto.speak("hi", &opts(None, 180.0, None)), Err(TtsError::Unavailable(_))));
    }

    #[test]
    fn espeak_with_explicit_bin_availability_follows_os_but_stop_is_safe() {
        let espeak = EspeakBackend::with_bin(Path::new("/usr/bin/espeak"));
        // 显式指定二进制时：Linux 上视为可用，其它系统一律不可用
        assert_eq!(espeak.available(), cfg!(target_os = "linux"));
        assert!(espeak.stop().is_ok());
        assert!(espeak.prepare().is_ok());
    }
}

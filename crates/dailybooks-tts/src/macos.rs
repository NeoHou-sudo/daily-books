//! macOS 原生 TTS：调用系统 `/usr/bin/say`（底层为 AVSpeechSynthesizer）。
//!
//! - 语音：`say -v ?` 输出 `名称  语言  # 示例`，解析为 [`Voice`]。
//! - 朗读：`say -v <voice> -r <rate> -- <text>`；文本过长时改写到临时文件并用 `-f <file>`，
//!   避免超过命令行长度上限。
//! - 暂停/继续：`kill -STOP <pid>` / `kill -CONT <pid>`。
//! - 停止：`child.kill()`（SIGKILL）。
//! - 语速：设置值为 80~400 词/分，传给 `-r` 前 clamp 到 100~400。

use crate::backend::TtsBackend;
use crate::error::TtsError;
use crate::process::ChildProcess;
use crate::types::{clamp_rate, SpeakOptions, Voice, MAX_RATE, MIN_RATE};
use crate::util::{find_in_path, is_executable};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use tempfile::NamedTempFile;

/// 超过这个字符数就改用临时文件（约 12KB UTF-8，远低于 argv 上限）。
pub const SAY_ARGV_MAX_CHARS: usize = 4000;

/// 把语速（词/分）规范化成传给 `say -r` 的整数：clamp 100..=400，四舍五入；非有限值回落 180。
pub fn normalize_rate(rate: f64) -> u32 {
    clamp_rate(rate).round().clamp(MIN_RATE, MAX_RATE) as u32
}

/// 文本是否应该走临时文件（而不是命令行参数）。
pub fn say_should_use_file(text: &str) -> bool {
    text.chars().count() > SAY_ARGV_MAX_CHARS
}

fn push_voice_rate(args: &mut Vec<String>, opts: &SpeakOptions) {
    if let Some(voice) = opts.voice_id() {
        args.push("-v".to_string());
        args.push(voice.to_string());
    }
    args.push("-r".to_string());
    args.push(normalize_rate(opts.rate).to_string());
}

/// 构造短文本的 `say` 参数（不含程序名）：`[-v <voice>] -r <rate> -- <text>`。
pub fn build_say_args(text: &str, opts: &SpeakOptions) -> Vec<String> {
    let mut args = Vec::new();
    push_voice_rate(&mut args, opts);
    args.push("--".to_string());
    args.push(text.to_string());
    args
}

/// 构造长文本（临时文件）的 `say` 参数：`[-v <voice>] -r <rate> -f <path>`。
pub fn build_say_file_args(path: &Path, opts: &SpeakOptions) -> Vec<String> {
    let mut args = Vec::new();
    push_voice_rate(&mut args, opts);
    args.push("-f".to_string());
    args.push(path.to_string_lossy().into_owned());
    args
}

/// 构造 `kill` 的参数：`-STOP <pid>` / `-CONT <pid>`。
pub fn build_signal_args(pid: u32, signal: &str) -> Vec<String> {
    vec![signal.to_string(), pid.to_string()]
}

/// 语言代码形如 `zh_CN`、`en_US`、`ar_001`（2 位语言 + 2~3 位地区）。
fn looks_like_locale(token: &str) -> bool {
    let mut parts = token.split('_');
    let lang = parts.next().unwrap_or("");
    let region = parts.next().unwrap_or("");
    let extra = parts.next();
    lang.len() == 2
        && lang.chars().all(|c| c.is_ascii_alphabetic())
        && (region.len() == 2 || region.len() == 3)
        && region.chars().all(|c| c.is_ascii_alphanumeric())
        && extra.is_none()
}

/// 解析 `say -v ?` 的输出。
///
/// 每行形如 `Bad News            en_US    # Hello! My name is Bad News.`；
/// 语音名本身可以含空格（如 `Eddy (中文（中国大陆）)`），所以先去掉 `#` 注释，
/// 再把最后一个 token 当作语言代码，其余部分拼回名称。
pub fn parse_say_voices(output: &str) -> Vec<Voice> {
    let mut voices = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in output.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 2 {
            continue;
        }
        let lang = tokens[tokens.len() - 1];
        if !looks_like_locale(lang) {
            continue;
        }
        let name = tokens[..tokens.len() - 1].join(" ");
        if name.is_empty() || !seen.insert(name.clone()) {
            continue;
        }
        // `say -v` 接受语音名作为标识，因此 id 与 name 相同。
        voices.push(Voice::new(name.clone(), name, lang));
    }
    voices
}

/// `kill` 可执行文件路径（优先 `/bin/kill`，避免 GUI 应用 PATH 过窄）。
fn kill_program() -> PathBuf {
    let system = PathBuf::from("/bin/kill");
    if is_executable(&system) {
        system
    } else {
        PathBuf::from("kill")
    }
}

fn resolve_say_bin() -> Option<PathBuf> {
    if let Some(found) = find_in_path("say") {
        return Some(found);
    }
    let fallback = PathBuf::from("/usr/bin/say");
    if is_executable(&fallback) {
        return Some(fallback);
    }
    None
}

/// macOS `say` 后端。可在任意平台构造，但只有 macOS 且找到 `say` 时 `available()` 为 true。
pub struct SayBackend {
    bin: Option<PathBuf>,
    proc: ChildProcess,
    paused: AtomicBool,
}

impl SayBackend {
    /// 探测系统中的 `say`。
    pub fn new() -> Self {
        Self {
            bin: resolve_say_bin(),
            proc: ChildProcess::new(),
            paused: AtomicBool::new(false),
        }
    }

    fn require_bin(&self) -> Result<&PathBuf, TtsError> {
        if !cfg!(target_os = "macos") {
            return Err(TtsError::Unavailable(
                "macOS say 只能在 macOS 上使用".to_string(),
            ));
        }
        self.bin
            .as_ref()
            .ok_or_else(|| TtsError::Unavailable("未找到系统 say 命令".to_string()))
    }

    fn send_signal(&self, signal: &str) -> Result<(), TtsError> {
        let Some(pid) = self.proc.pid() else {
            return Ok(());
        };
        let status = Command::new(kill_program())
            .args(build_signal_args(pid, signal))
            .status()
            .map_err(TtsError::Io)?;
        if !status.success() {
            // 进程可能在信号发出前刚好结束，尽力而为即可。
        }
        Ok(())
    }
}

impl Default for SayBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl TtsBackend for SayBackend {
    fn name(&self) -> &str {
        "say"
    }

    fn available(&self) -> bool {
        cfg!(target_os = "macos") && self.bin.is_some()
    }

    fn voices(&self) -> Result<Vec<Voice>, TtsError> {
        let bin = self.require_bin()?;
        let output = Command::new(bin)
            .args(["-v", "?"])
            .output()
            .map_err(|e| TtsError::Spawn(format!("执行 say -v ? 失败：{e}")))?;
        if !output.status.success() {
            return Err(TtsError::Backend(format!(
                "say -v ? 退出码 {:?}：{}",
                output.status.code(),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(parse_say_voices(&String::from_utf8_lossy(&output.stdout)))
    }

    fn speak(&self, text: &str, opts: &SpeakOptions) -> Result<(), TtsError> {
        let bin = self.require_bin()?;
        if text.trim().is_empty() {
            return Ok(());
        }
        let mut cmd = Command::new(bin);
        let temp_guard: Option<NamedTempFile>;
        if say_should_use_file(text) {
            let mut file = NamedTempFile::new()?;
            file.write_all(text.as_bytes())?;
            file.flush()?;
            cmd.args(build_say_file_args(file.path(), opts));
            temp_guard = Some(file);
        } else {
            cmd.args(build_say_args(text, opts));
            temp_guard = None;
        }
        self.proc.start(&mut cmd)?;
        // 若在子进程启动前就收到了 pause，这里补发 SIGSTOP（与 pause() 的 pid 检查互相兜底）。
        if self.paused.load(Ordering::SeqCst) {
            let _ = self.send_signal("-STOP");
        }
        let result = self.proc.wait();
        self.paused.store(false, Ordering::SeqCst);
        drop(temp_guard);
        result
    }

    fn pause(&self) -> Result<(), TtsError> {
        self.paused.store(true, Ordering::SeqCst);
        if self.proc.pid().is_some() {
            self.send_signal("-STOP")?;
        }
        Ok(())
    }

    fn resume(&self) -> Result<(), TtsError> {
        self.paused.store(false, Ordering::SeqCst);
        if self.proc.pid().is_some() {
            self.send_signal("-CONT")?;
        }
        Ok(())
    }

    fn stop(&self) -> Result<(), TtsError> {
        self.paused.store(false, Ordering::SeqCst);
        self.proc.stop();
        Ok(())
    }

    fn prepare(&self) -> Result<(), TtsError> {
        self.paused.store(false, Ordering::SeqCst);
        self.proc.prepare();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(voice: Option<&str>, rate: f64) -> SpeakOptions {
        SpeakOptions {
            voice: voice.map(str::to_string),
            rate,
            volume: None,
        }
    }

    #[test]
    fn rate_is_clamped_to_100_400() {
        assert_eq!(normalize_rate(80.0), 100);
        assert_eq!(normalize_rate(50.0), 100);
        assert_eq!(normalize_rate(100.0), 100);
        assert_eq!(normalize_rate(180.0), 180);
        assert_eq!(normalize_rate(180.6), 181);
        assert_eq!(normalize_rate(400.0), 400);
        assert_eq!(normalize_rate(450.0), 400);
        assert_eq!(normalize_rate(f64::NAN), 180);
        assert_eq!(normalize_rate(f64::INFINITY), 180);
    }

    #[test]
    fn say_args_include_voice_rate_and_separator() {
        assert_eq!(
            build_say_args("你好，世界", &opts(None, 180.0)),
            vec!["-r", "180", "--", "你好，世界"]
        );
        assert_eq!(
            build_say_args("hello", &opts(Some("Tingting"), 250.0)),
            vec!["-v", "Tingting", "-r", "250", "--", "hello"]
        );
        // 空白音色视为未指定；越界语速被 clamp
        assert_eq!(
            build_say_args("x", &opts(Some("   "), 500.0)),
            vec!["-r", "400", "--", "x"]
        );
        assert_eq!(
            build_say_args("x", &opts(Some("Samantha"), 80.0)),
            vec!["-v", "Samantha", "-r", "100", "--", "x"]
        );
    }

    #[test]
    fn say_file_args_use_dash_f() {
        let path = Path::new("/tmp/dailybooks-tts.txt");
        assert_eq!(
            build_say_file_args(path, &opts(Some("Tingting"), 200.0)),
            vec![
                "-v",
                "Tingting",
                "-r",
                "200",
                "-f",
                "/tmp/dailybooks-tts.txt"
            ]
        );
    }

    #[test]
    fn long_text_switches_to_file() {
        let short = "字".repeat(SAY_ARGV_MAX_CHARS);
        let long = "字".repeat(SAY_ARGV_MAX_CHARS + 1);
        assert!(!say_should_use_file(&short));
        assert!(say_should_use_file(&long));
    }

    #[test]
    fn signal_args_for_kill() {
        assert_eq!(build_signal_args(4321, "-STOP"), vec!["-STOP", "4321"]);
        assert_eq!(build_signal_args(4321, "-CONT"), vec!["-CONT", "4321"]);
    }

    #[test]
    fn parse_say_voices_handles_names_with_spaces_and_chinese_locales() {
        let sample = "\
Albert              en_US    # Hello! My name is Albert.
Bad News            en_US    # Hello! My name is Bad News.
Eddy (中文（中国大陆）)     zh_CN    # 你好！我叫Eddy。
Tingting            zh_CN    # 你好，我叫婷婷。
Alice               it_IT    # Ciao! Mi chiamo Alice.
Soumya              kn_IN    # Hello! My name is Soumya.

not a voice line
OnlyOneToken
";
        let voices = parse_say_voices(sample);
        assert_eq!(voices.len(), 6);
        assert_eq!(voices[0], Voice::new("Albert", "Albert", "en_US"));
        assert_eq!(voices[1], Voice::new("Bad News", "Bad News", "en_US"));
        assert_eq!(
            voices[2],
            Voice::new("Eddy (中文（中国大陆）)", "Eddy (中文（中国大陆）)", "zh_CN")
        );
        assert_eq!(voices[3], Voice::new("Tingting", "Tingting", "zh_CN"));
        assert_eq!(voices[4], Voice::new("Alice", "Alice", "it_IT"));
        assert_eq!(voices[5], Voice::new("Soumya", "Soumya", "kn_IN"));
    }

    #[test]
    fn parse_say_voices_deduplicates_and_accepts_three_digit_region() {
        let sample = "\
Arabic              ar_001   # مرحبا
Arabic              ar_001   # duplicate
";
        let voices = parse_say_voices(sample);
        assert_eq!(voices.len(), 1);
        assert_eq!(voices[0].lang, "ar_001");
    }

    #[test]
    fn backend_unavailable_off_macos() {
        let backend = SayBackend::new();
        if !cfg!(target_os = "macos") {
            assert!(!backend.available());
            assert!(matches!(
                backend.speak("hi", &opts(None, 180.0)),
                Err(TtsError::Unavailable(_))
            ));
        }
    }

    /// 手动验证（只列语音，不发声）：
    /// `cargo test -p dailybooks-tts macos_say_lists_installed_voices -- --ignored --nocapture`
    #[test]
    #[ignore = "手动测试：需要 macOS 系统 say，只运行 say -v ? 列出语音"]
    fn macos_say_lists_installed_voices() {
        let backend = SayBackend::new();
        assert!(backend.available(), "macOS 上应能找到 /usr/bin/say");
        let voices = backend.voices().expect("say -v ? 应成功");
        assert!(!voices.is_empty(), "say -v ? 应列出至少一个语音");
        assert!(
            voices.iter().any(|v| v.lang.starts_with("zh")),
            "应包含中文语音，实际：{:?}",
            voices.iter().map(|v| &v.lang).collect::<Vec<_>>()
        );
        assert!(voices.iter().all(|v| !v.id.is_empty() && !v.name.is_empty()));
        println!("找到 {} 个语音，示例：{:?}", voices.len(), &voices[..voices.len().min(3)]);
    }
}

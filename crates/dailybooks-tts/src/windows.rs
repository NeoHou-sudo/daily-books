//! Windows 原生 TTS：PowerShell 调用 `System.Speech.Synthesis.SpeechSynthesizer`（SAPI）。
//!
//! - 语音：`GetInstalledVoices()`；`SelectVoice('<name>')` 选音色。
//! - 语速：`Rate` 范围 -10..=10，由词/分线性映射（100→-10，250→0，400→10）。
//! - 朗读：同步 `$synth.Speak($text)`；文本写入临时 UTF-8 文件由 PowerShell 读取，
//!   命令通过 `-EncodedCommand`（UTF-16LE Base64）传入，避免中文/引号转义问题。
//! - 停止：`child.kill()`，PowerShell 进程退出即停止发声。
//! - 暂停/继续：**尽力而为**——同步 `Speak` 在独立进程里无法从外部安全挂起 SAPI，
//!   这里不打断当前段落；[`crate::TtsManager`] 仍会把状态置为暂停并在下一段前等待继续。
//!   真正停止请用 `stop()`。

use crate::backend::TtsBackend;
use crate::error::TtsError;
use crate::process::ChildProcess;
use crate::types::{clamp_rate, SpeakOptions, Voice};
use crate::util::find_in_path;
use base64::Engine as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::NamedTempFile;

/// 列出 SAPI 语音的 PowerShell 脚本（输出 `名称<TAB>文化代码` 每行一条）。
const SAPI_VOICES_SCRIPT: &str = "\
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$synth.GetInstalledVoices() | ForEach-Object {
    $info = $_.VoiceInfo
    Write-Output ($info.Name + \"`t\" + $info.Culture.Name)
}
$synth.Dispose()
";

/// 把语速（词/分）映射到 SAPI 的 `Rate`（-10..=10）。
///
/// 线性映射：100 → -10，250 → 0，400 → 10；越界先 clamp，非有限值按默认 180 处理。
pub fn map_sapi_rate(rate: f64) -> i32 {
    let normalized = clamp_rate(rate);
    let mapped = ((normalized - 250.0) / 150.0 * 10.0).round() as i32;
    mapped.clamp(-10, 10)
}

/// 把 0.0~1.0 的音量映射到 SAPI 的 `Volume`（0..=100）；`None` 或不支持时返回 100。
pub fn map_sapi_volume(volume: Option<f64>) -> u32 {
    match volume {
        Some(v) if v.is_finite() => (v.clamp(0.0, 1.0) * 100.0).round() as u32,
        _ => 100,
    }
}

/// PowerShell 单引号字符串字面量（内部的 `'` 写成 `''`）。
fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// 构造同步朗读脚本。`text_path` 是临时 UTF-8 文本文件路径。
pub fn build_sapi_script(text_path: &Path, opts: &SpeakOptions) -> String {
    let mut script = String::new();
    script.push_str("$ErrorActionPreference = 'Stop'\n");
    script.push_str("Add-Type -AssemblyName System.Speech\n");
    script.push_str("$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer\n");
    script.push_str(&format!("$synth.Rate = {}\n", map_sapi_rate(opts.rate)));
    script.push_str(&format!(
        "$synth.Volume = {}\n",
        map_sapi_volume(opts.volume)
    ));
    if let Some(voice) = opts.voice_id() {
        // 找不到指定音色时不报错，回退系统默认音色。
        script.push_str(&format!(
            "try {{ $synth.SelectVoice({}) }} catch {{ }}\n",
            ps_quote(voice)
        ));
    }
    script.push_str(&format!(
        "$text = [System.IO.File]::ReadAllText({}, [System.Text.Encoding]::UTF8)\n",
        ps_quote(&text_path.to_string_lossy())
    ));
    script.push_str("$synth.Speak($text)\n");
    script.push_str("$synth.Dispose()\n");
    script
}

/// 构造列出语音的脚本。
pub fn build_sapi_voices_script() -> &'static str {
    SAPI_VOICES_SCRIPT
}

/// 把 PowerShell 脚本编码成 `-EncodedCommand` 需要的 UTF-16LE Base64。
pub fn encode_powershell_command(script: &str) -> String {
    let mut utf16le = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        utf16le.extend_from_slice(&unit.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(utf16le)
}

/// 解析 SAPI 语音列表输出（每行 `名称<TAB>文化代码`，如 `Microsoft Huihui Desktop\tzh-CN`）。
pub fn parse_sapi_voices(output: &str) -> Vec<Voice> {
    let mut voices = Vec::new();
    for raw in output.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, culture)) = line.split_once('\t') else {
            continue;
        };
        let name = name.trim();
        let culture = culture.trim();
        if name.is_empty() || culture.is_empty() {
            continue;
        }
        // 统一成 zh_CN 这种下划线风格，与 macOS 一致。
        let lang = culture.replace('-', "_");
        voices.push(Voice::new(name, name, lang));
    }
    voices
}

fn resolve_powershell() -> Option<PathBuf> {
    if !cfg!(target_os = "windows") {
        return None;
    }
    if let Some(found) = find_in_path("powershell") {
        return Some(found);
    }
    if let Some(found) = find_in_path("pwsh") {
        return Some(found);
    }
    if let Ok(root) = std::env::var("SystemRoot") {
        let candidate = PathBuf::from(root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Windows SAPI 后端。可在任意平台构造，但只有 Windows 且找到 PowerShell 时 `available()` 为 true。
pub struct SapiBackend {
    bin: Option<PathBuf>,
    proc: ChildProcess,
}

impl SapiBackend {
    /// 探测 PowerShell。
    pub fn new() -> Self {
        Self {
            bin: resolve_powershell(),
            proc: ChildProcess::new(),
        }
    }

    fn require_bin(&self) -> Result<&PathBuf, TtsError> {
        if !cfg!(target_os = "windows") {
            return Err(TtsError::Unavailable(
                "Windows SAPI 后端只能在 Windows 上使用".to_string(),
            ));
        }
        self.bin
            .as_ref()
            .ok_or_else(|| TtsError::Unavailable("未找到 PowerShell".to_string()))
    }

    fn run_script(&self, script: &str) -> Result<std::process::Output, TtsError> {
        let bin = self.require_bin()?;
        let encoded = encode_powershell_command(script);
        Command::new(bin)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand",
                &encoded,
            ])
            .output()
            .map_err(|e| TtsError::Spawn(format!("启动 PowerShell 失败：{e}")))
    }
}

impl Default for SapiBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl TtsBackend for SapiBackend {
    fn name(&self) -> &str {
        "sapi"
    }

    fn available(&self) -> bool {
        cfg!(target_os = "windows") && self.bin.is_some()
    }

    fn voices(&self) -> Result<Vec<Voice>, TtsError> {
        let output = self.run_script(build_sapi_voices_script())?;
        if !output.status.success() {
            return Err(TtsError::Backend(format!(
                "PowerShell 枚举语音失败（退出码 {:?}）：{}",
                output.status.code(),
                crate::util::truncate_text(&String::from_utf8_lossy(&output.stderr), 400)
            )));
        }
        Ok(parse_sapi_voices(&String::from_utf8_lossy(&output.stdout)))
    }

    fn speak(&self, text: &str, opts: &SpeakOptions) -> Result<(), TtsError> {
        let bin = self.require_bin()?;
        if text.trim().is_empty() {
            return Ok(());
        }
        let mut temp = NamedTempFile::new()?;
        temp.write_all(text.as_bytes())?;
        temp.flush()?;
        let script = build_sapi_script(temp.path(), opts);
        let encoded = encode_powershell_command(&script);
        let mut cmd = Command::new(bin);
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &encoded,
        ]);
        self.proc.start(&mut cmd)?;
        let result = self.proc.wait();
        drop(temp);
        result
    }

    fn pause(&self) -> Result<(), TtsError> {
        // 尽力而为：同步 Speak 在独立 PowerShell 进程内，无法从外部挂起。
        // 当前段落会读完；管理器会把状态设为 Paused，并在下一段（或自动续章）前等待继续。
        Ok(())
    }

    fn resume(&self) -> Result<(), TtsError> {
        // 与 pause 对应：当前段落若已被 stop 结束则不会再继续；管理器继续保持队列位置。
        Ok(())
    }

    fn stop(&self) -> Result<(), TtsError> {
        // 杀掉 PowerShell 子进程即可终止 SAPI 发声。
        self.proc.stop();
        Ok(())
    }

    fn prepare(&self) -> Result<(), TtsError> {
        self.proc.prepare();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(voice: Option<&str>, rate: f64, volume: Option<f64>) -> SpeakOptions {
        SpeakOptions {
            voice: voice.map(str::to_string),
            rate,
            volume,
        }
    }

    #[test]
    fn sapi_rate_mapping_covers_range() {
        assert_eq!(map_sapi_rate(100.0), -10);
        assert_eq!(map_sapi_rate(80.0), -10);
        assert_eq!(map_sapi_rate(180.0), -5);
        assert_eq!(map_sapi_rate(250.0), 0);
        assert_eq!(map_sapi_rate(400.0), 10);
        assert_eq!(map_sapi_rate(500.0), 10);
        assert_eq!(map_sapi_rate(f64::NAN), -5);
    }

    #[test]
    fn sapi_volume_mapping() {
        assert_eq!(map_sapi_volume(None), 100);
        assert_eq!(map_sapi_volume(Some(0.0)), 0);
        assert_eq!(map_sapi_volume(Some(0.5)), 50);
        assert_eq!(map_sapi_volume(Some(1.0)), 100);
        assert_eq!(map_sapi_volume(Some(2.0)), 100);
        assert_eq!(map_sapi_volume(Some(f64::NAN)), 100);
    }

    #[test]
    fn sapi_script_contains_rate_volume_voice_and_sync_speak() {
        let script = build_sapi_script(
            Path::new("C:\\Temp\\tts.txt"),
            &opts(Some("Microsoft Huihui Desktop"), 400.0, Some(0.5)),
        );
        assert!(script.contains("Add-Type -AssemblyName System.Speech"));
        assert!(script.contains("$synth.Rate = 10"));
        assert!(script.contains("$synth.Volume = 50"));
        assert!(script.contains("$synth.SelectVoice('Microsoft Huihui Desktop')"));
        assert!(script.contains("ReadAllText('C:\\Temp\\tts.txt'"));
        assert!(script.contains("$synth.Speak($text)"));
        assert!(!script.contains("SpeakAsync"));
    }

    #[test]
    fn sapi_script_escapes_quotes_and_omits_voice_when_none() {
        let script = build_sapi_script(
            Path::new("C:\\a'b.txt"),
            &opts(Some("O'Brien Voice"), 180.0, None),
        );
        assert!(script.contains("SelectVoice('O''Brien Voice')"));
        assert!(script.contains("ReadAllText('C:\\a''b.txt'"));
        assert!(script.contains("$synth.Volume = 100"));

        let no_voice = build_sapi_script(Path::new("/tmp/x.txt"), &opts(None, 180.0, None));
        assert!(!no_voice.contains("SelectVoice"));
    }

    #[test]
    fn encoded_command_is_utf16le_base64() {
        assert_eq!(encode_powershell_command("hi"), "aABpAA==");
        let script = build_sapi_script(Path::new("/tmp/中文.txt"), &opts(Some("婷婷"), 180.0, None));
        let encoded = encode_powershell_command(&script);
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        let units: Vec<u16> = decoded
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        assert_eq!(String::from_utf16(&units).unwrap(), script);
    }

    #[test]
    fn parse_sapi_voices_normalizes_culture() {
        let sample = "\
Microsoft Huihui Desktop\tzh-CN
Microsoft Zira Desktop\ten-US
Microsoft David Desktop\ten-US
some warning line without tab
";
        let voices = parse_sapi_voices(sample);
        assert_eq!(voices.len(), 3);
        assert_eq!(
            voices[0],
            Voice::new("Microsoft Huihui Desktop", "Microsoft Huihui Desktop", "zh_CN")
        );
        assert_eq!(voices[1].lang, "en_US");
    }

    #[test]
    fn backend_unavailable_off_windows() {
        let backend = SapiBackend::new();
        if !cfg!(target_os = "windows") {
            assert!(!backend.available());
            assert!(matches!(
                backend.speak("hi", &opts(None, 180.0, None)),
                Err(TtsError::Unavailable(_))
            ));
            assert!(matches!(backend.voices(), Err(TtsError::Unavailable(_))));
            assert!(backend.pause().is_ok());
            assert!(backend.resume().is_ok());
            assert!(backend.stop().is_ok());
        }
    }
}

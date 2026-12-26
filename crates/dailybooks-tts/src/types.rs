//! 公共数据模型：语音、朗读选项、队列条目、播放状态与后端偏好。

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// 设置里语速的默认值（词/分钟），与 `dailybooks-core::config` 的 `tts_rate` 一致。
pub const DEFAULT_RATE: f64 = 180.0;
/// 语速下限（词/分钟）。设置允许 80，但各平台实际只接受 100 起。
pub const MIN_RATE: f64 = 100.0;
/// 语速上限（词/分钟）。
pub const MAX_RATE: f64 = 400.0;

/// 语速默认值（serde 用）。
pub fn default_rate() -> f64 {
    DEFAULT_RATE
}

/// 把任意语速值规范化到 `100..=400` 词/分；非有限值回落到默认 180。
pub fn clamp_rate(rate: f64) -> f64 {
    if rate.is_finite() {
        rate.clamp(MIN_RATE, MAX_RATE)
    } else {
        DEFAULT_RATE
    }
}

/// 系统中的一个语音/音色。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Voice {
    /// 传给后端用于选音色的标识（macOS 为语音名）。
    pub id: String,
    /// 展示给用户的名称。
    pub name: String,
    /// 语言/地区代码，如 `zh_CN`、`en_US`。
    pub lang: String,
}

impl Voice {
    /// 构造语音条目。
    pub fn new(id: impl Into<String>, name: impl Into<String>, lang: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            lang: lang.into(),
        }
    }
}

/// 一次朗读的选项。
///
/// `voice = None` 表示用系统默认语音；`rate` 单位是词/分（80~400）；
/// `volume` 范围 0.0~1.0（仅部分后端支持：Windows SAPI、espeak、macOS 不支持）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpeakOptions {
    /// 音色 id；空字符串按 `None` 处理。
    pub voice: Option<String>,
    /// 语速（词/分），默认 180。
    pub rate: f64,
    /// 音量（0.0~1.0），默认由系统决定。
    pub volume: Option<f64>,
}

impl Default for SpeakOptions {
    fn default() -> Self {
        Self {
            voice: None,
            rate: DEFAULT_RATE,
            volume: None,
        }
    }
}

impl SpeakOptions {
    /// 取有效的音色 id：`None` 或纯空白视为未指定。
    pub fn voice_id(&self) -> Option<&str> {
        self.voice
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
    }
}

/// 播放队列中的一个朗读条目（通常对应一章）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TtsItem {
    /// 章节序号（书源目录里的 index，原样透传）。
    pub chapter_index: i64,
    /// 章节标题。
    #[serde(default)]
    pub title: String,
    /// 要朗读的正文。
    #[serde(default)]
    pub text: String,
}

impl TtsItem {
    /// 构造条目。
    pub fn new(chapter_index: i64, title: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            chapter_index,
            title: title.into(),
            text: text.into(),
        }
    }
}

/// 播放状态机的三态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsState {
    /// 空闲（未播放或已播完/已停止）。
    Idle,
    /// 正在朗读。
    Speaking,
    /// 已暂停（保留进度）。
    Paused,
}

impl fmt::Display for TtsState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            TtsState::Idle => "idle",
            TtsState::Speaking => "speaking",
            TtsState::Paused => "paused",
        };
        f.write_str(s)
    }
}

/// 播放状态快照（`status()` 返回，可序列化给前端）。
///
/// 字段对应 API 契约：`state`、`book_id?`、`chapter_index?`、`chapter_title?`、
/// `index`、`total`；额外提供当前文本片段 `text_snippet` 与开始时间 `started_at`（Unix 秒）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TtsStatus {
    /// 当前状态。
    pub state: TtsState,
    /// 当前书 id（由 `TtsManager::set_current_book` 设置；`TtsItem` 本身不带书 id）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub book_id: Option<String>,
    /// 当前朗读条目的章节序号。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter_index: Option<i64>,
    /// 当前朗读条目的章节标题。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter_title: Option<String>,
    /// 当前条目正文前 60 个字符的片段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_snippet: Option<String>,
    /// 本次播放开始时间（Unix 秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    /// 当前条目在队列中的下标（从 0 开始；空闲时为 0）。
    #[serde(default)]
    pub index: usize,
    /// 队列总条目数（包含自动续章追加的条目；空闲时为 0）。
    #[serde(default)]
    pub total: usize,
}

impl TtsStatus {
    /// 空闲状态快照。
    pub fn idle() -> Self {
        Self {
            state: TtsState::Idle,
            book_id: None,
            chapter_index: None,
            chapter_title: None,
            text_snippet: None,
            started_at: None,
            index: 0,
            total: 0,
        }
    }
}

/// 后端偏好。对应设置项 `tts_backend`：`auto | say | sapi | spd | mock`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BackendPref {
    /// 按当前平台自动探测（macOS → say，Windows → SAPI，Linux → spd-say 否则 espeak）。
    #[default]
    Auto,
    /// 测试用假后端（任何平台可用）。
    Mock,
    /// macOS `say`。
    Say,
    /// Windows PowerShell + `System.Speech`（SAPI）。
    Sapi,
    /// Linux `spd-say`（speech-dispatcher）。
    #[serde(rename = "spd", alias = "spd_say")]
    SpdSay,
    /// Linux `espeak-ng` / `espeak`。
    Espeak,
}

impl BackendPref {
    /// 解析设置字符串（大小写不敏感，兼容若干别名）。
    pub fn parse(input: &str) -> Result<Self, crate::TtsError> {
        let key = input.trim().to_ascii_lowercase();
        match key.as_str() {
            "" | "auto" | "system" | "native" => Ok(BackendPref::Auto),
            "mock" | "fake" | "test" => Ok(BackendPref::Mock),
            "say" | "macos" | "macos_say" | "avspeech" => Ok(BackendPref::Say),
            "sapi" | "windows" | "win" | "powershell" => Ok(BackendPref::Sapi),
            "spd" | "spd-say" | "spd_say" | "speech-dispatcher" => Ok(BackendPref::SpdSay),
            "espeak" | "espeak-ng" | "espeak_ng" => Ok(BackendPref::Espeak),
            _ => Err(crate::TtsError::Unsupported(format!(
                "未知的 TTS 后端：{input}"
            ))),
        }
    }

    /// 规范名称（写回设置用，与 `config.rs` 的取值一致）。
    pub fn as_str(&self) -> &'static str {
        match self {
            BackendPref::Auto => "auto",
            BackendPref::Mock => "mock",
            BackendPref::Say => "say",
            BackendPref::Sapi => "sapi",
            BackendPref::SpdSay => "spd",
            BackendPref::Espeak => "espeak",
        }
    }
}

impl fmt::Display for BackendPref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for BackendPref {
    type Err = crate::TtsError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        BackendPref::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_rate_covers_range_and_non_finite() {
        assert_eq!(clamp_rate(80.0), 100.0);
        assert_eq!(clamp_rate(100.0), 100.0);
        assert_eq!(clamp_rate(180.0), 180.0);
        assert_eq!(clamp_rate(400.0), 400.0);
        assert_eq!(clamp_rate(500.0), 400.0);
        assert_eq!(clamp_rate(f64::NAN), DEFAULT_RATE);
        assert_eq!(clamp_rate(f64::INFINITY), DEFAULT_RATE);
    }

    #[test]
    fn backend_pref_parse_supports_config_values_and_aliases() {
        assert_eq!(BackendPref::parse("auto").unwrap(), BackendPref::Auto);
        assert_eq!(BackendPref::parse(" SAY ").unwrap(), BackendPref::Say);
        assert_eq!(BackendPref::parse("sapi").unwrap(), BackendPref::Sapi);
        assert_eq!(BackendPref::parse("spd").unwrap(), BackendPref::SpdSay);
        assert_eq!(BackendPref::parse("spd-say").unwrap(), BackendPref::SpdSay);
        assert_eq!(BackendPref::parse("mock").unwrap(), BackendPref::Mock);
        assert_eq!(BackendPref::parse("espeak-ng").unwrap(), BackendPref::Espeak);
        assert_eq!(BackendPref::parse("").unwrap(), BackendPref::Auto);
        assert!(BackendPref::parse("unknown").is_err());
        assert_eq!(BackendPref::SpdSay.as_str(), "spd");
        assert_eq!("mock".parse::<BackendPref>().unwrap(), BackendPref::Mock);
    }

    #[test]
    fn backend_pref_serde_matches_config_values() {
        assert_eq!(serde_json::to_string(&BackendPref::Auto).unwrap(), "\"auto\"");
        assert_eq!(serde_json::to_string(&BackendPref::SpdSay).unwrap(), "\"spd\"");
        let p: BackendPref = serde_json::from_str("\"spd\"").unwrap();
        assert_eq!(p, BackendPref::SpdSay);
        let p: BackendPref = serde_json::from_str("\"spd_say\"").unwrap();
        assert_eq!(p, BackendPref::SpdSay);
    }

    #[test]
    fn speak_options_default_and_serde() {
        let d = SpeakOptions::default();
        assert_eq!(d.voice, None);
        assert_eq!(d.rate, DEFAULT_RATE);
        assert_eq!(d.volume, None);

        let from_empty: SpeakOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(from_empty, d);

        let from_json: SpeakOptions =
            serde_json::from_str(r#"{"voice":"Tingting","rate":220.0,"volume":0.8}"#).unwrap();
        assert_eq!(from_json.voice_id(), Some("Tingting"));
        assert_eq!(from_json.rate, 220.0);
        assert_eq!(from_json.volume, Some(0.8));

        let blank = SpeakOptions {
            voice: Some("   ".into()),
            ..Default::default()
        };
        assert_eq!(blank.voice_id(), None);
    }

    #[test]
    fn tts_state_and_status_serde_shape() {
        assert_eq!(serde_json::to_string(&TtsState::Idle).unwrap(), "\"idle\"");
        assert_eq!(serde_json::to_string(&TtsState::Speaking).unwrap(), "\"speaking\"");
        assert_eq!(serde_json::to_string(&TtsState::Paused).unwrap(), "\"paused\"");

        let idle = TtsStatus::idle();
        let value = serde_json::to_value(&idle).unwrap();
        assert_eq!(value["state"], "idle");
        assert_eq!(value["index"], 0);
        assert_eq!(value["total"], 0);
        assert!(value.get("chapter_index").is_none());
        assert!(value.get("book_id").is_none());

        // 反序列化允许缺省可选字段。
        let parsed: TtsStatus = serde_json::from_str(r#"{"state":"paused"}"#).unwrap();
        assert_eq!(parsed.state, TtsState::Paused);
        assert_eq!(parsed.total, 0);
    }

    #[test]
    fn tts_item_roundtrip() {
        let item = TtsItem::new(12, "第十二章", "正文");
        let json = serde_json::to_string(&item).unwrap();
        let back: TtsItem = serde_json::from_str(&json).unwrap();
        assert_eq!(back, item);
        let minimal: TtsItem = serde_json::from_str(r#"{"chapter_index":3}"#).unwrap();
        assert_eq!(minimal.title, "");
        assert_eq!(minimal.text, "");
    }
}

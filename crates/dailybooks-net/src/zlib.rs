//! Z-Library 客户端（纯 HTTP，`reqwest` blocking + 手动 Cookie 会话）。
//!
//! 行为对齐旧实现 `backend/app/services/zlib_client.py`：
//! - 登录：GET `/login` 读出 `#loginForm`（含隐藏字段与提交按钮），POST 表单，
//!   确认拿到 `remix_userkey` Cookie / 跳到 `/profile`；
//! - 搜索：GET `/s/{关键词}?`，解析 `<z-bookcard>` 卡片（属性 + `slot=title/author`）；
//! - 额度：GET `/users/downloads`，解析 `.dstats-info .d-count`（`已用 / 上限`）与 `.d-reset`；
//! - 下载：搜索挑最优版本 → 打开详情页找 `/dl/{token}` → 带 Cookie 下载 → 落盘。
//!
//! 旧实现依赖 Playwright，是因为网页端把下载令牌交给前端 JS 生成；移植后改为纯
//! HTTP 解析，并保留多候选选择器与兜底解析，方便本地 mock 测试与页面改版。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder};
use reqwest::blocking::Client;
use reqwest::header::{
    HeaderMap, ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE,
};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::door;

// ------------------------------------------------------------------ 常量

/// 默认入口（没有发现结果时兜底）。
pub const DEFAULT_BASE: &str = "https://z-lib.by";
/// Magic Email 收件人（供上层邮件模块使用）。
pub const MAGIC_EMAIL: &str = "blackbox@z-library.so";

/// 内置格式优先级：epub 最优，其余按可读性递降。
pub const FORMAT_ORDER: &[&str] = &["epub", "azw3", "mobi", "pdf", "fb2", "rtf", "docx", "txt"];

// v3.8 AC11：单次请求的超时收短。入口被拦截或连不上时，以前每个请求要干等 60 秒，
// 换 3 个备用入口再加重新探测，用户会盯着转圈好几分钟。
const LOGIN_TIMEOUT: f64 = 20.0;
const SEARCH_TIMEOUT: f64 = 20.0;
const DETAIL_TIMEOUT: f64 = 20.0;
const DOWNLOAD_TIMEOUT: f64 = 300.0;
const QUOTA_TIMEOUT: f64 = 30.0;
const MAX_REDIRECTS: usize = 10;
/// 单次请求里最多解几次「浏览器检查」挑战，防止死循环。
const MAX_CHALLENGE_SOLVES: usize = 2;

// ------------------------------------------------------------------ 错误类型

/// 网络/解析错误；消息一律是中文说明。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NetError {
    #[error("网络请求失败：{0}")]
    Network(String),
    #[error("服务返回 HTTP {status}：{message}")]
    HttpStatus { status: u16, message: String },
    #[error("页面解析失败：{0}")]
    Parse(String),
    #[error("登录 Z-Library 失败：{0}")]
    Login(String),
    #[error("Z-Library 登录已失效，请重新登录")]
    NotLoggedIn,
    #[error("搜索被拦截：{0}")]
    Blocked(String),
    #[error("下载失败：{0}")]
    Download(String),
    #[error("文件写入失败：{0}")]
    Io(String),
    #[error("配置错误：{0}")]
    Config(String),
    #[error("{0}")]
    Other(String),
}

impl From<std::io::Error> for NetError {
    fn from(err: std::io::Error) -> Self {
        NetError::Io(truncate_chars(err.to_string().trim(), 160))
    }
}

// ------------------------------------------------------------------ 数据模型

/// Z-Library 账号与入口。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct ZlibCredentials {
    pub base: String,
    pub email: String,
    pub password: String,
}

impl ZlibCredentials {
    pub fn new(
        base: impl Into<String>,
        email: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self {
            base: base.into(),
            email: email.into(),
            password: password.into(),
        }
    }
}

/// 今日下载额度。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct Quota {
    pub used: i64,
    pub limit: i64,
    pub remaining: i64,
    pub reset_text: String,
    pub checked_at: String,
}

impl Quota {
    /// 空额度（读取失败时的零值）。
    pub fn empty() -> Self {
        Self::default()
    }
}

/// 登录结果。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct LoginResult {
    /// 实际使用的入口（不带末尾斜杠）。
    pub address: String,
    /// 登录邮箱。
    pub email: String,
    /// 登录后读到的今日额度；读不到时为零值。
    pub quota: Quota,
    /// 登录后会话里的 Cookie（name -> value）。
    pub cookies: HashMap<String, String>,
}

/// 单本书的下载结果（成功或失败都带完整字段，方便上层写历史）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct DownloadResult {
    pub ok: bool,
    pub title: String,
    pub author: String,
    pub ext: String,
    pub rating: f64,
    pub file: String,
    pub size: u64,
    pub error: String,
    pub seconds: f64,
}

// ------------------------------------------------------------------ 小工具

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn short_reqwest_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        return "连接超时".to_string();
    }
    if err.is_connect() {
        return format!("连接失败：{}", truncate_chars(err.to_string().trim(), 100));
    }
    let text = truncate_chars(err.to_string().trim(), 160);
    if text.is_empty() {
        "请求失败".to_string()
    } else {
        text
    }
}

fn timeout_duration(secs: f64) -> Duration {
    let value = if secs.is_finite() && secs > 0.0 {
        secs.max(0.1)
    } else {
        30.0
    };
    Duration::from_secs_f64(value)
}

fn elapsed_seconds(started: Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 10.0).round() / 10.0
}

fn header_str(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string()
}

fn clean_client_base(base: &str) -> String {
    let raw = base.trim();
    if raw.is_empty() {
        return String::new();
    }
    let raw = raw.trim_end_matches('/');
    if raw.contains("://") {
        return raw.to_string();
    }
    let normalised = door::normalise_base(raw);
    if normalised.is_empty() {
        format!("https://{raw}")
    } else {
        normalised
    }
}

fn clean_format_item(value: &str) -> Option<String> {
    let raw = value.trim();
    if raw.is_empty() {
        return None;
    }
    let cleaned = raw.trim_start_matches('.').to_ascii_lowercase();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

// ------------------------------------------------------------------ 格式优先级

/// 内置格式顺序（字符串形式）。
pub fn default_format_priority() -> Vec<String> {
    FORMAT_ORDER.iter().map(|x| x.to_string()).collect()
}

/// 计算生效的格式优先级：去掉禁用格式；全空时退回内置顺序（再全禁用时用完整内置顺序）。
pub fn format_priority(order: &[String], disabled: &[String]) -> Vec<String> {
    let disabled_clean: Vec<String> = disabled
        .iter()
        .filter_map(|item| clean_format_item(item))
        .collect();
    let clean: Vec<String> = order
        .iter()
        .filter_map(|item| clean_format_item(item))
        .filter(|item| !disabled_clean.contains(item))
        .collect();
    if !clean.is_empty() {
        return clean;
    }
    let fallback: Vec<String> = FORMAT_ORDER
        .iter()
        .map(|x| x.to_string())
        .filter(|item| !disabled_clean.contains(item))
        .collect();
    if !fallback.is_empty() {
        fallback
    } else {
        default_format_priority()
    }
}

fn card_str<'a>(card: &'a Value, key: &str) -> &'a str {
    card.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn card_href(card: &Value) -> Option<&str> {
    for key in ["href", "url"] {
        if let Some(value) = card.get(key).and_then(|v| v.as_str()) {
            if !value.trim().is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// 解析以数字开头的字符串（对齐 JS `parseFloat` 的常见形态，如 `"4.8/5"` -> 4.8）。
fn parse_number_prefix(text: &str) -> f64 {
    static NUM_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?").expect("NUM_RE 编译失败")
    });
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    NUM_RE
        .find(trimmed)
        .and_then(|m| m.as_str().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
}

fn card_rating(card: &Value) -> f64 {
    match card.get("rating") {
        Some(Value::Number(n)) => n.as_f64().filter(|v| v.is_finite()).unwrap_or(0.0),
        Some(Value::String(s)) => parse_number_prefix(s),
        _ => 0.0,
    }
}

fn card_extension(card: &Value) -> String {
    card_str(card, "extension")
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
}

fn card_score(card: &Value, rank: &HashMap<String, i64>) -> f64 {
    let ext = card_extension(card);
    let fmt_score = *rank.get(&ext).unwrap_or(&0) as f64 * 8.0;
    let rating = card_rating(card).min(5.0);
    let language = card_str(card, "language").trim().to_ascii_lowercase();
    let lang_bonus = if matches!(language.as_str(), "chinese" | "zh" | "中文") {
        6.0
    } else {
        0.0
    };
    fmt_score + rating * 10.0 + lang_bonus
}

fn is_usable_card(card: &Value) -> bool {
    !card_str(card, "title").is_empty() && card_href(card).is_some()
}

fn best_first<'a>(cards: &[&'a Value], rank: &HashMap<String, i64>) -> Option<&'a Value> {
    let mut best: Option<(&'a Value, f64)> = None;
    for card in cards {
        let score = card_score(card, rank);
        match best {
            Some((_, best_score)) if score <= best_score => {}
            _ => best = Some((card, score)),
        }
    }
    best.map(|(card, _)| card)
}

/// 在给定顺序与禁用列表下挑「最符合」的版本。
///
/// 规则与旧实现一致：按格式优先级筛格式，只在优先级最高的那一种格式里选；
/// 同格式内按评分、中文优先排序。`prefer` 指定的格式会临时提到最前。
pub fn pick_best_with_order(
    cards: &[Value],
    prefer: Option<&str>,
    order: &[String],
    disabled: &[String],
) -> Option<Value> {
    let usable: Vec<&Value> = cards.iter().filter(|card| is_usable_card(card)).collect();
    if usable.is_empty() {
        return None;
    }

    let mut order = format_priority(order, disabled);
    if let Some(prefer) = prefer {
        if let Some(prefer) = clean_format_item(prefer) {
            let mut next = vec![prefer.clone()];
            next.extend(order.into_iter().filter(|item| item != &prefer));
            order = next;
        }
    }
    if order.is_empty() {
        order = default_format_priority();
    }

    let mut rank: HashMap<String, i64> = HashMap::new();
    for (idx, ext) in order.iter().enumerate() {
        rank.insert(ext.clone(), order.len() as i64 - idx as i64);
    }

    for ext in &order {
        let bucket: Vec<&Value> = usable
            .iter()
            .copied()
            .filter(|card| &card_extension(card) == ext)
            .collect();
        if !bucket.is_empty() {
            return best_first(&bucket, &rank).cloned();
        }
    }
    best_first(&usable, &rank).cloned()
}

/// 挑最符合的版本（使用内置格式顺序 + 自定义 `prefer` / 禁用列表）。
///
/// `prefer` 既可以传 `Some("epub")`，也可以直接传 `"epub"` 或 `None`。
pub fn pick_best<'a, P: Into<Option<&'a str>>>(
    cards: &[Value],
    prefer: P,
    disabled: &[String],
) -> Option<Value> {
    pick_best_with_order(cards, prefer.into(), &[], disabled)
}

// ------------------------------------------------------------------ HTML 小工具

fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        if bytes[i] == b'&' {
            if let Some(rel) = input[i..].find(';') {
                if rel > 1 && rel <= 12 {
                    let entity = &input[i + 1..i + rel];
                    let lower = entity.to_ascii_lowercase();
                    let decoded: Option<String> = match lower.as_str() {
                        "amp" => Some("&".to_string()),
                        "lt" => Some("<".to_string()),
                        "gt" => Some(">".to_string()),
                        "quot" => Some("\"".to_string()),
                        "apos" | "#39" => Some("'".to_string()),
                        "nbsp" => Some(" ".to_string()),
                        other if other.starts_with("#x") => u32::from_str_radix(&other[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string()),
                        other if other.starts_with('#') => other[1..]
                            .parse::<u32>()
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string()),
                        _ => None,
                    };
                    if let Some(text) = decoded {
                        out.push_str(&text);
                        i += rel + 1;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_tags_text(html: &str) -> String {
    static BLOCK_RE: LazyLock<Regex> = LazyLock::new(|| {
        RegexBuilder::new(
            r"</?(?:br|div|p|li|ul|ol|tr|td|th|h[1-6]|section|article|header|footer)\b[^>]*>",
        )
        .case_insensitive(true)
        .build()
        .expect("BLOCK_RE 编译失败")
    });
    static TAG_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").expect("TAG_RE 编译失败"));
    let spaced = BLOCK_RE.replace_all(html, " ");
    let stripped = TAG_RE.replace_all(&spaced, "");
    let decoded = decode_html_entities(&stripped);
    collapse_whitespace(&decoded)
}

/// 解析一个标签里的属性：键一律小写，值做 HTML 实体解码。
fn parse_attrs(tag_attrs: &str) -> HashMap<String, String> {
    static ATTR_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?is)([a-zA-Z_:][-a-zA-Z0-9_:.]*)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'<>`]+))"#,
        )
        .expect("ATTR_RE 编译失败")
    });
    let mut attrs: HashMap<String, String> = HashMap::new();
    for cap in ATTR_RE.captures_iter(tag_attrs) {
        let Some(name) = cap.get(1) else { continue };
        let value = cap
            .get(2)
            .or_else(|| cap.get(3))
            .or_else(|| cap.get(4))
            .map(|m| m.as_str())
            .unwrap_or("");
        attrs.insert(
            name.as_str().to_ascii_lowercase(),
            decode_html_entities(value),
        );
    }
    attrs
}

fn attr_first(attrs: &HashMap<String, String>, keys: &[&str]) -> String {
    for key in keys {
        if let Some(value) = attrs.get(*key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

/// 找某个属性等于指定值的元素，返回其内部纯文本（多候选里第一个非空的）。
fn first_element_text_by_attr(html: &str, attr: &str, value: &str) -> Option<String> {
    static OPEN_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<([a-zA-Z][a-zA-Z0-9:-]*)\b((?:[^>"']|"[^"]*"|'[^']*')*)>"#)
            .expect("OPEN_TAG_RE 编译失败")
    });
    let attr = attr.trim().to_ascii_lowercase();
    for cap in OPEN_TAG_RE.captures_iter(html) {
        let attrs = parse_attrs(cap.get(2).map(|m| m.as_str()).unwrap_or(""));
        let matches = attrs
            .get(&attr)
            .map(|v| v.trim().eq_ignore_ascii_case(value.trim()))
            .unwrap_or(false);
        if !matches {
            continue;
        }
        let tag = cap
            .get(1)
            .map(|m| m.as_str().to_ascii_lowercase())
            .unwrap_or_default();
        let Some(whole) = cap.get(0) else { continue };
        if tag.is_empty() {
            continue;
        }
        // 自闭合元素没有内部文本
        let attrs_text = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        if attrs_text.trim_end().ends_with('/')
            || matches!(
                tag.as_str(),
                "input" | "img" | "br" | "meta" | "link" | "hr"
            )
        {
            continue;
        }
        let inner = inner_html_after(html, whole.end(), &tag);
        let text = strip_tags_text(&inner);
        if !text.is_empty() {
            return Some(text);
        }
    }
    None
}

/// 找 class 里包含某个词的元素，返回其内部纯文本。
fn elements_text_by_class(html: &str, token: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let open_re =
        Regex::new(r#"(?is)<([a-zA-Z][a-zA-Z0-9:-]*)\b((?:[^>"']|"[^"]*"|'[^']*')*)>"#).ok();
    let Some(open_re) = open_re else {
        return out;
    };
    for cap in open_re.captures_iter(html) {
        let Some(attrs_text) = cap.get(2) else {
            continue;
        };
        let attrs = parse_attrs(attrs_text.as_str());
        let Some(class_value) = attrs.get("class") else {
            continue;
        };
        let matched = class_value
            .split_whitespace()
            .any(|part| part.eq_ignore_ascii_case(token));
        if !matched {
            continue;
        }
        let Some(tag_match) = cap.get(1) else {
            continue;
        };
        let tag = tag_match.as_str().to_ascii_lowercase();
        let whole = cap.get(0).unwrap();
        let self_closing = attrs_text.as_str().trim_end().ends_with('/')
            || matches!(
                tag.as_str(),
                "input" | "img" | "br" | "meta" | "link" | "hr"
            );
        let inner = if self_closing {
            String::new()
        } else {
            inner_html_after(html, whole.end(), &tag)
        };
        out.push(strip_tags_text(&inner));
    }
    out
}

/// 取 `content_start` 之后、与给定标签配对的 `</tag>` 之前的内部 HTML。
fn inner_html_after(html: &str, content_start: usize, tag: &str) -> String {
    if content_start >= html.len() {
        return String::new();
    }
    let tag_esc = regex::escape(tag);
    let pattern = format!(r#"(?is)<(/?)\s*{tag_esc}\b((?:[^>"']|"[^"]*"|'[^']*')*)>"#);
    let Ok(re) = Regex::new(&pattern) else {
        return String::new();
    };
    let rest = &html[content_start..];
    let mut depth = 1usize;
    for cap in re.captures_iter(rest) {
        let closing = cap.get(1).map(|m| m.as_str() == "/").unwrap_or(false);
        let attrs = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        let self_closing = attrs.trim_end().ends_with('/');
        if closing {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                let end = cap.get(0).map(|m| m.start()).unwrap_or(rest.len());
                return rest[..end].to_string();
            }
        } else if !self_closing {
            depth += 1;
        }
    }
    rest.to_string()
}

fn html_has_login_form(html: &str) -> bool {
    static LOGIN_ID_RE: LazyLock<Regex> = LazyLock::new(|| {
        RegexBuilder::new(r#"id\s*=\s*["']?loginForm(?:\b|["'\s>])"#)
            .case_insensitive(true)
            .build()
            .expect("LOGIN_ID_RE 编译失败")
    });
    if LOGIN_ID_RE.is_match(html) {
        return true;
    }
    static PASSWORD_INPUT_RE: LazyLock<Regex> = LazyLock::new(|| {
        RegexBuilder::new(r#"<input\b[^>]*\btype\s*=\s*["']?password\b"#)
            .case_insensitive(true)
            .build()
            .expect("PASSWORD_INPUT_RE 编译失败")
    });
    PASSWORD_INPUT_RE.is_match(html)
}

/// 登录遇到 403/503（Cloudflare 人机验证）时的中文原因。
fn login_blocked_error(status: u16) -> NetError {
    NetError::Blocked(format!(
        "当前入口被人机验证拦截（HTTP {status}），请先获取最新网址或换入口"
    ))
}

fn looks_blocked(html: &str) -> bool {
    let lowered = html.to_lowercase();
    [
        "just a moment",
        "checking your browser",
        "cf-chl",
        "attention required",
        "captcha",
        "hcaptcha",
        "人机验证",
        "安全验证",
        "verify you are human",
    ]
    .iter()
    .any(|marker| lowered.contains(marker))
}

// ------------------------------------------------------------------ 浏览器检查挑战（HTTP 503）

/// 503 响应是不是「Checking your browser ...」的算力挑战页。
///
/// Z-Library 的防护（DiamWall）对不执行网页脚本的客户端统一返回 503：
/// 页面里的脚本要求算出 `sha1(c + i)` 某两位等于固定值，然后把答案写进
/// `c_token` Cookie、把耗时写进 `c_time` Cookie 再刷新。这里按同样的规则
/// 解析题目并与网页脚本算出一致的答案。
fn is_browser_check(html: &str) -> bool {
    html.contains("Checking your browser")
}

/// 解出挑战答案：返回 `(Cookie 名, Cookie 值, c_time)`；解析不了或找不到答案返回 `None`。
///
/// `elapsed` 是从发出请求到拿到挑战页所用的时间，网页脚本写进 `c_time` 的也是这个耗时（秒）。
fn solve_browser_check(html: &str, elapsed: Duration) -> Option<(String, String, String)> {
    static ARRAY_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"const\s+([A-Za-z0-9_$]+)\s*=\s*\[([^\]]*)\]").expect("ARRAY_RE 编译失败")
    });
    static ITEM_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"'([^']*)'").expect("ITEM_RE 编译失败"));
    static HEX_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9A-Fa-f]{16,}$").expect("HEX_RE 编译失败"));

    let caps = ARRAY_RE.captures(html)?;
    let name = caps.get(1)?.as_str();
    let mut items: Vec<String> = ITEM_RE
        .captures_iter(caps.get(2)?.as_str())
        .filter_map(|m| m.get(1).map(|v| v.as_str().to_string()))
        .collect();
    if items.is_empty() {
        return None;
    }

    // 混淆数组：脚本建好后左转 `(<数组名>, 次数)` 指定的次数，再按转过之后的顺序取用。
    let rot_re = Regex::new(&format!(
        r"\(\s*{}\s*,\s*(0x[0-9A-Fa-f]+|\d+)\s*\)",
        regex::escape(name)
    ))
    .ok()?;
    let rot = rot_re
        .captures(html)
        .and_then(|c| c.get(1))
        .and_then(|m| {
            let raw = m.as_str();
            match raw.strip_prefix("0x") {
                Some(hex) => usize::from_str_radix(hex, 16).ok(),
                None => raw.parse::<usize>().ok(),
            }
        })
        .unwrap_or(0);
    if rot > 0 {
        let k = rot % items.len();
        items.rotate_left(k);
    }

    // 转过之后：一个像「c_token=」的 Cookie 名前缀、一个 32 位十六进制串（题目 `c`）。
    let prefix = items
        .iter()
        .find(|s| {
            s.len() > 1
                && s.ends_with('=')
                && s.chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '=')
        })?
        .clone();
    let cookie_name = prefix.trim_end_matches('=').to_string();
    let c = items.iter().find(|s| HEX_RE.is_match(s))?.clone();
    // 目标位置取自题目首字符的十六进制值（脚本里是 parseInt('0x' + c[0])）。
    let n1 = usize::from_str_radix(&c[..1], 16).ok()?;
    if n1 + 1 >= 20 {
        return None;
    }

    let mut i: u64 = 0;
    while i < 5_000_000 {
        let input = format!("{c}{i}");
        let digest =
            ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, input.as_bytes());
        let bytes = digest.as_ref();
        if bytes[n1] == 0xB0 && bytes[n1 + 1] == 0x0B {
            let secs = elapsed.as_secs_f64().max(0.001);
            return Some((cookie_name, format!("{c}{i}"), format!("{secs:.3}")));
        }
        i += 1;
    }
    None
}

// ------------------------------------------------------------------ 登录表单解析

struct LoginForm {
    action: String,
    fields: Vec<(String, String)>,
    had_form: bool,
}

fn collect_form_fields(form_html: &str) -> (Vec<String>, Vec<(String, String)>) {
    static INPUT_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<input\b((?:[^>"']|"[^"]*"|'[^']*')*)/?>"#).expect("INPUT_RE 编译失败")
    });
    static BUTTON_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<button\b((?:[^>"']|"[^"]*"|'[^']*')*)>(.*?)</button\s*>"#)
            .expect("BUTTON_RE 编译失败")
    });

    let mut names: Vec<String> = Vec::new();
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut submit_field: Option<(String, String)> = None;

    for cap in INPUT_RE.captures_iter(form_html) {
        let attrs = parse_attrs(cap.get(1).map(|m| m.as_str()).unwrap_or(""));
        let name = attrs
            .get("name")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        names.push(name.clone());
        let kind = attrs
            .get("type")
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_else(|| "text".to_string());
        let value = attrs.get("value").cloned().unwrap_or_default();
        match kind.as_str() {
            "hidden" => fields.push((name, value)),
            "submit" => {
                if submit_field.is_none() {
                    submit_field = Some((
                        name,
                        if value.is_empty() {
                            "Login".into()
                        } else {
                            value
                        },
                    ));
                }
            }
            _ => {
                // 其他可见输入（email/password）由调用方填值；checkbox 等不提交。
            }
        }
    }

    for cap in BUTTON_RE.captures_iter(form_html) {
        let attrs = parse_attrs(cap.get(1).map(|m| m.as_str()).unwrap_or(""));
        let kind = attrs
            .get("type")
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_else(|| "submit".to_string());
        if kind != "submit" {
            continue;
        }
        if let Some(name) = attrs.get("name").map(|s| s.trim().to_string()) {
            if name.is_empty() {
                continue;
            }
            let text = cap
                .get(2)
                .map(|m| strip_tags_text(m.as_str()))
                .unwrap_or_default();
            let value = attrs
                .get("value")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if text.is_empty() {
                        "Login".into()
                    } else {
                        text
                    }
                });
            if submit_field.is_none() || name.eq_ignore_ascii_case("submit") {
                submit_field = Some((name, value));
            }
        }
    }

    if let Some((name, value)) = submit_field {
        if !fields.iter().any(|(key, _)| key == &name) {
            fields.push((name, value));
        }
    }
    (names, fields)
}

fn extract_login_form(html: &str) -> Option<LoginForm> {
    static FORM_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<form\b((?:[^>"']|"[^"]*"|'[^']*')*)>(.*?)</form\s*>"#)
            .expect("FORM_RE 编译失败")
    });

    let mut best: Option<(i32, LoginForm)> = None;
    for cap in FORM_RE.captures_iter(html) {
        let attrs_text = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let inner = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        let attrs = parse_attrs(attrs_text);
        let (names, fields) = collect_form_fields(inner);
        let lowered_names: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
        let has_email = lowered_names.iter().any(|n| n == "email");
        let has_password = lowered_names.iter().any(|n| n.contains("password"));
        let id_class = format!(
            "{} {}",
            attrs.get("id").map(|s| s.as_str()).unwrap_or(""),
            attrs.get("class").map(|s| s.as_str()).unwrap_or("")
        )
        .to_ascii_lowercase();
        let action = attrs
            .get("action")
            .cloned()
            .unwrap_or_default()
            .trim()
            .to_string();
        let action_lower = action.to_ascii_lowercase();

        let mut score = 0i32;
        if has_email && has_password {
            score += 10;
        } else if has_password {
            score += 4;
        }
        if id_class.contains("login") {
            score += 6;
        }
        if action_lower.contains("login") {
            score += 4;
        }
        if score < 4 {
            continue;
        }
        let candidate = LoginForm {
            action,
            fields: fields.clone(),
            had_form: true,
        };
        let replace = match &best {
            None => true,
            Some((best_score, _)) => score > *best_score,
        };
        if replace {
            best = Some((score, candidate));
        }
    }

    if let Some((_, form)) = best {
        return Some(form);
    }

    // 页面不是标准 <form> 时，至少把全局隐藏字段（CSRF 等）带上。
    let (_, fields) = collect_form_fields(html);
    let hidden: Vec<(String, String)> = fields
        .into_iter()
        .filter(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            lower.contains("token") || lower.contains("csrf") || lower.contains("authenticity")
        })
        .collect();
    if hidden.is_empty() {
        None
    } else {
        Some(LoginForm {
            action: String::new(),
            fields: hidden,
            had_form: false,
        })
    }
}

// ------------------------------------------------------------------ 搜索卡片解析

fn first_anchor_href(inner: &str) -> String {
    static ANCHOR_HREF_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<a\b((?:[^>"']|"[^"]*"|'[^']*')*)"#).expect("ANCHOR_HREF_RE 编译失败")
    });
    let mut first = String::new();
    for cap in ANCHOR_HREF_RE.captures_iter(inner) {
        let attrs = parse_attrs(cap.get(1).map(|m| m.as_str()).unwrap_or(""));
        let href = attrs.get("href").map(|s| s.as_str()).unwrap_or("").trim();
        if href.is_empty() {
            continue;
        }
        if href.contains("/book/") {
            return href.to_string();
        }
        if first.is_empty() {
            first = href.to_string();
        }
    }
    first
}

fn build_card(attrs: &HashMap<String, String>, inner: &str) -> Option<Value> {
    let mut title = String::new();
    for slot in ["title"] {
        if let Some(text) = first_element_text_by_attr(inner, "slot", slot) {
            title = text;
            break;
        }
    }
    if title.is_empty() {
        for class_name in ["book-title", "title", "bookTitle"] {
            if let Some(text) = elements_text_by_class(inner, class_name)
                .into_iter()
                .find(|t| !t.is_empty())
            {
                title = text;
                break;
            }
        }
    }
    if title.is_empty() {
        title = attr_first(attrs, &["title", "data-title"]);
    }
    if title.is_empty() {
        title = first_element_text_by_attr(inner, "itemprop", "name").unwrap_or_default();
    }

    let mut author = String::new();
    for slot in ["author"] {
        if let Some(text) = first_element_text_by_attr(inner, "slot", slot) {
            author = text;
            break;
        }
    }
    if author.is_empty() {
        for class_name in ["book-author", "author", "bookAuthor"] {
            if let Some(text) = elements_text_by_class(inner, class_name)
                .into_iter()
                .find(|t| !t.is_empty())
            {
                author = text;
                break;
            }
        }
    }
    if author.is_empty() {
        author = attr_first(attrs, &["author", "data-author"]);
    }

    let mut href = attr_first(attrs, &["href", "data-href", "url", "data-url"]);
    if href.is_empty() {
        href = first_anchor_href(inner);
    }

    let mut extension = attr_first(
        attrs,
        &[
            "extension",
            "ext",
            "data-extension",
            "filetype",
            "file-type",
        ],
    );
    if extension.is_empty() {
        for class_name in ["book-type", "extension", "filetype", "book-format"] {
            if let Some(text) = elements_text_by_class(inner, class_name)
                .into_iter()
                .find(|t| !t.is_empty())
            {
                extension = text;
                break;
            }
        }
    }
    let extension = extension
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();

    let rating = {
        let attr = attr_first(attrs, &["rating", "data-rating"]);
        if !attr.is_empty() {
            parse_number_prefix(&attr)
        } else {
            elements_text_by_class(inner, "rating")
                .into_iter()
                .find(|t| !t.trim().is_empty())
                .map(|t| parse_number_prefix(&t))
                .unwrap_or(0.0)
        }
    };

    let mut language = attr_first(attrs, &["language", "lang", "data-language"]);
    if language.is_empty() {
        for class_name in ["language", "book-language"] {
            if let Some(text) = elements_text_by_class(inner, class_name)
                .into_iter()
                .find(|t| !t.is_empty())
            {
                language = text;
                break;
            }
        }
    }
    let language = language.trim().to_ascii_lowercase();

    let year = attr_first(attrs, &["year", "data-year"]);
    let publisher = attr_first(attrs, &["publisher", "data-publisher"]);
    let filesize = attr_first(attrs, &["filesize", "file-size", "data-filesize"]);

    if title.is_empty() && href.is_empty() {
        return None;
    }

    Some(json!({
        "title": title,
        "author": author,
        "extension": extension,
        "rating": rating,
        "language": language,
        "year": year,
        "publisher": publisher,
        "filesize": filesize,
        "cover": first_cover_src(inner),
        "href": href,
        "url": href,
        "book_id": card_book_id(attrs, &href),
    }))
}

/// 解析搜索结果页里的书籍卡片（`<z-bookcard>`，兼容自闭合、属性顺序变化、
/// `slot=title/author` 与 class 兜底；没有卡片元素时退化到 `/book/` 链接）。
pub fn parse_search_cards(html: &str) -> Vec<Value> {
    static OPEN_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<z-bookcard\b((?:[^>"']|"[^"]*"|'[^']*')*)>"#)
            .expect("ZBOOKCARD_OPEN_RE 编译失败")
    });
    static CLOSE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?is)</z-bookcard\s*>").expect("ZBOOKCARD_CLOSE_RE 编译失败")
    });

    let mut cards: Vec<Value> = Vec::new();
    let mut pos = 0usize;
    while pos < html.len() {
        let Some(cap) = OPEN_RE.captures_at(html, pos) else {
            break;
        };
        let whole = cap.get(0).unwrap();
        let attrs_text = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let attrs = parse_attrs(attrs_text);
        let inner_start = whole.end();
        let self_closing = attrs_text.trim_end().ends_with('/');
        let (inner, next_pos) = if self_closing {
            ("", whole.end())
        } else {
            match CLOSE_RE.find_at(html, inner_start) {
                Some(close) => (&html[inner_start..close.start()], close.end()),
                None => (&html[inner_start..], html.len()),
            }
        };
        if let Some(card) = build_card(&attrs, inner) {
            // 模板占位卡片（`${book.title}`）不是书，丢弃。
            if !is_template_card(&card) {
                cards.push(card);
            }
        }
        pos = next_pos.max(whole.end());
    }

    if !cards.is_empty() {
        return cards;
    }

    // 兜底：旧标记/极简页面只有 <a href="/book/...">标题</a>。
    static FALLBACK_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<a\b((?:[^>"']|"[^"]*"|'[^']*')*)>(.*?)</a\s*>"#)
            .expect("FALLBACK_RE 编译失败")
    });
    let mut seen: HashSet<String> = HashSet::new();
    for cap in FALLBACK_RE.captures_iter(html) {
        let attrs = parse_attrs(cap.get(1).map(|m| m.as_str()).unwrap_or(""));
        let href = attrs
            .get("href")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if !href.contains("/book/") {
            continue;
        }
        let mut title = strip_tags_text(cap.get(2).map(|m| m.as_str()).unwrap_or(""));
        if title.is_empty() {
            title = attr_first(&attrs, &["title", "data-title"]);
        }
        if title.is_empty() {
            continue;
        }
        if !seen.insert(href.clone()) {
            continue;
        }
        cards.push(json!({
            "title": title,
            "author": "",
            "extension": "",
            "rating": 0.0,
            "language": "",
            "year": "",
            "publisher": "",
            "filesize": "",
            "href": href,
            "url": href,
        }));
    }
    cards
}

/// 标题是否含中文；没有语言字段的来源（Z-Recommend / 热门）用它猜语言。
pub fn guess_language(title: &str) -> &'static str {
    if title
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
    {
        "chinese"
    } else {
        "english"
    }
}

/// 标题里含汉字：这类书即便页面写的 `language` 是 `english` 也不该被覆盖
/// （v3.5 AC1：`13.67` 这类纯数字/符号书名靠标题猜语言更准）。
pub fn title_has_chinese(title: &str) -> bool {
    title
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// 模板未渲染的占位卡片：Z-Library 偶发把 `${book.title}` 这类模板串当成一本书返回。
///
/// 判定：标题含 `${`（模板标记），或 `book_id` 为空且标题以 `${` 开头。
pub fn is_template_card(card: &Value) -> bool {
    template_card(&card_text(card, "title"), &card_text(card, "book_id"))
}

/// [`is_template_card`] 的字段级版本（解析过程中逐字段判定时用）。
pub fn template_card(title: &str, book_id: &str) -> bool {
    let title = title.trim();
    if title.contains("${") {
        return true;
    }
    book_id.trim().is_empty() && title.starts_with("${")
}

fn card_text(card: &Value, key: &str) -> String {
    card.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// 从首页 HTML 里取 Z-Recommend 的种子书 id（`/users/zrecommended#id,id,...`）。
pub fn parse_zrecommend_seed_ids(html: &str) -> Vec<String> {
    static IDS_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"/users/zrecommended#([0-9,]+)").expect("ZREC_IDS_RE 编译失败")
    });
    IDS_RE
        .captures(html)
        .map(|c| {
            c[1].split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// 从一段 HTML 里取第一张封面图的 `src`：跳过装饰图（`.svg`），只认
/// `cdn-zlib` / `covers` 的地址；取不到返回空串（不编造）。
fn first_cover_src(inner: &str) -> String {
    static IMG_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<img\b[^>]*\bsrc\s*=\s*"([^"]+)""#).expect("ZCOVER_IMG_RE 编译失败")
    });
    IMG_RE
        .captures_iter(inner)
        .filter_map(|c| c.get(1).map(|m| m.as_str().trim().to_string()))
        .filter(|src| !src.to_ascii_lowercase().ends_with(".svg"))
        .find(|src| src.contains("cdn-zlib") || src.contains("covers"))
        .unwrap_or_default()
}

/// 解析 `<z-cover>` 封面卡（`/popular` 热门榜单用）。
///
/// 返回 `{title, author, book_id, isbn, cover, url, language}`。
/// 封面只认封面 CDN 的图；装饰图（`img/y.svg` 等）跳过。
pub fn parse_cover_cards(html: &str) -> Vec<Value> {
    static OPEN_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<z-cover\b((?:[^>"']|"[^"]*"|'[^']*')*)>"#)
            .expect("ZCOVER_OPEN_RE 编译失败")
    });
    static CLOSE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)</z-cover\s*>").expect("ZCOVER_CLOSE_RE 编译失败"));

    let mut out: Vec<Value> = Vec::new();
    let mut pos = 0usize;
    while pos < html.len() {
        let Some(cap) = OPEN_RE.captures_at(html, pos) else {
            break;
        };
        let whole = cap.get(0).unwrap();
        let attrs_text = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let attrs = parse_attrs(attrs_text);
        let inner_start = whole.end();
        let self_closing = attrs_text.trim_end().ends_with('/');
        let (inner, next_pos) = if self_closing {
            ("", whole.end())
        } else {
            match CLOSE_RE.find_at(html, inner_start) {
                Some(close) => (&html[inner_start..close.start()], close.end()),
                None => (&html[inner_start..], html.len()),
            }
        };
        pos = next_pos.max(whole.end());

        let title = attr_first(&attrs, &["title"]).trim().to_string();
        if title.is_empty() {
            continue;
        }
        let id = attr_first(&attrs, &["id"]);
        let cover = first_cover_src(inner);
        let href = if id.is_empty() {
            String::new()
        } else {
            format!("/book/{id}")
        };
        out.push(json!({
            "title": title,
            "author": attr_first(&attrs, &["author"]),
            "book_id": id,
            "isbn": attr_first(&attrs, &["isbn"]),
            "cover": cover,
            "href": href,
            "url": href,
            "language": guess_language(&title),
            "source": "zhot",
        }));
    }
    out
}

/// 从 `/book/<id>` 链接里取书 id。
static BOOK_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"/book/([^/?#]+)").expect("BOOK_ID_RE 编译失败"));

/// 从详情页链接里取书 id；取不到返回空串（不编造）。
fn book_id_from_href(href: &str) -> String {
    BOOK_ID_RE
        .captures(href)
        .map(|c| c[1].to_string())
        .unwrap_or_default()
}

/// 卡片上的 book id：优先 `id` 属性（搜索结果页写的是数字 id，
/// 例如 `28147214`），取不到才退回从 `href` 里抠（href 里往往只有 slug）。
fn card_book_id(attrs: &HashMap<String, String>, href: &str) -> String {
    let id = attr_first(attrs, &["id", "data-item_id", "data-item-id"]);
    if !id.trim().is_empty() {
        return id.trim().to_string();
    }
    book_id_from_href(href)
}

/// 解析下载历史页的 `<tr class="dstats-row">` 行。
///
/// 返回 `{title, author, book_id, href, url, date}`。
pub fn parse_history_rows(html: &str) -> Vec<Value> {
    static ROW_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?is)<tr\b([^>]*\bclass\s*=\s*"[^"]*\bdstats-row\b[^"]*"[^>]*)>(.*?)</tr\s*>"#,
        )
        .expect("DSTATS_ROW_RE 编译失败")
    });
    static LINK_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<a\b[^>]*\bhref\s*=\s*"([^"]*)"[^>]*>(.*?)</a\s*>"#)
            .expect("DSTATS_LINK_RE 编译失败")
    });
    static TD_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<td\b[^>]*>(.*?)</td\s*>"#).expect("DSTATS_TD_RE 编译失败")
    });
    let mut out: Vec<Value> = Vec::new();
    for cap in ROW_RE.captures_iter(html) {
        let attrs = parse_attrs(cap.get(1).map(|m| m.as_str()).unwrap_or(""));
        let inner = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        let link = LINK_RE.captures_iter(inner).find_map(|c| {
            let href = c.get(1).map(|m| m.as_str()).unwrap_or("");
            if href.contains("/book/") {
                Some((
                    href.to_string(),
                    strip_tags_text(c.get(2).map(|m| m.as_str()).unwrap_or("")),
                ))
            } else {
                None
            }
        });
        let (href, title) = match link {
            Some((href, title)) if !title.is_empty() => (href, title),
            _ => continue,
        };
        let book_id = BOOK_ID_RE
            .captures(&href)
            .map(|c| c[1].to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| attr_first(&attrs, &["data-item_id", "data-item-id"]));
        // 日期列：优先找形如 `YYYY-MM-DD` 的单元格（真实页在第 2 列，个别版式会挪位）。
        let cells: Vec<String> = TD_RE
            .captures_iter(inner)
            .map(|c| strip_tags_text(c.get(1).map(|m| m.as_str()).unwrap_or("")))
            .collect();
        static DATE_RE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}").expect("DATE_RE 编译失败"));
        let date = cells
            .iter()
            .find(|t| DATE_RE.is_match(t))
            .cloned()
            .or_else(|| cells.get(1).cloned())
            .unwrap_or_default();
        out.push(json!({
            "title": title,
            "author": "",
            "book_id": book_id,
            "cover": first_cover_src(inner),
            "href": href,
            "url": href,
            "date": date,
        }));
    }
    out
}

// ------------------------------------------------------------------ 额度解析

fn parse_used_limit(text: &str) -> Option<(i64, i64)> {
    static USED_LIMIT_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(\d+)\s*/\s*(\d+)").expect("USED_LIMIT_RE 编译失败"));
    let cap = USED_LIMIT_RE.captures(text)?;
    let used = cap.get(1)?.as_str().parse::<i64>().ok()?;
    let limit = cap.get(2)?.as_str().parse::<i64>().ok()?;
    Some((used, limit))
}

fn parse_quota_attrs(html: &str) -> Option<(i64, i64)> {
    static OPEN_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<([a-zA-Z][a-zA-Z0-9:-]*)\b((?:[^>"']|"[^"]*"|'[^']*')*)>"#)
            .expect("QUOTA_OPEN_TAG_RE 编译失败")
    });
    for cap in OPEN_TAG_RE.captures_iter(html) {
        let attrs = parse_attrs(cap.get(2).map(|m| m.as_str()).unwrap_or(""));
        let used = attrs
            .get("data-used")
            .and_then(|v| v.trim().parse::<i64>().ok());
        let limit = attrs
            .get("data-limit")
            .and_then(|v| v.trim().parse::<i64>().ok());
        if let (Some(used), Some(limit)) = (used, limit) {
            return Some((used, limit));
        }
    }
    None
}

fn parse_quota_html_at(html: &str, checked_at: &str) -> Option<Quota> {
    let mut parsed: Option<(i64, i64)> = None;

    // 1. 主选择器：.dstats-info .d-count（class 里带 d-count）
    for token in ["d-count", "dstats-count", "downloads-count"] {
        for text in elements_text_by_class(html, token) {
            if let Some(pair) = parse_used_limit(&text) {
                parsed = Some(pair);
                break;
            }
        }
        if parsed.is_some() {
            break;
        }
    }

    // 2. 兜底：整个 .dstats-info 容器里的第一个「已用 / 上限」
    if parsed.is_none() {
        for text in elements_text_by_class(html, "dstats-info") {
            if let Some(pair) = parse_used_limit(&text) {
                parsed = Some(pair);
                break;
            }
        }
    }

    // 3. 再兜底：data-used / data-limit 属性
    if parsed.is_none() {
        parsed = parse_quota_attrs(html);
    }

    let (used, limit) = parsed?;

    let mut reset_text = String::new();
    for token in ["d-reset", "reset-time", "quota-reset", "dstats-reset"] {
        if let Some(first) = elements_text_by_class(html, token)
            .into_iter()
            .map(|t| collapse_whitespace(&t))
            .find(|t| !t.is_empty())
        {
            reset_text = first;
            break;
        }
    }

    Some(Quota {
        used,
        limit,
        remaining: (limit - used).max(0),
        reset_text,
        checked_at: checked_at.to_string(),
    })
}

/// 从下载历史页 HTML 解析今日额度（`.dstats-info .d-count` + `.d-reset`）。
pub fn parse_quota_html(html: &str) -> Option<Quota> {
    parse_quota_html_at(html, &door::now_iso())
}

// ------------------------------------------------------------------ 下载链接与文件名

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 把相对地址补成绝对地址（与 Python `_absolute` 一致）。
pub fn absolute_url(href: &str, base: &str) -> String {
    let href = href.trim();
    if href.is_empty() {
        return String::new();
    }
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    let base = base.trim().trim_end_matches('/');
    format!("{base}/{}", href.trim_start_matches('/'))
}

fn extract_download_location(text: &str) -> Option<String> {
    static LOC_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"[?&]download_location=([^&"'\s<>]+)"#).expect("LOC_RE 编译失败")
    });
    let cap = LOC_RE.captures(text)?;
    let decoded = percent_decode(cap.get(1)?.as_str());
    if decoded.contains("/dl/") {
        Some(decoded)
    } else {
        None
    }
}

fn extract_dl_from_text(text: &str) -> Option<String> {
    static DL_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:https?://[^\s"'<>\\]+)?/dl/[A-Za-z0-9_\-./~%?=&;:+]+"#)
            .expect("DL_RE 编译失败")
    });
    let normalised = text.replace(r"\/", "/");
    let decoded = decode_html_entities(&normalised);
    let matched = DL_RE.find(&decoded)?.as_str();
    let cleaned = matched
        .trim_end_matches(|c| matches!(c, '.' | ',' | ')' | ';' | '"' | '\''))
        .to_string();
    if cleaned.contains("/dl/") {
        Some(cleaned)
    } else {
        None
    }
}

/// 在详情页 HTML 里找真正的 `/dl/{token}` 下载地址。
///
/// 优先 `<a href>` 里带 `/dl/` 的链接（优先链接文字包含目标格式的那个）；
/// 其次找 `download_location` 参数；最后全文兜底搜 `/dl/` 路径。
pub fn resolve_download_url(html: &str, ext: &str, base: &str) -> String {
    static ANCHOR_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<a\b((?:[^>"']|"[^"]*"|'[^']*')*)>(.*?)</a\s*>"#)
            .expect("ANCHOR_RE 编译失败")
    });
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    let mut direct: Vec<(String, String)> = Vec::new();
    let mut download_location: Option<String> = None;

    for cap in ANCHOR_RE.captures_iter(html) {
        let attrs = parse_attrs(cap.get(1).map(|m| m.as_str()).unwrap_or(""));
        let href = attrs
            .get("href")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if href.is_empty() {
            continue;
        }
        if href.contains("/dl/") {
            let text = strip_tags_text(cap.get(2).map(|m| m.as_str()).unwrap_or("")).to_lowercase();
            direct.push((href, text));
        } else if download_location.is_none() {
            if let Some(loc) = extract_download_location(&href) {
                download_location = Some(loc);
            }
        }
    }

    if !direct.is_empty() {
        if !ext.is_empty() {
            if let Some((href, _)) = direct.iter().find(|(_, text)| text.contains(&ext)) {
                return absolute_url(href, base);
            }
        }
        return absolute_url(&direct[0].0, base);
    }

    if let Some(loc) = download_location {
        return absolute_url(&loc, base);
    }

    // 兜底：链接不在 <a> 里（例如 data-href / JS 变量 / 按钮属性）。
    let decoded_html = decode_html_entities(html);
    if let Some(loc) = extract_download_location(&decoded_html) {
        return absolute_url(&loc, base);
    }
    if let Some(href) = extract_dl_from_text(&decoded_html) {
        return absolute_url(&href, base);
    }
    String::new()
}

/// 去掉 Z-Library 塞进文件名的镜像站后缀（`(z-lib.org)` 之类）。
pub fn tidy_filename(name: &str) -> String {
    static ZLIB_SUFFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
        RegexBuilder::new(r"\s*\(\s*z-?lib[a-z0-9.\-]*(?:\s*,\s*[^)]*)?\)\s*$")
            .case_insensitive(true)
            .build()
            .expect("ZLIB_SUFFIX_RE 编译失败")
    });
    static MIRROR_SUFFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
        RegexBuilder::new(r"\s*\(\s*(?:z-?library|1lib|b-ok)[^)]*\)\s*$")
            .case_insensitive(true)
            .build()
            .expect("MIRROR_SUFFIX_RE 编译失败")
    });

    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let suffix = path
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(|s| format!(".{s}"))
        .unwrap_or_default();

    let step1 = ZLIB_SUFFIX_RE.replace(stem, "").into_owned();
    let step2 = MIRROR_SUFFIX_RE.replace(&step1, "").into_owned();
    let collapsed = collapse_whitespace(&step2);
    let trimmed = collapsed.trim_matches(|c| matches!(c, ' ' | '.' | '_' | '-'));
    let final_stem = if trimmed.is_empty() { stem } else { trimmed };
    format!("{final_stem}{suffix}")
}

/// 清洗成可安全落盘的文件名：非法字符替换为 `_`，压缩空白，截断到 120 字，空名用 `book`。
pub fn sanitize_filename(name: &str, ext: &str) -> String {
    let mut base = String::with_capacity(name.len());
    for ch in name.chars() {
        if matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (ch as u32) <= 0x1f
        {
            base.push('_');
        } else {
            base.push(ch);
        }
    }
    let stripped = base.trim_matches(|c| c == ' ' || c == '.');
    let collapsed = collapse_whitespace(stripped);
    let mut truncated: String = collapsed.chars().take(120).collect();
    if truncated.is_empty() {
        truncated = "book".to_string();
    }
    let ext = if ext.is_empty() { "bin" } else { ext };
    format!("{truncated}.{ext}")
}

fn base_filename(name: &str) -> String {
    name.rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(name)
        .trim()
        .to_string()
}

fn has_suffix(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| !e.is_empty())
        .unwrap_or(false)
}

/// 从 `Content-Disposition` 解析文件名（优先 `filename*=UTF-8''...`），
/// 解析不到或没有扩展名时回退到 `sanitize_filename(fallback, ext)`。
pub fn filename_from_disposition(disposition: &str, fallback: &str, ext: &str) -> String {
    static STAR_RE: LazyLock<Regex> = LazyLock::new(|| {
        RegexBuilder::new(r"filename\*\s*=\s*UTF-8''([^;]+)")
            .case_insensitive(true)
            .build()
            .expect("STAR_RE 编译失败")
    });
    static QUOTED_RE: LazyLock<Regex> = LazyLock::new(|| {
        RegexBuilder::new(r#"filename\s*=\s*"([^"]+)""#)
            .case_insensitive(true)
            .build()
            .expect("QUOTED_RE 编译失败")
    });
    static BARE_RE: LazyLock<Regex> = LazyLock::new(|| {
        RegexBuilder::new(r#"filename\s*=\s*([^";]+)"#)
            .case_insensitive(true)
            .build()
            .expect("BARE_RE 编译失败")
    });

    if let Some(cap) = STAR_RE.captures(disposition) {
        let raw = cap
            .get(1)
            .map(|m| m.as_str())
            .unwrap_or("")
            .trim()
            .trim_matches('"');
        let decoded = percent_decode(raw);
        let name = base_filename(&decoded);
        if !name.is_empty() && has_suffix(&name) {
            return tidy_filename(&name);
        }
    }
    if let Some(cap) = QUOTED_RE.captures(disposition) {
        let value = cap.get(1).map(|m| m.as_str()).unwrap_or("").trim();
        let name = base_filename(value);
        if !name.is_empty() && has_suffix(&name) {
            return tidy_filename(&name);
        }
    }
    if let Some(cap) = BARE_RE.captures(disposition) {
        let value = cap
            .get(1)
            .map(|m| m.as_str())
            .unwrap_or("")
            .trim()
            .trim_matches('"');
        let name = base_filename(value);
        if !name.is_empty() && has_suffix(&name) {
            return tidy_filename(&name);
        }
    }
    sanitize_filename(fallback, ext)
}

/// 目标文件已存在时生成不重名路径：`book (2).epub`、`book (3).epub`……
pub fn unique_path(directory: &Path, filename: &str) -> PathBuf {
    let target = directory.join(filename);
    if !target.exists() {
        return target;
    }
    let path = Path::new(filename);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename);
    let suffix = path
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(|s| format!(".{s}"))
        .unwrap_or_default();
    for n in 2..1000 {
        let candidate = directory.join(format!("{stem} ({n}){suffix}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    directory.join(format!("{stem} ({stamp}){suffix}"))
}

/// 返回的内容是不是网页（登录页/额度提示/阅读器）而不是电子书文件。
pub fn is_rejection(content_type: &str, body: &[u8]) -> bool {
    let content_type = content_type.to_ascii_lowercase();
    if content_type.contains("html") || content_type.contains("json") {
        return true;
    }
    let head_len = body.len().min(512);
    let head = String::from_utf8_lossy(&body[..head_len]);
    let lowered = head.trim_start().to_ascii_lowercase();
    lowered.starts_with("<!doctype html") || lowered.starts_with("<html")
}

fn rejection_snippet(body: &[u8]) -> String {
    let head_len = body.len().min(600);
    let text = String::from_utf8_lossy(&body[..head_len]);
    static TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
    let without_tags = TAG_RE.replace_all(&text, " ");
    let decoded = decode_html_entities(&without_tags);
    truncate_chars(&collapse_whitespace(&decoded), 160)
}

// ------------------------------------------------------------------ 客户端

struct RawResponse {
    status: u16,
    url: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

/// Z-Library 同步客户端：自己管 Cookie 会话，方法都只用 `&self`（内部加锁）。
pub struct ZlibClient {
    base: String,
    email: String,
    password: String,
    http: Result<Client, String>,
    cookies: Mutex<BTreeMap<String, String>>,
    logged_in: AtomicBool,
    format_order: Mutex<Vec<String>>,
    disabled_formats: Mutex<Vec<String>>,
    /// 登录后个人页地址（`https://host/profile/<id>`），抓个人书库用。
    profile_url: Mutex<String>,
}

impl ZlibClient {
    /// 创建客户端。`base` 可以带末尾斜杠；纯主机名会自动补 `https://`。
    pub fn new(
        base: impl Into<String>,
        email: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        let base = clean_client_base(&base.into());
        let email = email.into();
        let password = password.into();
        let http = Client::builder()
            .user_agent(crate::http::UA)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| {
                format!(
                    "初始化 HTTP 客户端失败：{}",
                    truncate_chars(&e.to_string(), 120)
                )
            });
        Self {
            base,
            email,
            password,
            http,
            cookies: Mutex::new(BTreeMap::new()),
            logged_in: AtomicBool::new(false),
            format_order: Mutex::new(Vec::new()),
            disabled_formats: Mutex::new(Vec::new()),
            profile_url: Mutex::new(String::new()),
        }
    }

    /// 从 [`ZlibCredentials`] 创建。
    pub fn from_credentials(creds: &ZlibCredentials) -> Self {
        Self::new(&creds.base, &creds.email, &creds.password)
    }

    /// 当前入口（不含末尾斜杠）。
    pub fn base_url(&self) -> &str {
        &self.base
    }

    /// 登录邮箱。
    pub fn email(&self) -> &str {
        &self.email
    }

    /// 登录后个人页地址（没登录过为空）。
    pub fn profile_url(&self) -> String {
        self.profile_url
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// 是否已登录（本次会话内）。
    pub fn is_logged_in(&self) -> bool {
        self.logged_in.load(Ordering::SeqCst)
    }

    /// 设置格式优先级与禁用列表，供下载挑版本使用（不设置则用内置优先级、不禁用）。
    pub fn set_format_priority(&self, order: &[String], disabled: &[String]) {
        *self.format_order.lock().unwrap_or_else(|e| e.into_inner()) = order.to_vec();
        *self
            .disabled_formats
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = disabled.to_vec();
    }

    fn require_base(&self) -> Result<String, NetError> {
        if self.base.is_empty() {
            Err(NetError::Config("没有配置 Z-Library 入口地址".to_string()))
        } else {
            Ok(self.base.clone())
        }
    }

    /// 当前地址是否属于 Z-Library 自己（或它的官方备用域名 / CDN）。
    ///
    /// 下载会被 302 到 CDN（`cdl.ncdn.ec` 等），那种地址不发送登录 Cookie；
    /// 被跳到陌生域名（例如反爬的诱饵页）时既不带 Cookie，调用方也会识别为异常。
    fn same_site(&self, url: &str) -> bool {
        let Some(host) = url_host(url) else {
            return false;
        };
        let base_host = url_host(&self.base).unwrap_or_default();
        if host == base_host {
            return true;
        }
        is_zlib_family_host(&host)
    }

    fn cookie_header(&self) -> String {
        let jar = self.cookies.lock().unwrap_or_else(|e| e.into_inner());
        jar.iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn cookies_snapshot(&self) -> HashMap<String, String> {
        let jar = self.cookies.lock().unwrap_or_else(|e| e.into_inner());
        jar.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    fn has_login_cookie(&self) -> bool {
        self.cookies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key("remix_userkey")
    }

    fn clear_session(&self) {
        self.cookies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.logged_in.store(false, Ordering::SeqCst);
    }

    /// 写入一个 Cookie（给「浏览器检查」挑战的答案用）。
    fn set_cookie(&self, name: &str, value: &str) {
        self.cookies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.to_string(), value.to_string());
    }

    fn store_cookies(&self, headers: &HeaderMap) {
        let mut jar = self.cookies.lock().unwrap_or_else(|e| e.into_inner());
        for value in headers.get_all(SET_COOKIE).iter() {
            let Ok(raw) = value.to_str() else { continue };
            let first = raw.split(';').next().unwrap_or("").trim();
            let Some((name, value)) = first.split_once('=') else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let value = value.trim();
            let lower_parts: Vec<String> = raw
                .split(';')
                .map(|part| part.trim().to_ascii_lowercase())
                .collect();
            let max_age_expired = lower_parts.iter().any(|part| {
                part.strip_prefix("max-age=")
                    .and_then(|v| v.trim().parse::<i64>().ok())
                    .map(|v| v <= 0)
                    .unwrap_or(false)
            });
            let deleted = value.is_empty()
                || value.eq_ignore_ascii_case("deleted")
                || max_age_expired
                || lower_parts
                    .iter()
                    .any(|part| part.starts_with("expires=thu, 01 jan 1970"));
            if deleted {
                jar.remove(name);
            } else {
                jar.insert(name.to_string(), value.to_string());
            }
        }
    }

    /// 发一次请求并手动跟随重定向（每一跳都收 Set-Cookie），返回最终响应。
    fn send_request(
        &self,
        method: Method,
        url: &str,
        form: Option<&[(String, String)]>,
        timeout_secs: f64,
    ) -> Result<RawResponse, NetError> {
        self.send_request_with(method, url, form, None, timeout_secs)
    }

    /// JSON POST（Z-Recommend 接口用）；同样走 503 浏览器检查自动解题。
    fn send_request_json(
        &self,
        url: &str,
        body: &str,
        timeout_secs: f64,
    ) -> Result<RawResponse, NetError> {
        self.send_request_with(Method::POST, url, None, Some(body), timeout_secs)
    }

    fn send_request_with(
        &self,
        method: Method,
        url: &str,
        form: Option<&[(String, String)]>,
        json_body: Option<&str>,
        timeout_secs: f64,
    ) -> Result<RawResponse, NetError> {
        let client = match &self.http {
            Ok(client) => client,
            Err(err) => return Err(NetError::Config(err.clone())),
        };
        let mut current_url = url.to_string();
        let mut current_method = method;
        let mut form_data: Option<Vec<(String, String)>> = form.map(|f| f.to_vec());
        let mut json_data: Option<String> = json_body.map(|s| s.to_string());
        let timeout = timeout_duration(timeout_secs);
        let mut hop: usize = 0;
        let mut solves: usize = 0;
        let started = Instant::now();

        loop {
            let mut req = client
                .request(current_method.clone(), &current_url)
                .timeout(timeout)
                .header(
                    ACCEPT,
                    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                )
                .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8");
            if json_data.is_some() {
                req = req
                    .header(ACCEPT, "application/json")
                    .header(CONTENT_TYPE, "application/json")
                    .header("X-Requested-With", "XMLHttpRequest");
            }
            // Cookie 只发给 Z-Library 自己的域名；跳到 CDN 或陌生域名时不带（防止登录凭据外泄）。
            if self.same_site(&current_url) {
                let cookie = self.cookie_header();
                if !cookie.is_empty() {
                    req = req.header(COOKIE, cookie);
                }
            }
            if let Some(fields) = &form_data {
                if current_method == Method::POST
                    || current_method == Method::PUT
                    || current_method == Method::PATCH
                {
                    req = req.form(fields);
                }
            }
            if let Some(body) = &json_data {
                if current_method == Method::POST {
                    req = req.body(body.clone());
                }
            }
            let resp = req
                .send()
                .map_err(|e| NetError::Network(short_reqwest_error(&e)))?;
            let status = resp.status().as_u16();
            let headers = resp.headers().clone();
            self.store_cookies(&headers);

            let is_redirect = matches!(status, 301 | 302 | 303 | 307 | 308);
            if is_redirect && hop < MAX_REDIRECTS {
                if let Some(location) = headers
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                {
                    let next = resolve_url(&current_url, &location).ok_or_else(|| {
                        NetError::Network(format!(
                            "重定向地址不合法：{}",
                            truncate_chars(&location, 100)
                        ))
                    })?;
                    if status == 303
                        || ((status == 301 || status == 302) && current_method == Method::POST)
                    {
                        current_method = Method::GET;
                        form_data = None;
                        json_data = None;
                    }
                    current_url = next;
                    hop += 1;
                    continue;
                }
            }

            let final_url = resp.url().to_string();
            let body = resp
                .bytes()
                .map_err(|e| NetError::Network(short_reqwest_error(&e)))?
                .to_vec();

            // 503「Checking your browser」算力挑战：解出答案写进 Cookie 后重发同一请求。
            if status == 503 && solves < MAX_CHALLENGE_SOLVES {
                let html = String::from_utf8_lossy(&body);
                if is_browser_check(&html) {
                    if let Some((name, value, c_time)) =
                        solve_browser_check(&html, started.elapsed())
                    {
                        self.set_cookie(&name, &value);
                        self.set_cookie("c_time", &c_time);
                        solves += 1;
                        continue;
                    }
                }
            }

            return Ok(RawResponse {
                status,
                url: final_url,
                headers,
                body,
            });
        }
    }

    // -- 登录 ------------------------------------------------------------

    fn login_session(&self) -> Result<String, NetError> {
        let base = self.base.trim().trim_end_matches('/').to_string();
        if base.is_empty() {
            return Err(NetError::Config("没有配置 Z-Library 入口地址".to_string()));
        }
        let email = self.email.trim().to_string();
        if email.is_empty() || self.password.is_empty() {
            return Err(NetError::Config("缺少 Z-Library 邮箱或密码".to_string()));
        }

        // 每次重新登录都从干净会话开始，避免拿旧 Cookie 误判。
        self.clear_session();

        let login_url = format!("{base}/login");
        let page = self.send_request(Method::GET, &login_url, None, LOGIN_TIMEOUT)?;
        if page.status == 403 || page.status == 503 {
            return Err(login_blocked_error(page.status));
        }
        if page.status >= 400 {
            return Err(NetError::Login(format!(
                "打开登录页失败（HTTP {}）",
                page.status
            )));
        }
        let page_html = String::from_utf8_lossy(&page.body).into_owned();
        if looks_blocked(&page_html) {
            return Err(login_blocked_error(page.status));
        }
        let parsed_form = extract_login_form(&page_html);
        let had_form = parsed_form.as_ref().map(|f| f.had_form).unwrap_or(false);
        let (action, mut fields) = match parsed_form {
            Some(form) => (form.action, form.fields),
            None => (String::new(), Vec::new()),
        };

        fields.retain(|(key, _)| key != "email" && key != "password");
        fields.push(("email".to_string(), email));
        fields.push(("password".to_string(), self.password.clone()));
        if !had_form && !fields.iter().any(|(key, _)| key == "submit") {
            fields.push(("submit".to_string(), "Login".to_string()));
        }

        let post_url = if action.is_empty() {
            if page.url.is_empty() {
                login_url.clone()
            } else {
                page.url.clone()
            }
        } else {
            resolve_url(&page.url, &action).unwrap_or_else(|| absolute_url(&action, &base))
        };

        let post = self.send_request(Method::POST, &post_url, Some(&fields), LOGIN_TIMEOUT)?;
        let has_cookie = self.has_login_cookie();
        let post_on_profile = post.url.contains("/profile");
        if (post.status == 403 || post.status == 503) && !has_cookie {
            return Err(login_blocked_error(post.status));
        }
        if !has_cookie && looks_blocked(&String::from_utf8_lossy(&post.body)) {
            return Err(login_blocked_error(post.status));
        }
        if post.status >= 400 && !has_cookie {
            return Err(NetError::Login(format!(
                "登录未成功（没有跳到个人页），请检查邮箱密码或入口地址（HTTP {}）",
                post.status
            )));
        }
        if !post_on_profile && !has_cookie {
            // 密码错误时通常返回 200 的登录页。
            return Err(NetError::Login(
                "登录未成功（没有跳到个人页），请检查邮箱密码或入口地址".to_string(),
            ));
        }

        // 再打开个人页确认会话真的生效（对齐旧实现的验证方式）。
        let profile_url = format!("{base}/profile");
        let profile = self.send_request(Method::GET, &profile_url, None, LOGIN_TIMEOUT)?;
        let profile_html = String::from_utf8_lossy(&profile.body).into_owned();
        let on_profile = profile.url.contains("/profile");
        let on_login_page = html_has_login_form(&profile_html);
        if !on_profile && !has_cookie && (profile.status == 403 || profile.status == 503) {
            return Err(login_blocked_error(profile.status));
        }
        if !on_profile && !has_cookie && looks_blocked(&profile_html) {
            return Err(login_blocked_error(profile.status));
        }
        if profile.status >= 400 && !has_cookie && !on_profile {
            return Err(NetError::Login(format!(
                "登录未成功（个人页返回 HTTP {}）",
                profile.status
            )));
        }
        if on_profile
            || (post_on_profile && (profile.status == 404 || !on_login_page))
            || (has_cookie && !on_login_page)
        {
            let seen = if on_profile { &profile.url } else { &post.url };
            let clean = seen
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .trim_end_matches('/')
                .to_string();
            if clean.contains("/profile/") {
                if let Ok(mut guard) = self.profile_url.lock() {
                    *guard = clean;
                }
            }
            self.logged_in.store(true, Ordering::SeqCst);
            return Ok(base);
        }
        Err(NetError::Login(
            "登录未成功（没有跳到个人页），请检查邮箱密码或入口地址".to_string(),
        ))
    }

    /// 已登录则什么都不做；否则用内存里的邮箱密码登录一次（同步线程冷启动时用）。
    pub fn ensure_login(&self) -> Result<(), NetError> {
        if self.logged_in.load(Ordering::SeqCst) {
            return Ok(());
        }
        self.login_session().map(|_| ())
    }

    /// 登录并读取一次额度；登录成功但额度读取失败时额度为零值（不报错）。
    pub fn login(&self) -> Result<LoginResult, NetError> {
        let address = self.login_session()?;
        let quota = self.fetch_quota().unwrap_or_default();
        Ok(LoginResult {
            address,
            email: self.email.trim().to_string(),
            quota,
            cookies: self.cookies_snapshot(),
        })
    }

    // -- 推荐 / 书库 / 下载历史 ------------------------------------------

    /// 从首页取 Z-Recommend 的种子书 id（约 40 个）。
    pub fn fetch_zrecommend_seed_ids(&self) -> Result<Vec<String>, NetError> {
        let base = self.require_base()?;
        let resp = self.send_request(Method::GET, &format!("{base}/"), None, SEARCH_TIMEOUT)?;
        let html = String::from_utf8_lossy(&resp.body).into_owned();
        if resp.status >= 400 {
            if looks_blocked(&html) {
                return Err(NetError::Blocked(format!("首页返回 HTTP {}", resp.status)));
            }
            return Err(NetError::HttpStatus {
                status: resp.status,
                message: "打开 Z-Library 首页失败".to_string(),
            });
        }
        let ids = parse_zrecommend_seed_ids(&html);
        if ids.is_empty() {
            return Err(NetError::Parse(
                "取 Z-Recommend 种子书失败：首页没有推荐入口".to_string(),
            ));
        }
        Ok(ids)
    }

    /// 取 Z-Recommend 的一页（第 1 页 URL 不带页号，第 2 页起带 `/N`）。
    pub fn fetch_zrecommend(
        &self,
        seed_ids: &[String],
        page: usize,
    ) -> Result<Vec<Value>, NetError> {
        if seed_ids.is_empty() {
            return Err(NetError::Other("没有 Z-Recommend 种子书".to_string()));
        }
        let base = self.require_base()?;
        let url = if page <= 1 {
            format!("{base}/papi/book/recommended/mosaic/30")
        } else {
            format!("{base}/papi/book/recommended/mosaic/30/{page}")
        };
        let body = json!({ "bookIds": seed_ids }).to_string();
        let resp = self.send_request_json(&url, &body, SEARCH_TIMEOUT)?;
        let text = String::from_utf8_lossy(&resp.body).into_owned();
        if resp.status >= 400 {
            if looks_blocked(&text) {
                return Err(NetError::Blocked(
                    "Z-Recommend 接口被人机验证拦截".to_string(),
                ));
            }
            return Err(NetError::HttpStatus {
                status: resp.status,
                message: "获取 Z-Recommend 推荐失败".to_string(),
            });
        }
        let parsed: Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(_) => {
                if looks_blocked(&text) || html_has_login_form(&text) {
                    return Err(NetError::Blocked(
                        "Z-Recommend 接口返回了网页（可能被人机验证拦截）".to_string(),
                    ));
                }
                return Err(NetError::Parse("Z-Recommend 返回的不是 JSON".to_string()));
            }
        };
        let books = parsed
            .get("books")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut out: Vec<Value> = Vec::new();
        for item in books {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let title = obj
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if title.is_empty() {
                continue;
            }
            let href = obj.get("url").and_then(Value::as_str).unwrap_or("");
            let href = absolute_url(href, &base);
            let cover = obj.get("cover").and_then(Value::as_str).unwrap_or("");
            let id = match obj.get("id") {
                Some(Value::String(s)) => s.trim().to_string(),
                Some(Value::Number(n)) => n.to_string(),
                _ => String::new(),
            };
            out.push(json!({
                "title": title,
                "author": obj.get("author").and_then(Value::as_str).unwrap_or("").trim(),
                "cover": absolute_url(cover, &base),
                "href": href,
                "url": href,
                "book_id": id,
                "isbn": obj.get("isbn").and_then(Value::as_str).unwrap_or(""),
                "language": guess_language(&title),
                "source": "zrec",
            }));
        }
        Ok(out)
    }

    /// 取热门榜单（`/popular`，实测一页 100 本）。
    pub fn fetch_popular(&self) -> Result<Vec<Value>, NetError> {
        let base = self.require_base()?;
        let resp = self.send_request(
            Method::GET,
            &format!("{base}/popular"),
            None,
            SEARCH_TIMEOUT,
        )?;
        let html = String::from_utf8_lossy(&resp.body).into_owned();
        if resp.status >= 400 {
            if looks_blocked(&html) {
                return Err(NetError::Blocked(format!(
                    "热门榜单返回 HTTP {}",
                    resp.status
                )));
            }
            return Err(NetError::HttpStatus {
                status: resp.status,
                message: "获取热门榜单失败".to_string(),
            });
        }
        let mut items = parse_cover_cards(&html);
        for item in &mut items {
            if let Some(obj) = item.as_object_mut() {
                for key in ["cover", "href", "url"] {
                    if let Some(Value::String(v)) = obj.get(key) {
                        let fixed = absolute_url(v, &base);
                        obj.insert(key.to_string(), Value::String(fixed));
                    }
                }
            }
        }
        Ok(items)
    }

    /// 取个人书库的一页（`/profile/<id>/mylibrary?page=n`，需登录）。
    pub fn fetch_mylibrary(&self, page: usize) -> Result<Vec<Value>, NetError> {
        let base = self.require_base()?;
        let profile = self.profile_url();
        if profile.is_empty() {
            return Err(NetError::NotLoggedIn);
        }
        let url = format!("{profile}/mylibrary?page={page}");
        let resp = self.send_request(Method::GET, &url, None, SEARCH_TIMEOUT)?;
        let html = String::from_utf8_lossy(&resp.body).into_owned();
        if resp.status == 401 || resp.status == 403 {
            return Err(NetError::NotLoggedIn);
        }
        if resp.status >= 400 {
            if looks_blocked(&html) {
                return Err(NetError::Blocked(format!(
                    "个人书库返回 HTTP {}",
                    resp.status
                )));
            }
            return Err(NetError::HttpStatus {
                status: resp.status,
                message: "读取个人书库失败".to_string(),
            });
        }
        if html_has_login_form(&html) || resp.url.contains("/login") {
            return Err(NetError::NotLoggedIn);
        }
        let mut cards = parse_search_cards(&html);
        for card in &mut cards {
            if let Some(obj) = card.as_object_mut() {
                let href = obj
                    .get("href")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let href = absolute_url(&href, &base);
                obj.insert("href".to_string(), Value::String(href.clone()));
                obj.insert("url".to_string(), Value::String(href.clone()));
                let cover = obj
                    .get("cover")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                obj.insert(
                    "cover".to_string(),
                    Value::String(absolute_url(&cover, &base)),
                );
                if obj
                    .get("book_id")
                    .map(|v| v.as_str().unwrap_or("").is_empty())
                    .unwrap_or(true)
                {
                    obj.insert(
                        "book_id".to_string(),
                        Value::String(book_id_from_href(&href)),
                    );
                }
                // v3.5 AC1：页面自带 language 是可信值（书库页 `13.67` 这类
                // 中文书也会被标成 english，但标题含汉字时以标题为准），
                // 只有页面没给 language 时才按标题猜。
                let title = obj
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let page_language = obj
                    .get("language")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_lowercase();
                let language = if page_language.is_empty() {
                    guess_language(&title).to_string()
                } else if matches!(page_language.as_str(), "chinese" | "zh" | "中文") {
                    page_language
                } else if title_has_chinese(&title) {
                    // 标题含汉字却标成英文：以标题为准（Z-Library 对纯数字书名会猜错）。
                    "chinese".to_string()
                } else {
                    page_language
                };
                obj.insert("language".to_string(), Value::String(language));
                // 模板占位卡片（`${book.title}`）不是书，直接丢掉。
                if template_card(
                    obj.get("title").and_then(Value::as_str).unwrap_or(""),
                    obj.get("book_id").and_then(Value::as_str).unwrap_or(""),
                ) {
                    continue;
                }
            }
        }
        Ok(cards)
    }

    /// 取下载历史的一页（`/users/downloads?page=n`，需登录）。
    pub fn fetch_download_history(&self, page: usize) -> Result<Vec<Value>, NetError> {
        let base = self.require_base()?;
        let url = format!("{base}/users/downloads?page={page}");
        let resp = self.send_request(Method::GET, &url, None, SEARCH_TIMEOUT)?;
        let html = String::from_utf8_lossy(&resp.body).into_owned();
        if resp.status == 401 || resp.status == 403 {
            return Err(NetError::NotLoggedIn);
        }
        if resp.status >= 400 {
            if looks_blocked(&html) {
                return Err(NetError::Blocked(format!(
                    "下载历史返回 HTTP {}",
                    resp.status
                )));
            }
            return Err(NetError::HttpStatus {
                status: resp.status,
                message: "读取下载历史失败".to_string(),
            });
        }
        if html_has_login_form(&html) || resp.url.contains("/login") {
            return Err(NetError::NotLoggedIn);
        }
        let mut rows = parse_history_rows(&html);
        for row in &mut rows {
            if let Some(obj) = row.as_object_mut() {
                let href = obj
                    .get("href")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let href = absolute_url(&href, &base);
                obj.insert("href".to_string(), Value::String(href.clone()));
                obj.insert("url".to_string(), Value::String(href));
                let cover = obj
                    .get("cover")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                obj.insert(
                    "cover".to_string(),
                    Value::String(absolute_url(&cover, &base)),
                );
            }
        }
        Ok(rows)
    }

    // -- 额度 ------------------------------------------------------------

    fn fetch_quota(&self) -> Result<Quota, NetError> {
        let base = self.require_base()?;
        let url = format!("{base}/users/downloads");
        let resp = self.send_request(Method::GET, &url, None, QUOTA_TIMEOUT)?;
        if resp.status >= 400 {
            return Err(NetError::HttpStatus {
                status: resp.status,
                message: "读取下载额度失败".to_string(),
            });
        }
        let html = String::from_utf8_lossy(&resp.body).into_owned();
        if let Some(quota) = parse_quota_html_at(&html, &door::now_iso()) {
            return Ok(quota);
        }
        if html_has_login_form(&html) || resp.url.contains("/login") {
            return Err(NetError::NotLoggedIn);
        }
        Err(NetError::Parse(
            "页面上没找到今日下载额度（可能登录已失效）".to_string(),
        ))
    }

    /// 读取今日下载额度；未登录或会话过期时自动用构造时的账号登录一次再读。
    pub fn quota(&self) -> Result<Quota, NetError> {
        match self.fetch_quota() {
            Ok(quota) => Ok(quota),
            Err(first) => {
                if self.email.trim().is_empty() || self.password.is_empty() {
                    return Err(first);
                }
                let should_retry = matches!(first, NetError::NotLoggedIn)
                    || matches!(first, NetError::HttpStatus { status, .. } if status == 401 || status == 403);
                if !should_retry {
                    return Err(first);
                }
                self.login_session()?;
                self.fetch_quota()
            }
        }
    }

    /// 取一个绝对地址的页面文本（书页 / 评论接口用）。
    ///
    /// 走与下载同一套请求路径：503 浏览器检查自动解题、Cookie 只发给本站、
    /// 手动跟随重定向。调用方拿到的是最终响应的字节（UTF-8 lossy）。
    pub fn fetch_page_text(&self, url: &str) -> Result<String, NetError> {
        let resp = self.send_request(Method::GET, url, None, SEARCH_TIMEOUT)?;
        if resp.status >= 400 {
            return Err(NetError::HttpStatus {
                status: resp.status,
                message: format!("请求失败：{url}"),
            });
        }
        Ok(String::from_utf8_lossy(&resp.body).into_owned())
    }

    // -- 搜索 ------------------------------------------------------------

    /// 搜索书名，返回卡片列表（`title` / `author` / `extension` / `rating` /
    /// `language` / `year` / `publisher` / `filesize` / `href` / `url`）。
    ///
    /// `year_from` 非空时追加 `yearFrom` 查询参数（实测有效，用于「全本 / 全集」栏目）。
    pub fn search(&self, keyword: &str) -> Result<Vec<Value>, NetError> {
        self.search_years(keyword, "", "")
    }

    /// [`search`] 的年份区间版本：`year_from` / `year_to` 为空时等价于 [`search`]。
    pub fn search_years(
        &self,
        keyword: &str,
        year_from: &str,
        year_to: &str,
    ) -> Result<Vec<Value>, NetError> {
        let keyword = keyword.trim();
        if keyword.is_empty() {
            return Err(NetError::Other("搜索关键词为空".to_string()));
        }
        let base = self.require_base()?;
        let mut url = format!("{base}/s/{}?", urlencoding::encode(keyword));
        if !year_from.trim().is_empty() {
            url.push_str(&format!("yearFrom={}", urlencoding::encode(year_from.trim())));
        }
        if !year_to.trim().is_empty() {
            url.push_str(&format!("yearTo={}", urlencoding::encode(year_to.trim())));
        }
        let mut resp = self.send_request(Method::GET, &url, None, SEARCH_TIMEOUT)?;
        let mut html = String::from_utf8_lossy(&resp.body).into_owned();

        if resp.status >= 400 {
            if looks_blocked(&html) {
                return Err(NetError::Blocked(format!(
                    "搜索页返回 HTTP {}",
                    resp.status
                )));
            }
            return Err(NetError::HttpStatus {
                status: resp.status,
                message: "搜索请求失败".to_string(),
            });
        }

        let mut cards = parse_search_cards(&html);
        let login_needed =
            cards.is_empty() && (html_has_login_form(&html) || resp.url.contains("/login"));
        if login_needed
            && !self.logged_in.load(Ordering::SeqCst)
            && !self.email.trim().is_empty()
            && !self.password.is_empty()
        {
            self.login_session()?;
            resp = self.send_request(Method::GET, &url, None, SEARCH_TIMEOUT)?;
            if resp.status >= 400 {
                return Err(NetError::HttpStatus {
                    status: resp.status,
                    message: "搜索请求失败".to_string(),
                });
            }
            html = String::from_utf8_lossy(&resp.body).into_owned();
            cards = parse_search_cards(&html);
        }

        if !cards.is_empty() {
            return Ok(cards);
        }
        if html_has_login_form(&html) || resp.url.contains("/login") {
            return Err(NetError::NotLoggedIn);
        }
        if looks_blocked(&html) {
            return Err(NetError::Blocked(
                "搜索页被拦截（可能触发了人机验证）".to_string(),
            ));
        }
        Ok(Vec::new())
    }

    // -- 下载 ------------------------------------------------------------

    /// 搜索并下载单本书到 `dest_dir`。
    ///
    /// 返回 `Ok(DownloadResult)`：找到并写入成功时 `ok=true`；没找到可下载版本、
    /// 下载端返回 HTTP 错误或返回网页（登录失效/额度用尽）时 `ok=false` 且带中文
    /// `error`。网络异常、登录失败、详情页打不开等返回 `Err(NetError)`。
    pub fn download_title<'a, P: Into<Option<&'a str>>>(
        &self,
        title: &str,
        dest_dir: &Path,
        prefer: P,
    ) -> Result<DownloadResult, NetError> {
        let prefer: Option<&str> = prefer.into();
        let started = Instant::now();
        let base = self.require_base()?;
        let input_title = title.trim().to_string();
        if input_title.is_empty() {
            return Ok(DownloadResult {
                ok: false,
                title: String::new(),
                error: "没有有效的书名".to_string(),
                seconds: elapsed_seconds(started),
                ..Default::default()
            });
        }

        self.ensure_login()?;
        let cards = self.search(&input_title)?;
        let (order, disabled) = {
            let order = self
                .format_order
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let disabled = self
                .disabled_formats
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            (order, disabled)
        };
        let best = pick_best_with_order(&cards, prefer, &order, &disabled);
        let Some(best) = best else {
            return Ok(DownloadResult {
                ok: false,
                title: input_title.clone(),
                error: format!(
                    "没找到《{input_title}》的可下载版本（{} 条结果）",
                    cards.len()
                ),
                seconds: elapsed_seconds(started),
                ..Default::default()
            });
        };

        let best_title = {
            let raw = card_str(&best, "title").trim();
            if raw.is_empty() {
                input_title.clone()
            } else {
                raw.to_string()
            }
        };
        let ext = {
            let raw = card_extension(&best);
            if raw.is_empty() {
                "bin".to_string()
            } else {
                raw
            }
        };
        let href = card_href(&best).unwrap_or("").to_string();
        if href.is_empty() {
            return Ok(DownloadResult {
                ok: false,
                title: input_title,
                ext,
                error: "搜索结果缺少详情页地址".to_string(),
                seconds: elapsed_seconds(started),
                ..Default::default()
            });
        }

        let detail_url = absolute_url(&href, &base);
        let detail = self.send_request(Method::GET, &detail_url, None, DETAIL_TIMEOUT)?;
        if looks_like_decoy_host(&detail.url, &base) {
            return Err(NetError::Download(format!(
                "打开书籍详情页时被跳到了异常域名（{}），可能触发了反爬校验，请先「获取最新网址」或换一个入口再试",
                url_host(&detail.url).unwrap_or_default()
            )));
        }
        if detail.status >= 400 {
            return Err(NetError::Download(format!(
                "打开详情页失败（HTTP {}）",
                detail.status
            )));
        }
        let detail_html = String::from_utf8_lossy(&detail.body).into_owned();
        let dl_url = resolve_download_url(&detail_html, &ext, &base);
        if dl_url.is_empty() {
            return Err(NetError::Download(
                "详情页上没找到下载链接（/dl/）".to_string(),
            ));
        }

        let dl = match self.send_request(Method::GET, &dl_url, None, DOWNLOAD_TIMEOUT) {
            Ok(resp) => resp,
            Err(NetError::Network(msg)) if msg.contains("超时") || msg.contains("timed out") => {
                return Ok(DownloadResult {
                    ok: false,
                    title: input_title,
                    ext,
                    error: format!(
                        "下载超时（等了 {} 秒还没传完），可能是文件太大或网络慢，请稍后重试",
                        DOWNLOAD_TIMEOUT as i64
                    ),
                    seconds: elapsed_seconds(started),
                    ..Default::default()
                });
            }
            Err(err) => return Err(err),
        };
        if dl.status >= 400 {
            return Ok(DownloadResult {
                ok: false,
                title: input_title,
                ext,
                error: format!("下载请求失败 HTTP {}", dl.status),
                seconds: elapsed_seconds(started),
                ..Default::default()
            });
        }

        let content_type = header_str(&dl.headers, "content-type").to_ascii_lowercase();
        if looks_like_decoy_host(&dl.url, &base) {
            return Ok(DownloadResult {
                ok: false,
                title: input_title,
                ext,
                error: format!(
                    "下载时被跳到了异常域名（{}），可能触发了反爬校验，请先「获取最新网址」或换一个入口再试",
                    url_host(&dl.url).unwrap_or_default()
                ),
                seconds: elapsed_seconds(started),
                ..Default::default()
            });
        }
        if is_rejection(&content_type, &dl.body) {
            let snippet = rejection_snippet(&dl.body);
            let ct = content_type
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            let ct_display = if ct.is_empty() {
                "未知类型".to_string()
            } else {
                ct
            };
            return Ok(DownloadResult {
                ok: false,
                title: input_title,
                ext,
                error: format!(
                    "下载返回网页而非文件（{ct_display}），可能登录失效或额度用尽：{snippet}"
                ),
                seconds: elapsed_seconds(started),
                ..Default::default()
            });
        }

        let disposition = header_str(&dl.headers, "content-disposition");
        let filename = filename_from_disposition(&disposition, &best_title, &ext);
        std::fs::create_dir_all(dest_dir).map_err(|e| {
            NetError::Io(format!(
                "创建下载目录失败：{}",
                truncate_chars(&e.to_string().trim(), 120)
            ))
        })?;
        let target = unique_path(dest_dir, &filename);
        std::fs::write(&target, &dl.body).map_err(|e| {
            NetError::Io(format!(
                "写入文件失败：{}",
                truncate_chars(&e.to_string().trim(), 120)
            ))
        })?;

        Ok(DownloadResult {
            ok: true,
            title: best_title,
            author: card_str(&best, "author").trim().to_string(),
            ext,
            rating: card_rating(&best),
            file: target.to_string_lossy().to_string(),
            size: dl.body.len() as u64,
            error: String::new(),
            seconds: elapsed_seconds(started),
        })
    }

    /// 依次下载多本书；单本失败不影响后面的书，统一返回每本的结果。
    pub fn download<'a, S: AsRef<str>, P: Into<Option<&'a str>>>(
        &self,
        titles: &[S],
        dest_dir: &Path,
        prefer: P,
    ) -> Vec<DownloadResult> {
        let prefer: Option<&str> = prefer.into();
        let mut results = Vec::with_capacity(titles.len());
        for title in titles {
            let title = title.as_ref();
            let started = Instant::now();
            match self.download_title(title, dest_dir, prefer) {
                Ok(result) => results.push(result),
                Err(err) => results.push(DownloadResult {
                    ok: false,
                    title: title.to_string(),
                    error: err.to_string(),
                    seconds: elapsed_seconds(started),
                    ..Default::default()
                }),
            }
        }
        results
    }
}

/// 取 URL 的主机名（小写）；解析失败返回空。
fn url_host(url: &str) -> Option<String> {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
}

/// 是否 Z-Library 家族域名（含 CDN）：z-lib.* / 1lib.* / z-library.* / ncdn.* / zlib.*
fn is_zlib_family_host(host: &str) -> bool {
    const KEYS: &[&str] = &["z-lib", "1lib", "z-library", "zlib", "ncdn"];
    KEYS.iter().any(|key| host.contains(key))
}

/// 把「被跳到异常域名」的判断集中在一处：最终地址不在 Z-Library 家族里，且不是下载 CDN。
fn looks_like_decoy_host(url: &str, base: &str) -> bool {
    let Some(host) = url_host(url) else {
        return false;
    };
    let base_host = url_host(base).unwrap_or_default();
    host != base_host && !is_zlib_family_host(&host)
}

fn resolve_url(base: &str, reference: &str) -> Option<String> {
    let base_url = reqwest::Url::parse(base).ok()?;
    let joined = base_url.join(reference.trim()).ok()?;
    Some(joined.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use tempfile::tempdir;

    fn card(title: &str, href: &str, ext: &str, rating: f64, language: &str) -> Value {
        json!({
            "title": title,
            "href": href,
            "extension": ext,
            "rating": rating,
            "language": language,
        })
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    // ------------------------------------------------------------ 格式优先级

    #[test]
    fn format_priority_defaults_and_disabled() {
        assert_eq!(format_priority(&[], &[]), default_format_priority());
        assert_eq!(
            format_priority(&strings(&["pdf", "epub", "azw3"]), &strings(&["azw3"])),
            strings(&["pdf", "epub"])
        );
        // 大小写、前导点、空白都归一化
        assert_eq!(
            format_priority(&strings(&[" .EPUB ", "PDF"]), &strings(&[".pdf"])),
            strings(&["epub"])
        );
        // 配置里全被禁用 -> 退回内置顺序（去掉禁用项）
        assert_eq!(
            format_priority(&strings(&["pdf"]), &strings(&["pdf", "azw3"])),
            default_format_priority()
                .into_iter()
                .filter(|x| x != "pdf" && x != "azw3")
                .collect::<Vec<_>>()
        );
        // 内置顺序也全被禁用 -> 完整内置顺序
        let all = strings(FORMAT_ORDER);
        assert_eq!(format_priority(&[], &all), all);
        // 空配置项被忽略
        assert_eq!(
            format_priority(&strings(&["", "  ", "epub"]), &[]),
            strings(&["epub"])
        );
    }

    #[test]
    fn pick_best_follows_format_order_then_rating() {
        let cards = vec![
            card("书", "/b/epub", "epub", 4.0, "chinese"),
            card("书", "/b/pdf", "pdf", 5.0, "chinese"),
        ];
        // 默认 epub 优先，评分再高也不越过格式
        let best = pick_best(&cards, None, &[]).unwrap();
        assert_eq!(best["extension"], "epub");
        assert_eq!(best["href"], "/b/epub");

        // prefer 把指定格式提到最前
        let best = pick_best(&cards, Some("pdf"), &[]).unwrap();
        assert_eq!(best["extension"], "pdf");

        // 禁用 epub 后落到 pdf
        let best = pick_best(&cards, None, &strings(&["epub"])).unwrap();
        assert_eq!(best["extension"], "pdf");

        // prefer 写法宽松（大小写/前导点），也允许直接传 &str
        let best = pick_best(&cards, Some(".PDF"), &[]).unwrap();
        assert_eq!(best["extension"], "pdf");
        let best = pick_best(&cards, "pdf", &[]).unwrap();
        assert_eq!(best["extension"], "pdf");
    }

    #[test]
    fn pick_best_ranks_within_same_format() {
        let cards = vec![
            card("书", "/b/english", "epub", 5.0, "english"),
            card("书", "/b/chinese", "epub", 4.5, "chinese"),
        ];
        // 4.5*10 + 6 = 51 > 5.0*10 = 50，中文优先
        let best = pick_best(&cards, None, &[]).unwrap();
        assert_eq!(best["href"], "/b/chinese");

        let cards = vec![
            card("书", "/b/low", "epub", 4.0, "english"),
            card("书", "/b/high", "epub", 4.5, "english"),
        ];
        let best = pick_best(&cards, None, &[]).unwrap();
        assert_eq!(best["href"], "/b/high", "同格式评分高的胜出");

        // 同分保持原顺序（与 Python max 的 first-wins 一致）
        let cards = vec![
            card("书", "/b/first", "epub", 4.8, "chinese"),
            card("书", "/b/second", "epub", 4.8, "chinese"),
        ];
        assert_eq!(pick_best(&cards, None, &[]).unwrap()["href"], "/b/first");
    }

    #[test]
    fn pick_best_filters_unusable_and_accepts_url() {
        let cards = vec![
            json!({"title": "", "href": "/b/empty-title", "extension": "epub"}),
            json!({"title": "有标题没链接", "extension": "epub"}),
            json!({"title": "只有 url", "url": "/b/url", "extension": "pdf", "rating": "4.2"}),
            json!({"href": "/b/no-title", "extension": "epub"}),
        ];
        let best = pick_best(&cards, None, &[]).unwrap();
        assert_eq!(best["url"], "/b/url");
        assert!(pick_best(&[], None, &[]).is_none());
        assert!(pick_best(&cards[..2], None, &[]).is_none());
    }

    #[test]
    fn pick_best_falls_back_to_all_when_format_not_in_order() {
        let cards = vec![
            card("书", "/b/unknown", "cbz", 4.0, "chinese"),
            card("书", "/b/disabled", "pdf", 4.0, "english"),
        ];
        // 禁用 pdf 后 order 只剩 epub，两个都不在 order 里 -> 退回全部可用按评分/语言挑
        let best = pick_best(&cards, None, &strings(&["epub", "pdf"])).unwrap();
        assert_eq!(best["extension"], "cbz", "可用格式里按评分/语言挑");
    }

    // ------------------------------------------------------------ 文件名

    #[test]
    fn sanitize_filename_cases() {
        assert_eq!(
            sanitize_filename("a/b:c*d?\"e<f>g|h", "epub"),
            "a_b_c_d__e_f_g_h.epub"
        );
        assert_eq!(sanitize_filename("  三体  ", "pdf"), "三体.pdf");
        assert_eq!(sanitize_filename("   ", "epub"), "book.epub");
        assert_eq!(sanitize_filename("...", "epub"), "book.epub");
        assert_eq!(
            sanitize_filename("tab\there\nline", "txt"),
            "tab_here_line.txt"
        );
        assert_eq!(sanitize_filename("book", ""), "book.bin");
        let long = "长".repeat(200);
        let cleaned = sanitize_filename(&long, "epub");
        assert_eq!(
            cleaned.chars().take(120).collect::<String>(),
            "长".repeat(120)
        );
        assert!(cleaned.ends_with(".epub"));
    }

    #[test]
    fn tidy_filename_strips_mirror_suffixes() {
        assert_eq!(
            tidy_filename("Book Name (z-lib.org).epub"),
            "Book Name.epub"
        );
        assert_eq!(tidy_filename("Book (z-library, 2024).pdf"), "Book.pdf");
        assert_eq!(tidy_filename("Book (1lib).epub"), "Book.epub");
        assert_eq!(tidy_filename("Book (b-ok.cc).txt"), "Book.txt");
        assert_eq!(tidy_filename("plain book.epub"), "plain book.epub");
        assert_eq!(tidy_filename("dir/Book (z-lib.org).epub"), "Book.epub");
        assert_eq!(
            tidy_filename("  spaced   title  .epub"),
            "spaced title.epub"
        );
    }

    #[test]
    fn filename_from_disposition_variants() {
        let disp =
            "attachment; filename*=UTF-8''%E4%B8%AD%E6%96%87%20%E4%B9%A6%20%28z-lib.org%29.epub";
        assert_eq!(
            filename_from_disposition(disp, "fallback", "epub"),
            "中文 书.epub"
        );
        assert_eq!(
            filename_from_disposition(
                "attachment; filename=\"faketestbook.epub\"",
                "fallback",
                "epub"
            ),
            "faketestbook.epub"
        );
        assert_eq!(
            filename_from_disposition("attachment; filename=book.pdf", "fallback", "pdf"),
            "book.pdf"
        );
        // 没有扩展名 -> 回退 fallback + sanitize
        assert_eq!(
            filename_from_disposition("attachment; filename=\"noext\"", "My:Book", "epub"),
            "My_Book.epub"
        );
        assert_eq!(
            filename_from_disposition("", "My/Book", "pdf"),
            "My_Book.pdf"
        );
        assert_eq!(
            filename_from_disposition(
                "attachment; filename*=UTF-8''Gro%C3%9Fe%20Buch.epub",
                "x",
                "epub"
            ),
            "Große Buch.epub"
        );
    }

    #[test]
    fn unique_path_increments_and_skips_existing() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let first = unique_path(path, "book.epub");
        assert_eq!(first.file_name().unwrap(), "book.epub");
        std::fs::write(&first, b"x").unwrap();

        let second = unique_path(path, "book.epub");
        assert_eq!(second.file_name().unwrap(), "book (2).epub");
        std::fs::write(&second, b"x").unwrap();

        let third = unique_path(path, "book.epub");
        assert_eq!(third.file_name().unwrap(), "book (3).epub");

        // 无扩展名
        let noext = unique_path(path, "README");
        std::fs::write(&noext, b"x").unwrap();
        assert_eq!(
            unique_path(path, "README").file_name().unwrap(),
            "README (2)"
        );
    }

    // ------------------------------------------------------------ 搜索卡片

    #[test]
    fn parse_search_cards_drops_template_placeholders() {
        // v3.5 AC1：模板未渲染的占位卡片（`${book.title}`）不是书。
        let html = r#"
        <html><body>
        <z-bookcard href="/book/9" extension="epub">
            <div slot="title">${book.title}</div><div slot="author">${book.author}</div>
        </z-bookcard>
        <z-bookcard href="/book/10" extension="epub">
            <div slot="title">正常书</div><div slot="author">作者</div>
        </z-bookcard>
        </body></html>
        "#;
        let cards = parse_search_cards(html);
        assert_eq!(cards.len(), 1, "模板占位卡片应被过滤：{cards:?}");
        assert_eq!(cards[0]["title"], "正常书");

        // 无 href 的纯模板条目同样识别。
        assert!(is_template_card(&json!({"title": "${book.title}"})));
        assert!(is_template_card(&json!({"title": "${book.title}", "book_id": ""})));
        assert!(!is_template_card(&json!({"title": "三体", "book_id": "12"})));
        assert!(!is_template_card(&json!({"title": "三体"})));
    }

    #[test]
    fn parse_search_cards_prefers_numeric_id_attribute() {
        // v3.10 AC2：搜索结果卡的 book id 在 `id=` 属性上（数字），
        // `href` 里只有 slug —— 必须优先取 `id`，否则详情页地址会是错的。
        let html = r#"<z-bookcard
            id="28147214"
            isbn=""
            href="/book/xy0m68k89N/%E5%9C%B0%E7%85%9E%E4%B8%83%E5%8D%81%E4%BA%8C%E5%8F%98.html"
            download="/dl/vXJbdp1pXy"
            extension="epub"
            rating="5.0"
            language="chinese">
            <div slot="title">地煞七十二变</div>
            <div slot="author">合阳祭酒</div>
        </z-bookcard>"#;
        let cards = parse_search_cards(html);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["book_id"], "28147214");
        assert_eq!(cards[0]["title"], "地煞七十二变");
        assert_eq!(cards[0]["author"], "合阳祭酒");
    }

    #[test]
    fn parse_search_cards_reads_book_id_from_href() {
        let cards = parse_search_cards(
            r#"<z-bookcard href="/book/777/xyz"><div slot="title">书库里的书</div></z-bookcard>"#,
        );
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["book_id"], "777");
    }

    #[test]
    fn parse_search_cards_handles_zbookcard_variants() {
        let html = r#"
        <html><body>
        <z-bookcard href="/book/1" extension="EPUB" rating="4.8" language="Chinese"
                    year="2024" publisher="Pub &amp; Co" filesize="1.2 MB">
            <div slot="title">三体 &amp; 续</div>
            <div slot="author">刘慈欣</div>
        </z-bookcard>
        <z-bookcard class="resItem" rating='4.2/5' extension='.pdf' href='/book/2'
                    language='english' year='2023'>
            <span slot=title>Second <b>Book</b></span>
            <span class="author">Some Author</span>
        </z-bookcard>
        <z-bookcard title="自闭合书" href="/book/3" extension="mobi"/>
        <z-bookcard></z-bookcard>
        </body></html>
        "#;
        let cards = parse_search_cards(html);
        assert_eq!(cards.len(), 3);

        assert_eq!(cards[0]["title"], "三体 & 续");
        assert_eq!(cards[0]["author"], "刘慈欣");
        assert_eq!(cards[0]["extension"], "epub");
        assert_eq!(cards[0]["rating"], 4.8);
        assert_eq!(cards[0]["language"], "chinese");
        assert_eq!(cards[0]["year"], "2024");
        assert_eq!(cards[0]["publisher"], "Pub & Co");
        assert_eq!(cards[0]["filesize"], "1.2 MB");
        assert_eq!(cards[0]["href"], "/book/1");
        assert_eq!(cards[0]["url"], "/book/1");

        assert_eq!(cards[1]["title"], "Second Book");
        assert_eq!(cards[1]["author"], "Some Author");
        assert_eq!(cards[1]["extension"], "pdf");
        assert_eq!(cards[1]["rating"], 4.2);
        assert_eq!(cards[1]["language"], "english");

        assert_eq!(cards[2]["title"], "自闭合书");
        assert_eq!(cards[2]["extension"], "mobi");
        assert_eq!(cards[2]["href"], "/book/3");
    }

    #[test]
    fn parse_search_cards_falls_back_to_book_links() {
        let html = r#"
        <div class="book-item"><a href="/book/9">Fallback Book</a></div>
        <a href="/book/9">Fallback Book (dup)</a>
        <a href="/help">not a book</a>
        <a title="Only Title" href="/book/10"></a>
        "#;
        let cards = parse_search_cards(html);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0]["title"], "Fallback Book");
        assert_eq!(cards[0]["href"], "/book/9");
        assert_eq!(cards[1]["title"], "Only Title");
        assert_eq!(cards[1]["href"], "/book/10");
        assert!(parse_search_cards("<html>no cards</html>").is_empty());
    }

    #[test]
    fn parse_search_cards_extracts_cover_and_skips_svg() {
        // v3.4 AC5：`<z-bookcard>` 内部第一张封面图作为 `cover`；
        // 只有装饰图（.svg）时 cover 为空串，不编造。
        let html = r#"
        <z-bookcard href="/book/1" extension="epub"><div slot="title">有封皮</div>
            <img src="img/y.svg"><img src="https://cdn-zlib.example/c/1.jpg"></z-bookcard>
        <z-bookcard href="/book/2" extension="epub"><div slot="title">只有装饰图</div>
            <img src="img/y.svg"></z-bookcard>
        "#;
        let cards = parse_search_cards(html);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0]["cover"], "https://cdn-zlib.example/c/1.jpg");
        assert_eq!(cards[1]["cover"], "");
    }

    // ------------------------------------------------------------ 额度

    #[test]
    fn parse_quota_html_standard_and_nested() {
        let html = r#"
        <div class="dstats-info">
            <div class="d-count"><span>2</span> / <span>10</span></div>
            <div class="d-reset"> 6 小时  后重置 </div>
        </div>
        "#;
        let quota = parse_quota_html(html).unwrap();
        assert_eq!(quota.used, 2);
        assert_eq!(quota.limit, 10);
        assert_eq!(quota.remaining, 8);
        assert_eq!(quota.reset_text, "6 小时 后重置");
        assert!(!quota.checked_at.is_empty());

        // used > limit 时 remaining 不小于 0
        let quota = parse_quota_html(
            r#"<div class="dstats-info"><span class="d-count"> 12 / 10</span></div>"#,
        )
        .unwrap();
        assert_eq!(quota.remaining, 0);
    }

    #[test]
    fn parse_quota_html_fallbacks() {
        // 只有容器，没有 d-count 类
        let quota = parse_quota_html(r#"<div class="dstats-info"><span>3/7</span></div>"#).unwrap();
        assert_eq!((quota.used, quota.limit, quota.remaining), (3, 7, 4));
        assert_eq!(quota.reset_text, "");

        // data-used / data-limit 属性兜底
        let quota =
            parse_quota_html(r#"<section data-used="1" data-limit="5"></section>"#).unwrap();
        assert_eq!((quota.used, quota.limit, quota.remaining), (1, 5, 4));

        assert!(parse_quota_html("<html><body>登录</body></html>").is_none());
    }

    // ------------------------------------------------------------ 下载链接 / 拒绝判断

    #[test]
    fn resolve_download_url_prefers_direct_and_extension() {
        let html = r#"
        <a class="dlButton" href="/dl/pdf-token">PDF download</a>
        <a class="dlButton" href="/dl/epub-token">epub download</a>
        <a href="/users/downloads?download_location=%2Fdl%2Fviewer-token">Read Online</a>
        "#;
        assert_eq!(
            resolve_download_url(html, "epub", "https://z-lib.by"),
            "https://z-lib.by/dl/epub-token"
        );
        assert_eq!(
            resolve_download_url(html, "mobi", "https://z-lib.by"),
            "https://z-lib.by/dl/pdf-token",
            "没有匹配格式时取第一个 /dl/ 链接"
        );
    }

    #[test]
    fn resolve_download_url_fallbacks() {
        // download_location 兜底
        let html = r#"<a href="/book/1?download_location=%2Fdl%2Ftoken%3Fx%3D1">Read</a>"#;
        assert_eq!(
            resolve_download_url(html, "epub", "https://z-lib.by"),
            "https://z-lib.by/dl/token?x=1"
        );

        // 非 <a> 的 data-href 兜底
        let html = r#"<div data-href="/dl/token9"></div>"#;
        assert_eq!(
            resolve_download_url(html, "epub", "https://z-lib.by"),
            "https://z-lib.by/dl/token9"
        );

        // JS 转义斜杠 + 绝对地址
        let html = r#"<script>var u = "https:\/\/z-lib.by\/dl\/tok";</script>"#;
        assert_eq!(
            resolve_download_url(html, "epub", "https://z-lib.by"),
            "https://z-lib.by/dl/tok"
        );

        // 词干里带 /dl/ 但没有真实路径 -> 空
        assert_eq!(
            resolve_download_url("<p>no link here</p>", "epub", "https://z-lib.by"),
            ""
        );
    }

    #[test]
    fn absolute_url_and_percent_decode() {
        assert_eq!(
            absolute_url("/dl/token", "https://z-lib.by/"),
            "https://z-lib.by/dl/token"
        );
        assert_eq!(
            absolute_url("dl/token", "https://z-lib.by"),
            "https://z-lib.by/dl/token"
        );
        assert_eq!(
            absolute_url("https://other/dl/token", "https://z-lib.by"),
            "https://other/dl/token"
        );
        assert_eq!(absolute_url("", "https://z-lib.by"), "");
        assert_eq!(percent_decode("%E4%B8%AD%E6%96%87%20a+b"), "中文 a+b");
        assert_eq!(percent_decode("%E4%B8"), "\u{FFFD}");
    }

    #[test]
    fn is_rejection_detects_html_and_json() {
        assert!(is_rejection("text/html; charset=utf-8", b"anything"));
        assert!(is_rejection("application/json", b"{}"));
        assert!(is_rejection("", b"  <!DOCTYPE html><html>"));
        assert!(is_rejection("", b"\n<html><body>login</body></html>"));
        assert!(!is_rejection("application/epub+zip", b"PK\x03\x04fake"));
        assert!(!is_rejection("application/octet-stream", b"PK\x03\x04"));
        assert!(!is_rejection("", b"plain text"));
    }

    #[test]
    fn errors_are_chinese() {
        let err = NetError::Login("邮箱或密码不对".into());
        assert!(err.to_string().contains("登录 Z-Library 失败"));
        assert!(err.to_string().contains("邮箱或密码不对"));
        let err = NetError::HttpStatus {
            status: 403,
            message: "搜索请求失败".into(),
        };
        assert!(err.to_string().contains("HTTP 403"));
        assert!(err.to_string().contains("搜索请求失败"));
        assert!(NetError::NotLoggedIn.to_string().contains("登录已失效"));
    }

    // ------------------------------------------------------------ 本地 mock 服务器

    struct MockServer {
        base: String,
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl MockServer {
        fn start<F>(handler: F) -> Self
        where
            F: Fn(tiny_http::Request) + Send + Sync + 'static,
        {
            let server = tiny_http::Server::http("127.0.0.1:0").expect("启动 mock 服务失败");
            let base = match server.server_addr() {
                tiny_http::ListenAddr::IP(addr) => format!("http://{addr}"),
                _ => panic!("unexpected listen addr"),
            };
            let stop = Arc::new(AtomicBool::new(false));
            let stop_thread = stop.clone();
            let handle = std::thread::spawn(move || {
                while !stop_thread.load(Ordering::SeqCst) {
                    match server.recv_timeout(Duration::from_millis(30)) {
                        Ok(Some(request)) => handler(request),
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
            });
            Self {
                base,
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn respond(req: tiny_http::Request, status: u16, headers: Vec<(&str, String)>, body: Vec<u8>) {
        let mut response =
            tiny_http::Response::from_data(body).with_status_code(tiny_http::StatusCode(status));
        for (name, value) in headers {
            if let Ok(header) = tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()) {
                response = response.with_header(header);
            }
        }
        let _ = req.respond(response);
    }

    fn respond_html(req: tiny_http::Request, status: u16, html: &str) {
        respond(
            req,
            status,
            vec![("Content-Type", "text/html; charset=utf-8".to_string())],
            html.as_bytes().to_vec(),
        );
    }

    fn header_value(req: &tiny_http::Request, name: &str) -> String {
        req.headers()
            .iter()
            .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str().to_string())
            .unwrap_or_default()
    }

    const LOGIN_HTML: &str = r#"<!doctype html>
<html><body>
<form id="loginForm" action="/login" method="post">
  <input type="hidden" name="_token" value="csrf123">
  <input type="email" name="email" value="">
  <input type="password" name="password" value="">
  <button type="submit" name="submit" value="Login">登录</button>
</form>
</body></html>"#;

    #[test]
    fn mock_login_search_quota_and_download_roundtrip() {
        let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let cap = captured.clone();
        let server = MockServer::start(move |mut req| {
            let method = req.method().as_str().to_string();
            let url = req.url().to_string();
            let path = url.split('?').next().unwrap_or("").to_string();
            let cookie = header_value(&req, "Cookie");
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            cap.lock()
                .unwrap()
                .push(format!("{method} {path} cookie={cookie} body={body}"));

            match (method.as_str(), path.as_str()) {
                ("GET", "/login") => {
                    respond(
                        req,
                        200,
                        vec![
                            ("Content-Type", "text/html; charset=utf-8".into()),
                            ("Set-Cookie", "csrf=cookie123; Path=/".into()),
                        ],
                        LOGIN_HTML.as_bytes().to_vec(),
                    );
                }
                ("POST", "/login") => {
                    respond(
                        req,
                        302,
                        vec![
                            ("Location", "/profile/42".into()),
                            (
                                "Set-Cookie",
                                "remix_userkey=secretkey; Path=/; HttpOnly".into(),
                            ),
                            ("Set-Cookie", "remix_userid=42; Path=/".into()),
                        ],
                        Vec::new(),
                    );
                }
                ("GET", "/profile") | ("GET", "/profile/42") => {
                    respond_html(req, 200, "<html><body><h1>个人页</h1></body></html>");
                }
                ("GET", "/users/downloads") => {
                    respond_html(
                        req,
                        200,
                        r#"<html><body>
                        <div class="dstats-info">
                          <div class="d-count"><span>2</span> / <span>10</span></div>
                          <div class="d-reset">6 小时后重置</div>
                        </div></body></html>"#,
                    );
                }
                ("GET", p) if p.starts_with("/s/") => {
                    respond_html(
                        req,
                        200,
                        r#"<html><body>
                        <z-bookcard href="/book/12345" extension="pdf" rating="5.0" language="english">
                          <div slot="title">假测试书</div><div slot="author">另一个作者</div>
                        </z-bookcard>
                        <z-bookcard href="/book/12345" extension="epub" rating="4.8" language="chinese">
                          <div slot="title">假测试书</div><div slot="author">某作者</div>
                        </z-bookcard>
                        </body></html>"#,
                    );
                }
                ("GET", "/book/12345") => {
                    respond_html(
                        req,
                        200,
                        r#"<html><body>
                        <a class="dlButton" href="/dl/token123">epub download</a>
                        <a href="/book/12345?download_location=%2Fdl%2Fviewer">Read Online</a>
                        </body></html>"#,
                    );
                }
                ("GET", "/dl/token123") => {
                    if !cookie.contains("remix_userkey=secretkey") {
                        respond_html(req, 403, "<html>forbidden</html>");
                        return;
                    }
                    respond(
                        req,
                        200,
                        vec![
                            ("Content-Type", "application/epub+zip".into()),
                            (
                                "Content-Disposition",
                                "attachment; filename=\"faketestbook.epub\"".into(),
                            ),
                        ],
                        b"PK\x03\x04fake-epub-content".to_vec(),
                    );
                }
                _ => respond_html(req, 404, "<html>not found</html>"),
            }
        });

        let client = ZlibClient::new(&server.base, "user@example.com", "pw");
        assert!(!client.is_logged_in());

        let login = client.login().expect("登录应成功");
        assert_eq!(login.address, server.base);
        assert_eq!(login.email, "user@example.com");
        assert_eq!(login.quota.used, 2);
        assert_eq!(login.quota.limit, 10);
        assert_eq!(login.quota.remaining, 8);
        assert_eq!(login.quota.reset_text, "6 小时后重置");
        assert!(!login.quota.checked_at.is_empty());
        assert_eq!(
            login.cookies.get("remix_userkey").map(|s| s.as_str()),
            Some("secretkey")
        );
        assert_eq!(
            login.cookies.get("csrf").map(|s| s.as_str()),
            Some("cookie123")
        );
        assert!(client.is_logged_in());

        {
            let logs = captured.lock().unwrap();
            let post_login = logs
                .iter()
                .find(|line| line.starts_with("POST /login"))
                .expect("应 POST /login");
            assert!(post_login.contains("_token=csrf123"), "{post_login}");
            assert!(
                post_login.contains("email=user%40example.com"),
                "{post_login}"
            );
            assert!(post_login.contains("password=pw"), "{post_login}");
            assert!(post_login.contains("submit=Login"), "{post_login}");
            let profile = logs
                .iter()
                .find(|line| line.starts_with("GET /profile"))
                .expect("应 GET /profile 验证");
            assert!(profile.contains("remix_userkey=secretkey"), "{profile}");
        }

        let cards = client.search("假测试书").expect("搜索应成功");
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0]["extension"], "pdf");
        assert_eq!(cards[1]["title"], "假测试书");
        assert_eq!(cards[1]["author"], "某作者");
        assert_eq!(cards[1]["rating"], 4.8);
        assert_eq!(cards[1]["href"], "/book/12345");
        assert_eq!(cards[1]["url"], "/book/12345");
        assert!(cards[1]["language"] == "chinese");

        let quota = client.quota().expect("额度应可读");
        assert_eq!(quota.remaining, 8);

        let dir = tempdir().unwrap();
        let result = client
            .download_title("假测试书", dir.path(), Some("epub"))
            .expect("下载流程应成功");
        assert!(result.ok, "{result:?}");
        assert_eq!(result.title, "假测试书");
        assert_eq!(result.author, "某作者");
        assert_eq!(result.ext, "epub");
        assert_eq!(result.rating, 4.8);
        assert_eq!(result.size, b"PK\x03\x04fake-epub-content".len() as u64);
        let target = std::path::PathBuf::from(&result.file);
        assert_eq!(target.file_name().unwrap(), "faketestbook.epub");
        assert!(target.exists());
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"PK\x03\x04fake-epub-content"
        );

        // 再下一次同名书：不能覆盖已有文件
        let again = client
            .download_title("假测试书", dir.path(), Some("epub"))
            .expect("第二次下载应成功");
        assert!(again.ok);
        assert_eq!(
            std::path::Path::new(&again.file).file_name().unwrap(),
            "faketestbook (2).epub"
        );
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"PK\x03\x04fake-epub-content"
        );

        // 下载请求确实带了登录 Cookie
        let logs = captured.lock().unwrap();
        let dl = logs
            .iter()
            .find(|line| line.starts_with("GET /dl/token123"))
            .expect("应请求 /dl/token123");
        assert!(dl.contains("remix_userkey=secretkey"), "{dl}");
    }

    #[test]
    fn mock_login_failure_reports_chinese_error() {
        let server = MockServer::start(move |mut req| {
            let method = req.method().as_str().to_string();
            let path = req.url().split('?').next().unwrap_or("").to_string();
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            match (method.as_str(), path.as_str()) {
                ("GET", "/login") => respond_html(req, 200, LOGIN_HTML),
                ("POST", "/login") => respond_html(req, 200, LOGIN_HTML),
                _ => respond_html(req, 404, "<html>not found</html>"),
            }
        });
        let client = ZlibClient::new(&server.base, "wrong@example.com", "bad");
        let err = client.login().unwrap_err();
        let text = err.to_string();
        assert!(text.contains("登录 Z-Library 失败"), "{text}");
        assert!(text.contains("登录未成功"), "{text}");
        assert!(text.contains("邮箱密码或入口地址"), "{text}");
        assert!(!client.is_logged_in());
    }

    #[test]
    fn mock_download_rejects_html_response() {
        let server = MockServer::start(move |mut req| {
            let method = req.method().as_str().to_string();
            let path = req.url().split('?').next().unwrap_or("").to_string();
            let mut _body = String::new();
            let _ = req.as_reader().read_to_string(&mut _body);
            match (method.as_str(), path.as_str()) {
                ("GET", "/login") => respond_html(req, 200, LOGIN_HTML),
                ("POST", "/login") => respond(
                    req,
                    302,
                    vec![
                        ("Location", "/profile/1".into()),
                        ("Set-Cookie", "remix_userkey=key; Path=/".into()),
                    ],
                    Vec::new(),
                ),
                ("GET", "/profile") => respond_html(req, 200, "<html>profile</html>"),
                ("GET", p) if p.starts_with("/s/") => respond_html(
                    req,
                    200,
                    r#"<z-bookcard href="/book/html" extension="epub" rating="4.0" language="chinese">
                       <div slot="title">某书</div></z-bookcard>"#,
                ),
                ("GET", "/book/html") => respond_html(
                    req,
                    200,
                    r#"<a class="dlButton" href="/dl/html">epub download</a>"#,
                ),
                ("GET", "/dl/html") => respond_html(req, 200, "<html><body>请先登录</body></html>"),
                _ => respond_html(req, 404, "<html>not found</html>"),
            }
        });
        let client = ZlibClient::new(&server.base, "a@b.c", "pw");
        let dir = tempdir().unwrap();
        let result = client
            .download_title("某书", dir.path(), Some("epub"))
            .unwrap();
        assert!(!result.ok);
        let error = result.error;
        assert!(error.contains("下载返回网页而非文件"), "{error}");
        assert!(error.contains("text/html"), "{error}");
        assert!(error.contains("登录失效或额度用尽"), "{error}");
        assert!(error.contains("请先登录"), "{error}");
        // 不该写出文件
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn mock_quota_auto_logs_in_when_anonymous() {
        let logged_in = Arc::new(AtomicBool::new(false));
        let flag = logged_in.clone();
        let server = MockServer::start(move |mut req| {
            let method = req.method().as_str().to_string();
            let path = req.url().split('?').next().unwrap_or("").to_string();
            let cookie = header_value(&req, "Cookie");
            let mut _body = String::new();
            let _ = req.as_reader().read_to_string(&mut _body);
            match (method.as_str(), path.as_str()) {
                ("GET", "/login") => respond_html(req, 200, LOGIN_HTML),
                ("POST", "/login") => {
                    flag.store(true, Ordering::SeqCst);
                    respond(
                        req,
                        302,
                        vec![
                            ("Location", "/profile/7".into()),
                            ("Set-Cookie", "remix_userkey=k7; Path=/".into()),
                        ],
                        Vec::new(),
                    );
                }
                ("GET", "/profile") => respond_html(req, 200, "<html>profile</html>"),
                ("GET", "/users/downloads") => {
                    if !cookie.contains("remix_userkey=k7") {
                        respond_html(req, 200, LOGIN_HTML);
                    } else {
                        respond_html(
                            req,
                            200,
                            r#"<div class="dstats-info"><div class="d-count">1/5</div><div class="d-reset">明天重置</div></div>"#,
                        );
                    }
                }
                _ => respond_html(req, 404, "<html>not found</html>"),
            }
        });
        let client = ZlibClient::new(&server.base, "a@b.c", "pw");
        assert!(!client.is_logged_in());
        let quota = client.quota().expect("会话过期时应自动登录重试");
        assert_eq!((quota.used, quota.limit, quota.remaining), (1, 5, 4));
        assert_eq!(quota.reset_text, "明天重置");
        assert!(logged_in.load(Ordering::SeqCst));
    }

    // ------------------------------------------------------------ 浏览器检查挑战

    /// 真实 503 挑战页的精简版（结构与 z-lib.by 返回的一致：混淆数组 + 左转次数 + sha1 找答案）。
    const BROWSER_CHECK_HTML: &str = r#"<!DOCTYPE html><html><head><title>Checking your browser ...</title></head><body><script>const a0_0x2a54=['96E89A71AC474AFC06B7284A1119A5204D557FD7','c_token=','array'];(function(_0x41abf3,_0x2a548e){const _0x4457dc=function(_0x804ad2){while(--_0x804ad2){_0x41abf3['push'](_0x41abf3['shift']());}};_0x4457dc(++_0x2a548e);}(a0_0x2a54,0x178));let i=0x0;let n1=parseInt('0x'+c[0x0]);while(!![]){let s=s1['array'](c+i);if((s[n1]===0xb0)&&(s[n1+0x1]===0xb)){document['cookie']='c_token='+c+i+'; path=/';window.location.reload();break;}i++;}}</script></body></html>"#;

    #[test]
    fn browser_check_challenge_is_solved() {
        let (name, answer, c_time) =
            solve_browser_check(BROWSER_CHECK_HTML, Duration::from_millis(250))
                .expect("应能解出挑战答案");
        assert_eq!(name, "c_token");
        assert!(answer.starts_with("96E89A71AC474AFC06B7284A1119A5204D557FD7"));
        let digest =
            ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, answer.as_bytes());
        assert_eq!(digest.as_ref()[9], 0xB0);
        assert_eq!(digest.as_ref()[10], 0x0B);
        assert_eq!(c_time, "0.250");

        // 同一套字符串换一个初始顺序和左转次数，转完结果一致，答案也一样。
        let rotated = BROWSER_CHECK_HTML
            .replace(
                "['96E89A71AC474AFC06B7284A1119A5204D557FD7','c_token=','array']",
                "['array','96E89A71AC474AFC06B7284A1119A5204D557FD7','c_token=']",
            )
            .replace("a0_0x2a54,0x178", "a0_0x2a54,0x2");
        let (_, answer2, _) =
            solve_browser_check(&rotated, Duration::from_millis(250)).expect("换顺序也应解出");
        assert_eq!(answer2, answer);

        assert!(is_browser_check(BROWSER_CHECK_HTML));
        assert!(solve_browser_check("<html>不是挑战页</html>", Duration::from_secs(1)).is_none());
    }

    #[test]
    fn mock_browser_check_is_solved_and_retried() {
        let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let cap = captured.clone();
        let server = MockServer::start(move |req| {
            let url = req.url().to_string();
            let cookie = header_value(&req, "Cookie");
            cap.lock().unwrap().push(format!("{url} cookie={cookie}"));
            let token = cookie
                .split(';')
                .filter_map(|part| part.trim().strip_prefix("c_token="))
                .next()
                .unwrap_or("");
            let solved = token.starts_with("96E89A71AC474AFC06B7284A1119A5204D557FD7") && {
                let d =
                    ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, token.as_bytes());
                d.as_ref()[9] == 0xB0 && d.as_ref()[10] == 0x0B
            };
            if !solved {
                respond(
                    req,
                    503,
                    vec![
                        ("Content-Type", "text/html; charset=utf-8".into()),
                        ("Set-Cookie", "bsrv=abc123; path=/".into()),
                    ],
                    BROWSER_CHECK_HTML.as_bytes().to_vec(),
                );
                return;
            }
            respond_html(
                req,
                200,
                r#"<html><body>
                <z-bookcard href="/book/12345" extension="epub" rating="4.8" language="chinese">
                  <div slot="title">假测试书</div><div slot="author">某作者</div>
                </z-bookcard>
                </body></html>"#,
            );
        });

        let client = ZlibClient::new(&server.base, "", "");
        let cards = client
            .search("假测试书")
            .expect("解出浏览器检查后搜索应成功");
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["title"], "假测试书");

        let logs = captured.lock().unwrap();
        assert_eq!(logs.len(), 2, "{logs:?}");
        assert!(
            !logs[0].contains("c_token="),
            "第一次不该带答案：{}",
            logs[0]
        );
        assert!(
            logs[1].contains("c_token=96E8"),
            "重试应带答案：{}",
            logs[1]
        );
        assert!(logs[1].contains("c_time="), "重试应带耗时：{}", logs[1]);
        assert!(
            logs[1].contains("bsrv=abc123"),
            "重试应带上挑战页给的 Cookie：{}",
            logs[1]
        );
    }

    // ------------------------------------------------------------ 推荐 / 书库 / 下载历史

    #[test]
    fn parse_zrecommend_seed_ids_from_home() {
        let html = r#"<a href="/users/zrecommended#110,220,330">Z-Recommend</a>"#;
        assert_eq!(parse_zrecommend_seed_ids(html), vec!["110", "220", "330"]);
        assert!(parse_zrecommend_seed_ids("<html></html>").is_empty());
    }

    #[test]
    fn parse_cover_cards_skips_decorative_images() {
        let html = r#"
        <div class="cover"><z-cover id="11" isbn="978" author="作者甲" title="中文热书">
            <img src="img/y.svg"><img src="https://cdn-zlib.example/c/11.jpg">
        </z-cover></div>
        <div class="cover"><z-cover id="22" author="Bob" title="Popular Book"><img src="/covers/22.jpg"></z-cover></div>
        "#;
        let items = parse_cover_cards(html);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["title"], "中文热书");
        assert_eq!(items[0]["cover"], "https://cdn-zlib.example/c/11.jpg");
        assert_eq!(items[0]["book_id"], "11");
        assert_eq!(items[0]["language"], "chinese");
        assert_eq!(items[1]["language"], "english");
        assert_eq!(items[1]["cover"], "/covers/22.jpg");
    }

    #[test]
    fn parse_history_rows_reads_title_id_and_date() {
        let html = r#"
        <table><tr class="dstats-row" data-item_id="55">
          <td>1</td>
          <td><a href="/book/55/abc">三体</a></td>
          <td>2024-01-02</td>
        </tr>
        <tr class="dstats-row"><td>2</td><td><a href="/book/66/def">The Book</a></td><td>2024-02-03 10:00</td></tr>
        <tr><td>noise</td></tr></table>
        "#;
        let rows = parse_history_rows(html);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["title"], "三体");
        assert_eq!(rows[0]["book_id"], "55");
        assert_eq!(rows[0]["date"], "2024-01-02");
        assert_eq!(rows[1]["book_id"], "66");
        assert!(parse_history_rows("<html></html>").is_empty());
    }

    #[test]
    fn mock_zrecommend_posts_json_and_parses_books() {
        let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let cap = captured.clone();
        let server = MockServer::start(move |mut req| {
            let url = req.url().to_string();
            let method = req.method().as_str().to_string();
            let ct = header_value(&req, "Content-Type");
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            cap.lock()
                .unwrap()
                .push(format!("{method} {url} ct={ct} body={body}"));
            if url.contains("/papi/book/recommended/mosaic/30") {
                respond(
                    req,
                    200,
                    vec![("Content-Type", "application/json".into())],
                    r#"{"success":1,"books":[{"id":101,"isbn":"9781","url":"/book/101/x","title":"三体","author":"刘慈欣","cover":"/c/101.jpg"},{"id":102,"url":"/book/102/y","title":"Dune","author":"Frank"}]}"#.as_bytes().to_vec(),
                );
            } else {
                respond_html(req, 404, "");
            }
        });
        let client = ZlibClient::new(&server.base, "", "");
        let first = client
            .fetch_zrecommend(&["1".into(), "2".into()], 1)
            .unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0]["title"], "三体");
        assert_eq!(first[0]["cover"], format!("{}/c/101.jpg", server.base));
        assert_eq!(first[0]["language"], "chinese");
        assert_eq!(first[1]["language"], "english");
        let _ = client.fetch_zrecommend(&["1".into()], 2).unwrap();
        let logs = captured.lock().unwrap();
        assert!(
            logs[0].starts_with("POST /papi/book/recommended/mosaic/30 "),
            "{}",
            logs[0]
        );
        assert!(logs[0].contains("ct=application/json"), "{}", logs[0]);
        assert!(logs[0].contains("\"bookIds\":[\"1\",\"2\"]"), "{}", logs[0]);
        assert!(
            logs[1].contains("/papi/book/recommended/mosaic/30/2"),
            "{}",
            logs[1]
        );
    }

    #[test]
    fn mock_zrecommend_html_response_is_blocked() {
        let server = MockServer::start(|req| {
            respond_html(
                req,
                200,
                "<!doctype html><html>Checking your browser</html>",
            )
        });
        let client = ZlibClient::new(&server.base, "", "");
        let err = client.fetch_zrecommend(&["1".into()], 1).unwrap_err();
        assert!(matches!(err, NetError::Blocked(_)), "{err:?}");
    }

    #[test]
    fn mock_json_post_redirect_drops_body_and_method() {
        let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let cap = captured.clone();
        let server = MockServer::start(move |mut req| {
            let url = req.url().to_string();
            let method = req.method().as_str().to_string();
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            cap.lock()
                .unwrap()
                .push(format!("{method} {url} body={body}"));
            if url.starts_with("/papi/") {
                respond(req, 303, vec![("Location", "/next".into())], Vec::new());
            } else {
                respond(
                    req,
                    200,
                    vec![("Content-Type", "application/json".into())],
                    br#"{"success":1,"books":[]}"#.to_vec(),
                );
            }
        });
        let client = ZlibClient::new(&server.base, "", "");
        let out = client.fetch_zrecommend(&["1".into()], 1).unwrap();
        assert!(out.is_empty());
        let logs = captured.lock().unwrap();
        assert_eq!(logs.len(), 2, "{logs:?}");
        assert!(logs[0].starts_with("POST /papi/"), "{}", logs[0]);
        assert!(logs[1].starts_with("GET /next "), "{}", logs[1]);
        assert!(
            logs[1].ends_with("body="),
            "重定向后不该再带请求体：{}",
            logs[1]
        );
    }

    #[test]
    fn mock_mylibrary_requires_login_and_reads_book_id_from_href() {
        let server = MockServer::start(|req| {
            let url = req.url().to_string();
            if url.contains("page=1") {
                respond_html(
                    req,
                    200,
                    r#"<z-bookcard href="/book/777/xyz" extension="epub" rating="4.5" language="chinese"><div slot="title">书库里的书</div><div slot="author">某人</div><img src="/covers/777.jpg"></z-bookcard>"#,
                );
            } else {
                respond_html(req, 200, LOGIN_HTML);
            }
        });
        let anon = ZlibClient::new(&server.base, "", "");
        assert!(matches!(
            anon.fetch_mylibrary(1).unwrap_err(),
            NetError::NotLoggedIn
        ));

        let logged = ZlibClient::new(&server.base, "", "");
        *logged.profile_url.lock().unwrap() = format!("{}/profile/1", server.base);
        let cards = logged.fetch_mylibrary(1).unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["title"], "书库里的书");
        assert_eq!(cards[0]["book_id"], "777");
        assert_eq!(cards[0]["href"], format!("{}/book/777/xyz", server.base));
        assert_eq!(cards[0]["cover"], format!("{}/covers/777.jpg", server.base));
        assert!(matches!(
            logged.fetch_mylibrary(2).unwrap_err(),
            NetError::NotLoggedIn
        ));
    }

    #[test]
    fn mock_mylibrary_keeps_chinese_title_language_and_drops_template_card() {
        // v3.5 AC1：书库页里标题含汉字时以标题判语言（页面 language 不可信）；
        // 标题没有汉字时保留页面值；模板占位卡片不出现在书库里。
        let server = MockServer::start(|req| {
            respond_html(
                req,
                200,
                r#"<z-bookcard href="/book/777/xyz" extension="epub" language="english">
                <div slot="title">神墓：辰东作品</div><div slot="author">某作者</div></z-bookcard>
                <z-bookcard href="/book/778/abc" extension="epub" language="english">
                <div slot="title">13.67</div><div slot="author">某作者</div></z-bookcard>
                <z-bookcard href="/book/779/def" extension="epub">
                <div slot="title">${book.title}</div></z-bookcard>"#,
            )
        });
        let client = ZlibClient::new(&server.base, "", "");
        *client.profile_url.lock().unwrap() = format!("{}/profile/1", server.base);
        let cards = client.fetch_mylibrary(1).unwrap();
        assert_eq!(cards.len(), 2, "模板卡片应被丢弃：{cards:?}");
        let by_title: std::collections::HashMap<String, Value> = cards
            .iter()
            .map(|c| (c["title"].as_str().unwrap().to_string(), c.clone()))
            .collect();
        // 标题含汉字 → 以标题为准，判成中文。
        assert_eq!(by_title["神墓：辰东作品"]["language"], "chinese");
        // 标题无汉字 → 保留页面值 english。
        assert_eq!(by_title["13.67"]["language"], "english");
        assert_eq!(by_title["13.67"]["book_id"], "778");
    }

    #[test]
    fn mock_search_sends_year_from_and_parses_cards() {
        // v3.5 AC1：「全本」栏目预热要用 yearFrom 筛出近年成书（实测 102 → 34 条）。
        let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let cap = captured.clone();
        let server = MockServer::start(move |req| {
            cap.lock().unwrap().push(req.url().to_string());
            respond_html(
                req,
                200,
                r#"<z-bookcard href="/book/501/abc" extension="epub" rating="4.6">
                <div slot="title">斗破苍穹</div><div slot="author">天蚕土豆</div></z-bookcard>"#,
            );
        });
        let client = ZlibClient::new(&server.base, "", "");
        let cards = client.search_years("斗破苍穹", "2010", "").unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["title"], "斗破苍穹");
        assert_eq!(cards[0]["book_id"], "501");
        let logs = captured.lock().unwrap();
        assert_eq!(logs.len(), 1, "{logs:?}");
        assert!(logs[0].contains("yearFrom=2010"), "{}", logs[0]);
    }

    #[test]
    fn mock_search_without_years_omits_year_params() {
        // 老行为不变：不传年份时 URL 里不带 yearFrom / yearTo。
        let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let cap = captured.clone();
        let server = MockServer::start(move |req| {
            cap.lock().unwrap().push(req.url().to_string());
            respond_html(
                req,
                200,
                r#"<z-bookcard href="/book/502/abc"><div slot="title">正常书</div></z-bookcard>"#,
            );
        });
        let client = ZlibClient::new(&server.base, "", "");
        assert_eq!(client.search("正常书").unwrap().len(), 1);
        let logs = captured.lock().unwrap();
        assert_eq!(logs.len(), 1, "{logs:?}");
        assert!(!logs[0].contains("yearFrom"), "{}", logs[0]);
        assert!(!logs[0].contains("yearTo"), "{}", logs[0]);
    }

    #[test]
    fn mock_download_history_parses_rows_and_detects_login() {
        let server = MockServer::start(|req| {
            let url = req.url().to_string();
            if url.contains("page=1") {
                respond_html(
                    req,
                    200,
                    r#"<table><tr class="dstats-row" data-item_id="55"><td>1</td><td><a href="/book/55/abc">三体</a></td><td><img src="/covers/55.jpg"></td><td>2024-01-02</td></tr></table>"#,
                );
            } else {
                respond_html(req, 200, LOGIN_HTML);
            }
        });
        let client = ZlibClient::new(&server.base, "", "");
        let rows = client.fetch_download_history(1).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["title"], "三体");
        assert_eq!(rows[0]["book_id"], "55");
        assert_eq!(rows[0]["cover"], format!("{}/covers/55.jpg", server.base));
        assert!(matches!(
            client.fetch_download_history(2).unwrap_err(),
            NetError::NotLoggedIn
        ));
    }

    #[test]
    fn mock_popular_absolutizes_cover_and_link() {
        let server = MockServer::start(|req| {
            respond_html(
                req,
                200,
                r#"<z-cover id="11" author="作者甲" title="中文热书"><img src="img/y.svg"><img src="/covers/11.jpg"></z-cover>"#,
            )
        });
        let client = ZlibClient::new(&server.base, "", "");
        let items = client.fetch_popular().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["cover"], format!("{}/covers/11.jpg", server.base));
        assert_eq!(items[0]["url"], format!("{}/book/11", server.base));
    }

    /// 联网实测：首页种子 id + Z-Recommend 第 1 页 + 热门榜单。
    /// 默认跳过（CI 不联网）；本地跑：`cargo test -p dailybooks-net live_fetch_public -- --ignored --nocapture`
    #[test]
    #[ignore = "联网测试：需要能访问 Z-Library"]
    fn live_fetch_public_recommendations() {
        let client = ZlibClient::new("https://z-lib.by", "", "");
        let ids = client.fetch_zrecommend_seed_ids().expect("取种子 id 失败");
        let first = client.fetch_zrecommend(&ids, 1).expect("取 Z-Recommend 失败");
        let popular = client.fetch_popular().expect("取热门榜单失败");
        eprintln!(
            "种子 id={} 本；Z-Recommend 第 1 页 {} 本；热门 {} 本",
            ids.len(),
            first.len(),
            popular.len()
        );
        assert!(!ids.is_empty());
        assert!(!first.is_empty());
        assert!(!popular.is_empty());
    }


    // ------------------------------------------------------------ 下载加固

    #[test]
    fn zlib_family_hosts_are_recognised() {
        assert!(is_zlib_family_host("z-lib.by"));
        assert!(is_zlib_family_host("zh.z-lib.gs"));
        assert!(is_zlib_family_host("1lib.sk"));
        assert!(is_zlib_family_host("cdl.ncdn.ec"));
        assert!(!is_zlib_family_host("zh.fuckanthropic.ru"));
        assert!(!is_zlib_family_host("localhost"));
    }

    #[test]
    fn decoy_host_is_detected() {
        assert!(looks_like_decoy_host("https://zh.fuckanthropic.ru/x", "https://z-lib.by"));
        assert!(!looks_like_decoy_host("https://z-lib.by/book/1", "https://z-lib.by"));
        assert!(!looks_like_decoy_host("https://cdl.ncdn.ec/files/x.epub", "https://z-lib.by"));
    }

    #[test]
    fn cookies_are_not_sent_to_foreign_hosts() {
        let captured: Arc<Mutex<Vec<(String, String, String)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let cap = captured.clone();
        let server = MockServer::start(move |mut req| {
            let url = req.url().to_string();
            cap.lock()
                .unwrap()
                .push((
                    url.clone(),
                    header_value(&req, "Host"),
                    header_value(&req, "Cookie"),
                ));
            if url.starts_with("/dl/") {
                let location = format!("http://localhost:{}/file.epub", server_port(&req));
                respond(req, 302, vec![("Location", location)], Vec::new());
            } else {
                respond(req, 200, vec![], b"PK\x03\x04fake".to_vec());
            }
        });
        let client = ZlibClient::new(&server.base, "", "");
        client.set_cookie("remix_userkey", "secret");
        let resp = client
            .send_request(Method::GET, &format!("{}/dl/abc", server.base), None, 10.0)
            .unwrap();
        assert_eq!(resp.status, 200);
        let logs = captured.lock().unwrap();
        assert!(
            logs[0].2.contains("remix_userkey=secret"),
            "同域应带 Cookie：{:?}",
            logs[0]
        );
        assert!(logs[1].1.starts_with("localhost"), "应跳到另一个主机名：{:?}", logs[1]);
        assert!(logs[1].2.is_empty(), "跨域不该带 Cookie：{:?}", logs[1]);
    }

    fn server_port(req: &tiny_http::Request) -> u16 {
        // 从 Host 头里取端口，构造同端口但不同主机名的地址。
        let host = req
            .headers()
            .iter()
            .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case("Host"))
            .map(|h| h.value.as_str().to_string())
            .unwrap_or_default();
        host.rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(80)
    }

    #[test]
    fn detail_page_redirect_to_decoy_host_reports_chinese_error() {
        let server = MockServer::start(move |req| {
            let url = req.url().to_string();
            if url.starts_with("/s/") {
                respond_html(
                    req,
                    200,
                    r#"<z-bookcard href="/book/1" extension="epub" rating="4.5" language="chinese"><div slot="title">神墓</div></z-bookcard>"#,
                );
            } else if url.starts_with("/book/1") {
                let location = format!("http://localhost:{}/decoy", server_port(&req));
                respond(req, 302, vec![("Location", location)], Vec::new());
            } else {
                respond_html(req, 200, "<html><body>decoy</body></html>");
            }
        });
        let client = ZlibClient::new(&server.base, "", "");
        client.logged_in.store(true, Ordering::SeqCst);
        let err = client
            .download_title("神墓", &std::env::temp_dir(), None)
            .unwrap_err();
        let message = err.to_string();
        assert!(message.contains("异常域名"), "{message}");
        assert!(message.contains("localhost"), "{message}");
    }

}

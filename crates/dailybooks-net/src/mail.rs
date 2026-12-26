//! Magic Email：给 `blackbox@z-library.so` 发信，再从收件箱回信里提取 Z-Library 入口。
//!
//! - SMTP / IMAP 都是隐式 TLS（QQ / 163 邮箱：SMTP 465、IMAP 993），使用 rustls + webpki-roots；
//! - SMTP：EHLO → AUTH LOGIN（base64）→ MAIL FROM / RCPT TO / DATA → QUIT；
//! - IMAP：问候 → a1 LOGIN → a2 SELECT INBOX → a3 UID SEARCH → UID FETCH (BODY.PEEK[])；
//! - 正文与头部解析支持 RFC 2047 头部、quoted-printable / base64、multipart、HTML 转文本；
//! - 入口提取与回信筛选规则照 Python `backend/app/services/magic_email.py` 移植。

use base64::Engine;
use chrono::{DateTime, Local};
use encoding_rs::Encoding;
use regex::{Regex, RegexBuilder};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 收件人固定地址。
pub const TO_ADDRESS: &str = "blackbox@z-library.so";
/// 邮件主题（照 Python）。
pub const SUBJECT: &str = "Z-Library access link";
/// 邮件正文（照 Python）。
pub const BODY: &str = "你好，请把 Z-Library 的访问入口发给我，谢谢。";
/// 轮询收件箱间隔（秒）。
pub const POLL_INTERVAL: u64 = 10;
/// 连接 / 读写信箱超时（秒）。
pub const CONNECT_TIMEOUT: f64 = 20.0;
/// 回信时间允许比发信时间早的秒数（服务器时区 / 延迟）。
pub const LOOKBACK: f64 = 300.0;
/// 每次轮询最多看最近多少封新邮件。
pub const MAX_MESSAGES: usize = 30;

pub const ENTRY_HINTS: &[&str] = &["z-lib", "z-library", "zlibrary", "zlib", "1lib"];

/// 邮箱账号配置（密码只在本进程内存里使用，绝不返回/写日志）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MailAccount {
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub smtp_host: String,
    #[serde(default = "default_smtp_port")]
    pub smtp_port: i64,
    #[serde(default)]
    pub imap_host: String,
    #[serde(default = "default_imap_port")]
    pub imap_port: i64,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_true")]
    pub use_ssl: bool,
}

fn default_smtp_port() -> i64 {
    465
}
fn default_imap_port() -> i64 {
    993
}
fn default_true() -> bool {
    true
}

impl Default for MailAccount {
    fn default() -> Self {
        Self {
            email: String::new(),
            smtp_host: String::new(),
            smtp_port: default_smtp_port(),
            imap_host: String::new(),
            imap_port: default_imap_port(),
            password: String::new(),
            use_ssl: true,
        }
    }
}

/// Magic Email 结果（字段与 API_V3 `mail.magic` 一致）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MagicResult {
    pub ok: bool,
    pub address: String,
    pub elapsed: f64,
    pub message: String,
}

/// 邮箱账号连通性测试结果（字段与 API_V3 `mail.test` 一致）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TestAccountResult {
    pub ok: bool,
    pub smtp: bool,
    pub imap: bool,
    pub error: String,
}

/// 兼容常见命名：`test_account` 的返回类型。
pub type TestResult = TestAccountResult;
/// 兼容命名：`test_account` 的返回类型。
pub type MailTestResult = TestAccountResult;

/// 解析后的一封邮件（`from` 是解析出的邮箱地址）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParsedMail {
    pub from: String,
    pub subject: String,
    pub date: String,
    pub body: String,
}

// ------------------------------------------------------------------ 正则与入口提取

static URL_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r#"https?://[^\s<>"'）)】\]]+"#)
        .case_insensitive(true)
        .build()
        .unwrap()
});

static BARE_HOST_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(
        r#"(?:^|[^@\w.-])((?:[a-z0-9-]+\.)+[a-z]{2,}(?::\d+)?(?:/[^\s<>"'）)】\]]*)?)"#,
    )
    .case_insensitive(true)
    .build()
    .unwrap()
});

fn trim_entry_tail(raw: &str) -> &str {
    raw.trim_end_matches(|c| {
        matches!(
            c,
            '.' | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '。'
                | '，'
                | '；'
                | '：'
                | '、'
                | '）'
                | ')'
                | '】'
                | '"'
                | '\''
        )
    })
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest
        .split(|c| c == '/' || c == '?' || c == '#')
        .next()
        .unwrap_or("");
    let authority = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let host = if let Some(after_open) = authority.strip_prefix('[') {
        after_open.split(']').next().unwrap_or(after_open)
    } else {
        authority.split(':').next().unwrap_or("")
    };
    host.to_ascii_lowercase()
}

fn has_entry_hint(host: &str) -> bool {
    ENTRY_HINTS.iter().any(|hint| host.contains(hint))
}

/// 从正文/HTML 转出的文本里提取 Z-Library 入口地址（优先带协议，其次补 `https://`）。
pub fn extract_entry(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    for caps in URL_RE.captures_iter(text) {
        let raw = caps.get(0).map(|m| m.as_str()).unwrap_or("");
        let url = trim_entry_tail(raw);
        if has_entry_hint(&host_of(url)) {
            return url.to_string();
        }
    }
    for caps in BARE_HOST_RE.captures_iter(text) {
        let Some(m) = caps.get(1) else {
            continue;
        };
        let raw = m.as_str();
        let clean = trim_entry_tail(raw);
        if has_entry_hint(&host_of(&format!("https://{raw}"))) {
            return format!("https://{clean}");
        }
    }
    String::new()
}

/// 解析 `From:` 里的邮箱地址（类似 Python `email.utils.parseaddr` 的取地址部分）。
pub fn parse_addr(value: &str) -> String {
    let raw = value.trim();
    if let Some(start) = raw.rfind('<') {
        if let Some(end_rel) = raw[start + 1..].find('>') {
            let addr = raw[start + 1..start + 1 + end_rel].trim();
            if !addr.is_empty() {
                return addr.trim_matches('"').to_string();
            }
        }
    }
    // 去掉尾部 (comment)，简单处理。
    let without_comment = match (raw.find('('), raw.rfind(')')) {
        (Some(a), Some(b)) if b > a => format!("{}{}", &raw[..a], &raw[b + 1..]),
        _ => raw.to_string(),
    };
    without_comment
        .trim()
        .trim_matches('"')
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string()
}

/// 发件人域名含 z-lib/zlibrary/1lib 等，或主题含 entry/access/z-library/zlib。
pub fn looks_like_reply(from_addr: &str, subject: &str) -> bool {
    let addr = parse_addr(from_addr);
    let domain = addr
        .rsplit_once('@')
        .map(|(_, d)| d)
        .unwrap_or(addr.as_str())
        .to_ascii_lowercase();
    if has_entry_hint(&domain) {
        return true;
    }
    let lowered = subject.to_lowercase();
    ["entry", "access", "z-library", "zlib"]
        .iter()
        .any(|key| lowered.contains(key))
}

fn strip_comments(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut depth = 0usize;
    for ch in raw.chars() {
        match ch {
            '(' => depth += 1,
            ')' => {
                if depth > 0 {
                    depth -= 1;
                } else {
                    out.push(ch);
                }
            }
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

fn parse_mail_date(raw: &str) -> Option<f64> {
    let cleaned = strip_comments(raw).trim().to_string();
    if cleaned.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(&cleaned) {
        return Some(dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 / 1e9);
    }
    let with_numeric_tz = cleaned
        .replace(" GMT", " +0000")
        .replace(" UTC", " +0000")
        .replace(" UT", " +0000");
    for fmt in [
        "%a, %d %b %Y %H:%M:%S %z",
        "%d %b %Y %H:%M:%S %z",
        "%a, %d %b %Y %H:%M %z",
        "%d %b %Y %H:%M %z",
    ] {
        if let Ok(dt) = DateTime::parse_from_str(&with_numeric_tz, fmt) {
            return Some(dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 / 1e9);
        }
    }
    // 没有任何时区信息：按 Python 的规则视为“读不出时区/时间”，调用方会放行。
    None
}

/// 回信时间窗口：早于发信时间 5 分钟以上才跳过；时间读不出来时放行。
pub fn is_recent(date_raw: &str, started_epoch: f64) -> bool {
    if date_raw.trim().is_empty() {
        return true;
    }
    match parse_mail_date(date_raw) {
        Some(ts) => ts >= started_epoch - LOOKBACK,
        None => true,
    }
}

/// `is_recent` 的别名（对齐 Python `_recent` 的命名习惯）。
pub fn recent(date_raw: &str, started_epoch: f64) -> bool {
    is_recent(date_raw, started_epoch)
}

// ------------------------------------------------------------------ 头部 / MIME / 文本解析

fn decode_charset(bytes: &[u8], charset: &str) -> String {
    let label = charset.trim().trim_matches('"').trim_matches('\'');
    let enc = if label.is_empty() {
        encoding_rs::UTF_8
    } else {
        Encoding::for_label(label.as_bytes()).unwrap_or(encoding_rs::UTF_8)
    };
    let (text, _, _) = enc.decode(bytes);
    text.into_owned()
}

fn quoted_printable_decode(input: &[u8]) -> Vec<u8> {
    fn hex_val(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        if input[i] == b'=' {
            // 软换行 = CRLF / = LF
            if input.get(i + 1) == Some(&b'\r') && input.get(i + 2) == Some(&b'\n') {
                i += 3;
                continue;
            }
            if input.get(i + 1) == Some(&b'\n') {
                i += 2;
                continue;
            }
            if let (Some(h), Some(l)) = (
                input.get(i + 1).copied().and_then(hex_val),
                input.get(i + 2).copied().and_then(hex_val),
            ) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

fn base64_decode(input: &[u8]) -> Option<Vec<u8>> {
    let cleaned: Vec<u8> = input
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut padded = cleaned;
    while padded.len() % 4 != 0 {
        padded.push(b'=');
    }
    base64::engine::general_purpose::STANDARD.decode(&padded).ok()
}

fn q_encoding_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'_' => {
                out.push(b' ');
                i += 1;
            }
            b'=' if i + 2 < bytes.len() => {
                let hex = |b: u8| match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                };
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h << 4) | l);
                        i += 3;
                    }
                    _ => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

static ENCODED_WORD_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"=\?([^?]+)\?([bBqQ])\?([^?]*)\?=")
        .build()
        .unwrap()
});

/// 解码 RFC 2047 头部（`=?UTF-8?B?...?=` / `=?GBK?Q?...?=`），相邻编码词间空白按 Python 规则吞掉。
pub fn decode_header_value(value: &str) -> String {
    let mut out = String::new();
    let mut last = 0usize;
    let mut prev_encoded = false;
    for caps in ENCODED_WORD_RE.captures_iter(value) {
        let full = caps.get(0).unwrap();
        let between = &value[last..full.start()];
        if !(prev_encoded && between.chars().all(char::is_whitespace)) {
            out.push_str(between);
        }
        let charset = caps.get(1).map(|m| m.as_str()).unwrap_or("utf-8");
        let encoding = caps.get(2).map(|m| m.as_str()).unwrap_or("B");
        let payload = caps.get(3).map(|m| m.as_str()).unwrap_or("");
        let decoded = if encoding.eq_ignore_ascii_case("b") {
            base64_decode(payload.as_bytes())
                .map(|bytes| decode_charset(&bytes, charset))
                .unwrap_or_else(|| full.as_str().to_string())
        } else {
            let bytes = q_encoding_decode(payload);
            decode_charset(&bytes, charset)
        };
        out.push_str(&decoded);
        last = full.end();
        prev_encoded = true;
    }
    out.push_str(&value[last..]);
    out
}

static SCRIPT_STYLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"(?is)<(?:script|style)[^>]*>.*?</(?:script|style)>")
        .build()
        .unwrap()
});
static LINK_HREF_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r#"(?i)<a[^>]+href=["']([^"']+)["'][^>]*>"#)
        .build()
        .unwrap()
});
static BLOCK_BREAK_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"(?i)<br\s*/?>|</p>|</div>|</tr>|</li>|</h[1-6]>")
        .build()
        .unwrap()
});
static ANY_TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]+>").unwrap());

fn html_unescape(text: &str) -> String {
    // 复用 WebDAV 的 XML 实体会漏掉 &nbsp; 等 HTML 常见实体，这里单独处理。
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let Some(end) = after.find(';') else {
            out.push_str(after);
            return out;
        };
        let entity = &after[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "copy" => Some('©'),
            "reg" => Some('®'),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16).ok().and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// HTML 转可读文本，并把 `href` 链接保留下来（入口常在链接里）。
pub fn html_to_text(raw: &str) -> String {
    let text = SCRIPT_STYLE_RE.replace_all(raw, " ");
    let text = LINK_HREF_RE.replace_all(&text, " $1 ");
    let text = BLOCK_BREAK_RE.replace_all(&text, "\n");
    let text = ANY_TAG_RE.replace_all(&text, " ");
    html_unescape(&text)
}

fn split_headers_body(raw: &[u8]) -> (&[u8], &[u8]) {
    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
        return (&raw[..pos], &raw[pos + 4..]);
    }
    if let Some(pos) = raw.windows(2).position(|w| w == b"\n\n") {
        return (&raw[..pos], &raw[pos + 2..]);
    }
    (raw, &[])
}

fn parse_header_block(header_bytes: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(header_bytes);
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some((_, value)) = headers.last_mut() {
                value.push(' ');
                value.push_str(line.trim());
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    headers
}

fn get_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn parse_content_type(value: &str) -> (String, Vec<(String, String)>) {
    let mut parts = value.split(';');
    let mime = parts
        .next()
        .unwrap_or("text/plain")
        .trim()
        .to_ascii_lowercase();
    let mut params = Vec::new();
    for part in parts {
        if let Some((key, val)) = part.split_once('=') {
            let val = val.trim().trim_matches('"').to_string();
            params.push((key.trim().to_ascii_lowercase(), val));
        }
    }
    (mime, params)
}

fn param<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

fn split_multipart(body: &[u8], boundary: &str) -> Vec<Vec<u8>> {
    let delim = format!("--{boundary}").into_bytes();
    if delim.is_empty() || body.is_empty() {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut current_start: Option<usize> = None;
    let mut i = 0usize;
    while i + delim.len() <= body.len() {
        let at_boundary = &body[i..i + delim.len()] == delim.as_slice();
        let at_line_start = i == 0 || body[i - 1] == b'\n';
        if !(at_boundary && at_line_start) {
            i += 1;
            continue;
        }
        let after = i + delim.len();
        let is_end = body.get(after..after + 2) == Some(b"--");
        if is_end {
            if let Some(start) = current_start {
                let mut end = i;
                if end >= 2 && &body[end - 2..end] == b"\r\n" {
                    end -= 2;
                } else if end >= 1 && body[end - 1] == b'\n' {
                    end -= 1;
                }
                if end >= start {
                    parts.push(body[start..end].to_vec());
                }
            }
            break;
        }
        let next_start = if body.get(after..after + 2) == Some(b"\r\n") {
            Some(after + 2)
        } else if body.get(after) == Some(&b'\n') {
            Some(after + 1)
        } else {
            None
        };
        let Some(next_start) = next_start else {
            i += 1;
            continue;
        };
        if let Some(start) = current_start {
            let mut end = i;
            if end >= 2 && &body[end - 2..end] == b"\r\n" {
                end -= 2;
            } else if end >= 1 && body[end - 1] == b'\n' {
                end -= 1;
            }
            if end >= start {
                parts.push(body[start..end].to_vec());
            }
        }
        current_start = Some(next_start);
        i = next_start;
    }
    parts
}

fn decode_transfer(body: &[u8], cte: &str) -> Vec<u8> {
    match cte.trim().to_ascii_lowercase().as_str() {
        "base64" => base64_decode(body).unwrap_or_else(|| body.to_vec()),
        "quoted-printable" => quoted_printable_decode(body),
        _ => body.to_vec(),
    }
}

fn collect_text_parts(headers: &[(String, String)], body: &[u8], chunks: &mut Vec<String>) {
    let ct = get_header(headers, "content-type").unwrap_or("text/plain");
    let (mime, params) = parse_content_type(ct);
    if mime.starts_with("multipart/") {
        if let Some(boundary) = param(&params, "boundary") {
            for part in split_multipart(body, boundary) {
                let (part_headers_raw, part_body) = split_headers_body(&part);
                let part_headers = parse_header_block(part_headers_raw);
                collect_text_parts(&part_headers, part_body, chunks);
            }
        }
        return;
    }
    if mime == "text/plain" || mime == "text/html" {
        let cte = get_header(headers, "content-transfer-encoding").unwrap_or("8bit");
        let decoded = decode_transfer(body, cte);
        let charset = param(&params, "charset").unwrap_or("utf-8");
        let mut text = decode_charset(&decoded, charset);
        if mime == "text/html" {
            text = html_to_text(&text);
        }
        chunks.push(text);
    }
}

/// 解析原始邮件字节：From（邮箱地址）、Subject（RFC 2047 解码）、Date、正文。
pub fn parse_message(raw: &[u8]) -> ParsedMail {
    let (header_bytes, body_bytes) = split_headers_body(raw);
    let headers = parse_header_block(header_bytes);
    let from_raw = get_header(&headers, "from").unwrap_or("");
    let from = parse_addr(&decode_header_value(from_raw));
    let subject = decode_header_value(get_header(&headers, "subject").unwrap_or(""));
    let date = get_header(&headers, "date").unwrap_or("").trim().to_string();

    let mut chunks = Vec::new();
    collect_text_parts(&headers, body_bytes, &mut chunks);
    let body = chunks.join("\n");
    ParsedMail {
        from,
        subject,
        date,
        body,
    }
}

// ------------------------------------------------------------------ TLS 连接

#[allow(dead_code)]
#[derive(Debug)]
enum MailError {
    Config(String),
    Dns(String),
    Timeout(String),
    Refused(String),
    Disconnected(String),
    Tls(String),
    SmtpAuth(String),
    ImapAuth(String),
    SmtpServer(String),
    ImapServer(String),
    Io(String),
}

impl MailError {
    fn user_message(&self) -> String {
        match self {
            MailError::Config(msg) => msg.clone(),
            MailError::Dns(_) => "服务器地址解析失败，请检查 SMTP / IMAP 服务器域名".to_string(),
            MailError::Timeout(_) => "连接超时，请检查邮箱服务器地址与网络".to_string(),
            MailError::Refused(_) => "连接被拒绝，服务器地址或端口可能不对".to_string(),
            MailError::Disconnected(_) => "连接被服务器断开，请稍后重试".to_string(),
            MailError::Tls(_) => {
                "SSL 握手失败，请检查端口与加密方式（465/993 用隐式 SSL）是否匹配".to_string()
            }
            MailError::SmtpAuth(_) => {
                "邮箱拒绝登录（SMTP），请检查邮箱地址、密码/授权码与 SMTP 服务器".to_string()
            }
            MailError::ImapAuth(_) => {
                "邮箱拒绝登录或收信失败（IMAP），请检查邮箱地址、密码/授权码与 IMAP 服务器"
                    .to_string()
            }
            MailError::SmtpServer(detail) => {
                format!("SMTP 服务器返回错误：{}", truncate_detail(detail, 120))
            }
            MailError::ImapServer(detail) => {
                format!("收信失败（IMAP）：{}", truncate_detail(detail, 120))
            }
            MailError::Io(detail) => format!("网络错误：{}", truncate_detail(detail, 120)),
        }
    }
}

fn truncate_detail(text: &str, max_chars: usize) -> String {
    let cleaned = text.replace(['\r', '\n'], " ");
    let cleaned = cleaned.trim();
    cleaned.chars().take(max_chars).collect()
}

fn map_io(err: io::Error) -> MailError {
    match err.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
            MailError::Timeout(err.to_string())
        }
        io::ErrorKind::ConnectionRefused => MailError::Refused(err.to_string()),
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::UnexpectedEof => MailError::Disconnected(err.to_string()),
        _ => {
            let lower = err.to_string().to_ascii_lowercase();
            if lower.contains("certificate")
                || lower.contains("handshake")
                || lower.contains("tls")
                || lower.contains("ssl")
            {
                MailError::Tls(err.to_string())
            } else {
                MailError::Io(err.to_string())
            }
        }
    }
}

struct TlsConn {
    stream: StreamOwned<ClientConnection, TcpStream>,
    buf: Vec<u8>,
}

impl TlsConn {
    fn write_all(&mut self, data: &[u8]) -> Result<(), MailError> {
        self.stream.write_all(data).map_err(map_io)?;
        self.stream.flush().map_err(map_io)?;
        Ok(())
    }

    fn write_line(&mut self, line: &str) -> Result<(), MailError> {
        self.write_all(line.as_bytes())?;
        self.write_all(b"\r\n")
    }

    fn read_line(&mut self) -> Result<String, MailError> {
        loop {
            if let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
                let mut line: Vec<u8> = self.buf.drain(..=pos).collect();
                if line.last() == Some(&b'\n') {
                    line.pop();
                }
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(String::from_utf8_lossy(&line).into_owned());
            }
            let mut chunk = [0u8; 4096];
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    if self.buf.is_empty() {
                        return Err(MailError::Disconnected("连接已关闭".to_string()));
                    }
                    let line = std::mem::take(&mut self.buf);
                    let trimmed = String::from_utf8_lossy(&line)
                        .trim_end_matches('\r')
                        .to_string();
                    return Ok(trimmed);
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(err) => return Err(map_io(err)),
            }
        }
    }

    fn read_exact_bytes(&mut self, n: usize) -> Result<Vec<u8>, MailError> {
        let mut out = Vec::with_capacity(n);
        let take = n.min(self.buf.len());
        out.extend(self.buf.drain(..take));
        while out.len() < n {
            let mut chunk = [0u8; 4096];
            let want = (n - out.len()).min(chunk.len());
            match self.stream.read(&mut chunk[..want]) {
                Ok(0) => return Err(MailError::Disconnected("连接已关闭".to_string())),
                Ok(read) => out.extend_from_slice(&chunk[..read]),
                Err(err) => return Err(map_io(err)),
            }
        }
        Ok(out)
    }

    fn shutdown(&mut self) {
        let _ = self.stream.conn.send_close_notify();
        let _ = self.stream.flush();
    }
}

fn resolve_port(port: i64, default_port: u16) -> Result<u16, MailError> {
    if port == 0 {
        return Ok(default_port);
    }
    if (1..=65535).contains(&port) {
        Ok(port as u16)
    } else {
        Err(MailError::Config("服务器端口不合法（应为 1~65535）".to_string()))
    }
}

fn tls_connect(host: &str, port: u16, timeout: Duration) -> Result<TlsConn, MailError> {
    let host = host.trim();
    if host.is_empty() {
        return Err(MailError::Config("服务器地址为空".to_string()));
    }
    let timeout = if timeout.is_zero() {
        Duration::from_secs_f64(CONNECT_TIMEOUT)
    } else {
        timeout
    };
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| MailError::Dns(e.to_string()))?
        .collect();
    if addrs.is_empty() {
        return Err(MailError::Dns("没有可用地址".to_string()));
    }
    let mut last_err: Option<io::Error> = None;
    let mut sock: Option<TcpStream> = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(s) => {
                sock = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let sock = match sock {
        Some(s) => s,
        None => {
            return Err(map_io(last_err.unwrap_or_else(|| {
                io::Error::new(io::ErrorKind::Other, "连接失败")
            })))
        }
    };
    let _ = sock.set_read_timeout(Some(timeout));
    let _ = sock.set_write_timeout(Some(timeout));
    let _ = sock.set_nodelay(true);

    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| MailError::Tls(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let server_name = ServerName::try_from(host.to_string())
        .map_err(|e| MailError::Tls(format!("服务器名不合法：{e}")))?;
    let conn = ClientConnection::new(Arc::new(config), server_name)
        .map_err(|e| MailError::Tls(e.to_string()))?;
    let mut stream = StreamOwned::new(conn, sock);
    while stream.conn.is_handshaking() {
        stream.conn.complete_io(&mut stream.sock).map_err(map_tls_handshake)?;
    }
    Ok(TlsConn {
        stream,
        buf: Vec::new(),
    })
}

fn map_tls_handshake(err: io::Error) -> MailError {
    let mapped = map_io(err);
    match mapped {
        MailError::Tls(detail) | MailError::Io(detail) => MailError::Tls(detail),
        other => other,
    }
}

// ------------------------------------------------------------------ SMTP

struct SmtpConn {
    conn: TlsConn,
}

fn read_smtp_response(conn: &mut TlsConn) -> Result<(u16, String), MailError> {
    let mut code: Option<u16> = None;
    let mut text = String::new();
    loop {
        let line = conn.read_line()?;
        if line.len() < 3 {
            return Err(MailError::SmtpServer(format!("响应格式错误：{line}")));
        }
        let parsed: u16 = line[..3]
            .parse()
            .map_err(|_| MailError::SmtpServer(format!("响应格式错误：{line}")))?;
        if code.is_none() {
            code = Some(parsed);
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&line);
        let has_more = line.as_bytes().get(3) == Some(&b'-');
        if !has_more {
            return Ok((code.unwrap_or(parsed), text));
        }
    }
}

fn validate_email(email: &str) -> Result<String, MailError> {
    let email = email.trim();
    if email.is_empty() {
        return Err(MailError::Config("没有填写发信邮箱".to_string()));
    }
    if email.contains(['\r', '\n']) || !email.contains('@') {
        return Err(MailError::Config("邮箱地址格式不正确".to_string()));
    }
    Ok(email.to_string())
}

impl SmtpConn {
    fn connect(account: &MailAccount) -> Result<Self, MailError> {
        let host = account.smtp_host.trim();
        if host.is_empty() {
            return Err(MailError::Config("没有填写 SMTP 服务器".to_string()));
        }
        let port = resolve_port(account.smtp_port, 465)?;
        let mut conn = tls_connect(host, port, Duration::from_secs_f64(CONNECT_TIMEOUT))?;
        let (code, text) = read_smtp_response(&mut conn)?;
        if code != 220 {
            return Err(MailError::SmtpServer(format!("服务器问候失败：{text}")));
        }
        Ok(Self { conn })
    }

    fn ehlo(&mut self, email: &str) -> Result<(), MailError> {
        let domain = email
            .rsplit_once('@')
            .map(|(_, d)| d.trim())
            .filter(|d| !d.is_empty())
            .unwrap_or("localhost");
        self.conn.write_line(&format!("EHLO {domain}"))?;
        let (code, text) = read_smtp_response(&mut self.conn)?;
        if code != 250 {
            return Err(MailError::SmtpServer(format!("EHLO 失败：{text}")));
        }
        Ok(())
    }

    fn login(&mut self, email: &str, password: &str) -> Result<(), MailError> {
        self.ehlo(email)?;
        self.conn.write_line("AUTH LOGIN")?;
        let (code, text) = read_smtp_response(&mut self.conn)?;
        if code != 334 {
            return Err(MailError::SmtpAuth(format!("AUTH LOGIN 被拒绝：{text}")));
        }
        let user_b64 = base64::engine::general_purpose::STANDARD.encode(email.as_bytes());
        self.conn.write_line(&user_b64)?;
        let (code, text) = read_smtp_response(&mut self.conn)?;
        if code != 334 {
            return Err(MailError::SmtpAuth(format!("用户名被拒绝：{text}")));
        }
        let pass_b64 = base64::engine::general_purpose::STANDARD.encode(password.as_bytes());
        self.conn.write_line(&pass_b64)?;
        let (code, text) = read_smtp_response(&mut self.conn)?;
        if code != 235 {
            return Err(MailError::SmtpAuth(format!("登录失败：{text}")));
        }
        Ok(())
    }

    fn send_magic(&mut self, account: &MailAccount) -> Result<(), MailError> {
        let email = validate_email(&account.email)?;
        let message = build_magic_message(&email);

        self.conn.write_line(&format!("MAIL FROM:<{email}>"))?;
        let (code, text) = read_smtp_response(&mut self.conn)?;
        if !(200..300).contains(&code) {
            return Err(MailError::SmtpServer(format!("MAIL FROM 被拒绝：{text}")));
        }

        self.conn.write_line(&format!("RCPT TO:<{TO_ADDRESS}>"))?;
        let (code, text) = read_smtp_response(&mut self.conn)?;
        if code != 250 && code != 251 {
            return Err(MailError::SmtpServer(format!("RCPT TO 被拒绝：{text}")));
        }

        self.conn.write_line("DATA")?;
        let (code, text) = read_smtp_response(&mut self.conn)?;
        if code != 354 {
            return Err(MailError::SmtpServer(format!("DATA 被拒绝：{text}")));
        }

        let stuffed = dot_stuff_message(&message);
        self.conn.write_all(stuffed.as_bytes())?;
        if !stuffed.ends_with("\r\n") {
            self.conn.write_all(b"\r\n")?;
        }
        self.conn.write_all(b".\r\n")?;
        let (code, text) = read_smtp_response(&mut self.conn)?;
        if code != 250 {
            return Err(MailError::SmtpServer(format!("邮件发送失败：{text}")));
        }
        Ok(())
    }

    fn quit(&mut self) {
        if self.conn.write_line("QUIT").is_ok() {
            let _ = read_smtp_response(&mut self.conn);
        }
        self.conn.shutdown();
    }
}

fn dot_stuff_message(message: &str) -> String {
    let normalized = message.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len() + 16);
    for (idx, line) in normalized.split('\n').enumerate() {
        if idx > 0 {
            out.push_str("\r\n");
        }
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
    }
    out
}

static MESSAGE_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

fn make_message_id(email: &str) -> String {
    let domain = email
        .rsplit_once('@')
        .map(|(_, d)| d)
        .filter(|d| !d.is_empty())
        .unwrap_or("localhost");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = MESSAGE_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("<{nanos}.{seq}.{}@{domain}>", std::process::id())
}

/// 构造 Magic Email 原始报文（CRLF 行尾、UTF-8 正文与头）。
pub fn build_magic_message(email: &str) -> String {
    let email = email.trim().replace(['\r', '\n'], "");
    let date = Local::now().format("%a, %d %b %Y %H:%M:%S %z");
    let msg_id = make_message_id(&email);
    format!(
        "From: {email}\r\n\
         To: {TO_ADDRESS}\r\n\
         Subject: {SUBJECT}\r\n\
         Date: {date}\r\n\
         Message-ID: {msg_id}\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=\"UTF-8\"\r\n\
         Content-Transfer-Encoding: 8bit\r\n\
         \r\n\
         {BODY}\r\n"
    )
}

fn smtp_send(account: &MailAccount, email: &str) -> Result<(), MailError> {
    let mut conn = SmtpConn::connect(account)?;
    let result = conn
        .login(email, &account.password)
        .and_then(|_| conn.send_magic(account));
    conn.quit();
    result
}

fn test_smtp(account: &MailAccount) -> Result<(), MailError> {
    let email = validate_email(&account.email)?;
    let mut conn = SmtpConn::connect(account)?;
    let result = conn.login(&email, &account.password);
    conn.quit();
    result
}

// ------------------------------------------------------------------ IMAP

struct ImapResponse {
    lines: Vec<String>,
    literals: Vec<Vec<u8>>,
}

struct ImapConn {
    conn: TlsConn,
    next_tag: u32,
}

fn literal_size_at_end(line: &str) -> Option<usize> {
    let trimmed = line.trim_end();
    if !trimmed.ends_with('}') {
        return None;
    }
    let open = trimmed.rfind('{')?;
    let inner = &trimmed[open + 1..trimmed.len() - 1];
    let inner = inner.strip_suffix('+').unwrap_or(inner);
    if inner.is_empty() || !inner.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    inner.parse::<usize>().ok()
}

fn read_imap_response(conn: &mut TlsConn, tag: &str) -> Result<ImapResponse, MailError> {
    let mut lines = Vec::new();
    let mut literals = Vec::new();
    loop {
        let line = conn.read_line()?;
        if let Some(size) = literal_size_at_end(&line) {
            if size > 128 * 1024 * 1024 {
                return Err(MailError::ImapServer("邮件过大，已放弃读取".to_string()));
            }
            lines.push(line);
            let data = conn.read_exact_bytes(size)?;
            literals.push(data);
            continue;
        }
        let is_tagged = line == tag || line.starts_with(&format!("{tag} "));
        lines.push(line);
        if is_tagged {
            break;
        }
    }
    Ok(ImapResponse { lines, literals })
}

fn tagged_line<'a>(resp: &'a ImapResponse, tag: &str) -> Option<&'a str> {
    let prefix = format!("{tag} ");
    resp.lines
        .iter()
        .rev()
        .find(|line| *line == tag || line.starts_with(&prefix))
        .map(|s| s.as_str())
}

fn response_is_ok(resp: &ImapResponse, tag: &str) -> bool {
    tagged_line(resp, tag)
        .map(|line| {
            line.split_whitespace()
                .nth(1)
                .map(|word| word.eq_ignore_ascii_case("OK"))
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

fn response_detail(resp: &ImapResponse, tag: &str) -> String {
    if let Some(line) = tagged_line(resp, tag) {
        return line.to_string();
    }
    resp.lines.last().cloned().unwrap_or_default()
}

/// IMAP 引号字符串转义（反斜杠与双引号）。
pub fn imap_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

impl ImapConn {
    fn connect(host: &str, port: i64) -> Result<Self, MailError> {
        let host = host.trim();
        if host.is_empty() {
            return Err(MailError::Config("没有填写 IMAP 服务器".to_string()));
        }
        let port = resolve_port(port, 993)?;
        let mut conn = tls_connect(host, port, Duration::from_secs_f64(CONNECT_TIMEOUT))?;
        let greeting = conn.read_line()?;
        let upper = greeting.to_ascii_uppercase();
        if !upper.starts_with("* OK") {
            return Err(MailError::ImapServer(format!("问候失败：{greeting}")));
        }
        Ok(Self { conn, next_tag: 1 })
    }

    fn next_tag(&mut self) -> String {
        let tag = format!("a{}", self.next_tag);
        self.next_tag += 1;
        tag
    }

    fn command(&mut self, command: &str) -> Result<(String, ImapResponse), MailError> {
        let tag = self.next_tag();
        self.conn.write_line(&format!("{tag} {command}"))?;
        let resp = read_imap_response(&mut self.conn, &tag)?;
        Ok((tag, resp))
    }

    fn login(&mut self, email: &str, password: &str) -> Result<(), MailError> {
        if email.contains(['\r', '\n']) || password.contains(['\r', '\n']) {
            return Err(MailError::Config("邮箱账号或密码包含非法换行".to_string()));
        }
        let cmd = format!("LOGIN {} {}", imap_quote(email), imap_quote(password));
        let (tag, resp) = self.command(&cmd)?;
        if !response_is_ok(&resp, &tag) {
            return Err(MailError::ImapAuth(response_detail(&resp, &tag)));
        }
        Ok(())
    }

    fn select_inbox(&mut self) -> Result<(), MailError> {
        let (tag, resp) = self.command("SELECT INBOX")?;
        if !response_is_ok(&resp, &tag) {
            return Err(MailError::ImapServer(format!(
                "打不开收件箱：{}",
                response_detail(&resp, &tag)
            )));
        }
        Ok(())
    }

    fn uid_search_all(&mut self) -> Result<Vec<u64>, MailError> {
        let (tag, resp) = self.command("UID SEARCH ALL")?;
        if !response_is_ok(&resp, &tag) {
            return Err(MailError::ImapServer(format!(
                "搜索收件箱失败：{}",
                response_detail(&resp, &tag)
            )));
        }
        let mut uids = Vec::new();
        for line in &resp.lines {
            let trimmed = line.trim_start();
            let upper = trimmed.to_ascii_uppercase();
            if upper == "* SEARCH" || upper.starts_with("* SEARCH ") {
                for token in trimmed.split_whitespace().skip(2) {
                    if let Ok(uid) = token.parse::<u64>() {
                        uids.push(uid);
                    }
                }
            }
        }
        Ok(uids)
    }

    fn inbox_uids(&mut self) -> Result<Vec<u64>, MailError> {
        self.select_inbox()?;
        self.uid_search_all()
    }

    fn fetch_message(&mut self, uid: u64) -> Result<Option<Vec<u8>>, MailError> {
        let (tag, resp) = self.command(&format!("UID FETCH {uid} (BODY.PEEK[])"))?;
        if !response_is_ok(&resp, &tag) {
            return Ok(None);
        }
        Ok(resp.literals.into_iter().next())
    }

    fn logout(&mut self) {
        let tag = format!("a{}", self.next_tag);
        self.next_tag += 1;
        if self.conn.write_line(&format!("{tag} LOGOUT")).is_ok() {
            let _ = read_imap_response(&mut self.conn, &tag);
        }
        self.conn.shutdown();
    }
}

fn test_imap(account: &MailAccount) -> Result<(), MailError> {
    let email = validate_email(&account.email)?;
    let mut conn = ImapConn::connect(&account.imap_host, account.imap_port)?;
    let result = (|| -> Result<(), MailError> {
        conn.login(&email, &account.password)?;
        conn.select_inbox()
    })();
    conn.logout();
    result
}

fn find_entry(
    conn: &mut ImapConn,
    baseline: u64,
    started_epoch: f64,
) -> Result<Option<String>, MailError> {
    let mut uids: Vec<u64> = conn
        .inbox_uids()?
        .into_iter()
        .filter(|uid| *uid > baseline)
        .collect();
    uids.sort_unstable();
    if uids.len() > MAX_MESSAGES {
        uids = uids.split_off(uids.len() - MAX_MESSAGES);
    }
    for uid in uids {
        let Some(raw) = conn.fetch_message(uid)? else {
            continue;
        };
        let message = parse_message(&raw);
        if !looks_like_reply(&message.from, &message.subject) {
            continue;
        }
        if !is_recent(&message.date, started_epoch) {
            continue;
        }
        let entry = extract_entry(&message.body);
        if !entry.is_empty() {
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

// ------------------------------------------------------------------ 对外接口

fn now_epoch() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn round_elapsed(started: Instant) -> f64 {
    let secs = started.elapsed().as_secs_f64();
    format!("{secs:.1}").parse().unwrap_or(secs)
}

fn failed(message: String, started: Instant) -> MagicResult {
    MagicResult {
        ok: false,
        address: String::new(),
        elapsed: round_elapsed(started),
        message,
    }
}

fn reconnect_and_find(
    account: &MailAccount,
    email: &str,
    baseline: u64,
    started_epoch: f64,
) -> Result<(ImapConn, Option<String>), MailError> {
    let mut conn = ImapConn::connect(&account.imap_host, account.imap_port)?;
    conn.login(email, &account.password)?;
    let found = find_entry(&mut conn, baseline, started_epoch)?;
    Ok((conn, found))
}

/// 发送 Magic Email 并轮询回信，拿到 Z-Library 入口地址。
///
/// 轮询间隔 10 秒，最多等 `wait_seconds` 秒；超时/失败返回 `ok=false` 和中文 `message`。
pub fn send_magic_email<A: std::borrow::Borrow<MailAccount>, W: TryInto<u64>>(
    account: A,
    wait_seconds: W,
) -> MagicResult {
    let account = account.borrow();
    let wait_seconds: u64 = wait_seconds.try_into().unwrap_or(180);
    let started = Instant::now();
    let email = account.email.trim().to_string();
    if email.is_empty() || account.password.is_empty() {
        return failed("这个邮箱账号还没保存密码或授权码".to_string(), started);
    }
    if let Err(err) = validate_email(&email) {
        return failed(err.user_message(), started);
    }
    let wait = wait_seconds.min(600);
    let started_epoch = now_epoch();

    let mut conn = match ImapConn::connect(&account.imap_host, account.imap_port) {
        Ok(mut conn) => match conn.login(&email, &account.password) {
            Ok(()) => Some(conn),
            Err(err) => {
                conn.logout();
                return failed(
                    format!("发送 Magic Email 失败：{}", err.user_message()),
                    started,
                );
            }
        },
        Err(err) => {
            return failed(
                format!("发送 Magic Email 失败：{}", err.user_message()),
                started,
            )
        }
    };

    let baseline = match conn.as_mut().unwrap().inbox_uids() {
        Ok(uids) => uids.into_iter().max().unwrap_or(0),
        Err(err) => {
            if let Some(mut c) = conn.take() {
                c.logout();
            }
            return failed(
                format!("发送 Magic Email 失败：{}", err.user_message()),
                started,
            );
        }
    };

    if let Err(err) = smtp_send(account, &email) {
        if let Some(mut c) = conn.take() {
            c.logout();
        }
        return failed(
            format!("发送 Magic Email 失败：{}", err.user_message()),
            started,
        );
    }

    let deadline = started + Duration::from_secs(wait);
    let mut last_error = String::new();

    loop {
        let found = match conn.as_mut() {
            Some(active) => match find_entry(active, baseline, started_epoch) {
                Ok(found) => found,
                Err(err) => {
                    last_error = err.user_message();
                    if let Some(mut c) = conn.take() {
                        c.logout();
                    }
                    None
                }
            },
            None => match reconnect_and_find(account, &email, baseline, started_epoch) {
                Ok((reconnected, found)) => {
                    conn = Some(reconnected);
                    found
                }
                Err(err) => {
                    last_error = err.user_message();
                    None
                }
            },
        };

        if let Some(address) = found {
            if let Some(mut c) = conn.take() {
                c.logout();
            }
            return MagicResult {
                ok: true,
                address: address.clone(),
                elapsed: round_elapsed(started),
                message: format!("收到回信，入口地址：{address}"),
            };
        }

        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining = deadline.saturating_duration_since(now);
        let sleep_for = remaining.min(Duration::from_secs(POLL_INTERVAL));
        if !sleep_for.is_zero() {
            std::thread::sleep(sleep_for);
        }
    }

    if let Some(mut c) = conn.take() {
        c.logout();
    }
    let mut message = format!("等了 {wait} 秒还没收到入口回信");
    if !last_error.is_empty() {
        message.push_str(&format!("（收信时出错：{last_error}）"));
    }
    message.push_str("；Magic Email 一般要 3–5 分钟，可以稍后再点一次");
    failed(message, started)
}

/// 真实连接一次 SMTP 与 IMAP 登录（不改任何数据），分别返回结果。
pub fn test_account<A: std::borrow::Borrow<MailAccount>>(account: A) -> TestAccountResult {
    let account = account.borrow();
    let mut result = TestAccountResult {
        ok: false,
        smtp: false,
        imap: false,
        error: String::new(),
    };
    let email = account.email.trim();
    if email.is_empty() || account.password.is_empty() {
        result.error = "这个邮箱账号还没保存密码或授权码".to_string();
        return result;
    }
    if let Err(err) = validate_email(email) {
        result.error = err.user_message();
        return result;
    }

    let mut errors = Vec::new();
    match test_smtp(account) {
        Ok(()) => result.smtp = true,
        Err(err) => errors.push(format!("SMTP：{}", err.user_message())),
    }
    match test_imap(account) {
        Ok(()) => result.imap = true,
        Err(err) => errors.push(format!("IMAP：{}", err.user_message())),
    }
    result.ok = result.smtp && result.imap;
    result.error = errors.join("；");
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn extract_entry_prefers_protocol_url() {
        assert_eq!(
            extract_entry("请访问 https://z-lib.by/abc?x=1 获取入口"),
            "https://z-lib.by/abc?x=1"
        );
        assert_eq!(
            extract_entry("入口：https://z-library.org/path)。谢谢"),
            "https://z-library.org/path"
        );
        assert_eq!(
            extract_entry("链接 http://1lib.sk/xxx, 欢迎"),
            "http://1lib.sk/xxx"
        );
        assert_eq!(
            extract_entry("第一个 https://example.com 第二个 https://zlibrary.to/y"),
            "https://zlibrary.to/y"
        );
    }

    #[test]
    fn extract_entry_bare_host_and_trailing_punctuation() {
        assert_eq!(
            extract_entry("入口：z-lib.by/abc。"),
            "https://z-lib.by/abc"
        );
        assert_eq!(
            extract_entry("访问 zlibrary.org:8080/path, 谢谢"),
            "https://zlibrary.org:8080/path"
        );
        assert_eq!(
            extract_entry("地址 1lib.sk/xxx）"),
            "https://1lib.sk/xxx"
        );
    }

    #[test]
    fn extract_entry_ignores_non_entry_hosts_and_emails() {
        assert_eq!(extract_entry("https://example.com/hello"), "");
        assert_eq!(extract_entry("普通文字，没有链接"), "");
        assert_eq!(extract_entry("联系 user@z-lib.so 获取"), "");
        assert_eq!(extract_entry("https://example.com/z-lib"), "");
        assert_eq!(extract_entry(""), "");
        assert_eq!(extract_entry("z-lib"), "");
    }

    #[test]
    fn looks_like_reply_rules() {
        assert!(looks_like_reply("noreply@z-lib.so", "Hello"));
        assert!(looks_like_reply("Z-Library <no-reply@1lib.sk>", "Your entry"));
        assert!(looks_like_reply("x@zlibrary.org", ""));
        assert!(looks_like_reply("foo@example.com", "Your access link"));
        assert!(looks_like_reply("foo@example.com", "Z-Library entry"));
        assert!(looks_like_reply("foo@example.com", "zlib notice"));
        assert!(!looks_like_reply("foo@example.com", "Weekly newsletter"));
        // 不是 @ 的调用也按域名后缀处理。
        assert!(looks_like_reply("z-lib.so", "hi"));
        assert!(!looks_like_reply("example.com", "hi"));
    }

    #[test]
    fn recent_window_uses_300s_lookback_and_allows_unknown() {
        let started = 1_700_000_000.0f64;
        let fmt = |ts: i64| {
            DateTime::<chrono::Utc>::from_timestamp(ts, 0)
                .unwrap()
                .format("%a, %d %b %Y %H:%M:%S +0000")
                .to_string()
        };
        assert!(is_recent(&fmt(1_700_000_000), started));
        assert!(is_recent(&fmt(1_699_999_700), started)); // 早 300 秒，边界允许
        assert!(!is_recent(&fmt(1_699_999_699), started)); // 早 301 秒，跳过
        assert!(is_recent(&fmt(1_700_001_000), started));
        assert!(is_recent("", started));
        assert!(is_recent("not a date", started));
        assert!(is_recent("Mon, 25 Dec 2026 12:00:00", started)); // 没有时区 -> 放行
        // 带注释的时区（服务器常见写法）。
        let with_comment = DateTime::<chrono::Utc>::from_timestamp(1_700_000_000, 0)
            .unwrap()
            .format("%a, %d %b %Y %H:%M:%S +0800 (CST)")
            .to_string();
        // +0800 换算成 UTC 后比 started 早 8 小时 -> 应跳过。
        assert!(!is_recent(&with_comment, started));
    }

    #[test]
    fn parse_simple_message_and_html() {
        let raw = concat!(
            "From: Z-Library <noreply@z-lib.so>\r\n",
            "To: me@example.com\r\n",
            "Subject: Your entry\r\n",
            "Date: Mon, 25 Dec 2026 12:00:00 +0800\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "\r\n",
            "请访问 https://z-lib.by/entry 。\r\n"
        );
        let msg = parse_message(raw.as_bytes());
        assert_eq!(msg.from, "noreply@z-lib.so");
        assert_eq!(msg.subject, "Your entry");
        assert_eq!(msg.date, "Mon, 25 Dec 2026 12:00:00 +0800");
        assert_eq!(extract_entry(&msg.body), "https://z-lib.by/entry");

        let html_raw = concat!(
            "From: \"Z-Library\" <access@zlibrary.org>\r\n",
            "Subject: =?UTF-8?B?5L2g55qE5YWl5Y+j?=\r\n",
            "Content-Type: text/html; charset=UTF-8\r\n",
            "\r\n",
            "<html><body><script>alert(1)</script>",
            "<p>点这里：<a href=\"https://z-lib.by/from-html\">入口</a></p>",
            "<br>备用：zlibrary.to/alt&amp;x=1</body></html>"
        );
        let msg = parse_message(html_raw.as_bytes());
        assert_eq!(msg.from, "access@zlibrary.org");
        assert_eq!(msg.subject, "你的入口");
        assert!(msg.body.contains("https://z-lib.by/from-html"));
        assert!(!msg.body.contains("alert(1)"));
        assert_eq!(extract_entry(&msg.body), "https://z-lib.by/from-html");
    }

    #[test]
    fn decode_rfc2047_headers_base64_and_q() {
        assert_eq!(
            decode_header_value("=?UTF-8?B?5L2g5aW9?= =?UTF-8?B?5LiW55WM?="),
            "你好世界"
        );
        assert_eq!(
            decode_header_value("前缀 =?UTF-8?Q?=E5=85=A5=E5=8F=A3?= 后缀"),
            "前缀 入口 后缀"
        );
        assert_eq!(
            decode_header_value("=?gb2312?B?1tC5+g==?="),
            "中国"
        );
        assert_eq!(decode_header_value("plain subject"), "plain subject");
        assert_eq!(
            decode_header_value("Fwd: =?UTF-8?Q?Z-Library_access?="),
            "Fwd: Z-Library access"
        );
    }

    #[test]
    fn quoted_printable_and_base64_single_part() {
        let qp_body = "=E5=85=A5=E5=8F=A3=EF=BC=9Ahttps://z-lib.by/qp=3F\r\n=\r\n=E5=A4=87=E7=94=A8";
        let qp_raw = format!(
            "From: noreply@z-lib.so\r\nSubject: entry\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n{qp_body}"
        );
        let msg = parse_message(qp_raw.as_bytes());
        assert_eq!(msg.body, "入口：https://z-lib.by/qp?\r\n备用");
        assert_eq!(extract_entry(&msg.body), "https://z-lib.by/qp");

        let b64_body = b64("入口：https://z-lib.by/b64".as_bytes());
        let b64_raw = format!(
            "From: noreply@z-lib.so\r\nSubject: entry\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{b64_body}\r\n"
        );
        let msg = parse_message(b64_raw.as_bytes());
        assert_eq!(msg.body.trim(), "入口：https://z-lib.by/b64");

        // GBK 编码的 base64 正文。
        let (gbk_bytes, _, _) = encoding_rs::GBK.encode("入口 https://z-lib.by/gbk");
        let gbk_raw = format!(
            "From: noreply@z-lib.so\r\nSubject: entry\r\nContent-Type: text/plain; charset=gbk\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
            b64(&gbk_bytes)
        );
        let msg = parse_message(gbk_raw.as_bytes());
        assert_eq!(msg.body.trim(), "入口 https://z-lib.by/gbk");
    }

    #[test]
    fn multipart_alternative_and_mixed_are_parsed() {
        let raw = concat!(
            "From: \"Z-Library\" <noreply@z-lib.so>\r\n",
            "Subject: Your access link\r\n",
            "Date: Mon, 25 Dec 2026 12:00:00 +0800\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/alternative; boundary=\"bnd42\"\r\n",
            "\r\n",
            "preamble ignored\r\n",
            "--bnd42\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "Content-Transfer-Encoding: quoted-printable\r\n",
            "\r\n",
            "入口：https://z-lib.by/plain\r\n",
            "--bnd42\r\n",
            "Content-Type: text/html; charset=utf-8\r\n",
            "Content-Transfer-Encoding: base64\r\n",
            "\r\n"
        );
        let html_b64 = b64("<a href=\"https://z-lib.by/html\">html</a>".as_bytes());
        let tail = "\r\n--bnd42--\r\n";
        let full = format!("{raw}{html_b64}{tail}");
        let msg = parse_message(full.as_bytes());
        assert_eq!(msg.from, "noreply@z-lib.so");
        assert_eq!(msg.subject, "Your access link");
        assert!(msg.body.contains("https://z-lib.by/plain"));
        assert!(msg.body.contains("https://z-lib.by/html"));
        assert_eq!(extract_entry(&msg.body), "https://z-lib.by/plain");

        // multipart/mixed 里嵌套 multipart/alternative + 附件（附件忽略）。
        let nested = concat!(
            "From: noreply@z-lib.so\r\n",
            "Subject: entry\r\n",
            "Content-Type: multipart/mixed; boundary=outer\r\n",
            "\r\n",
            "--outer\r\n",
            "Content-Type: multipart/alternative; boundary=inner\r\n",
            "\r\n",
            "--inner\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "\r\n",
            "zlibrary.to/nested\r\n",
            "--inner--\r\n",
            "--outer\r\n",
            "Content-Type: application/octet-stream\r\n",
            "Content-Transfer-Encoding: base64\r\n",
            "Content-Disposition: attachment; filename=\"x.bin\"\r\n",
            "\r\n",
            "AAECAw==\r\n",
            "--outer--\r\n"
        );
        let msg = parse_message(nested.as_bytes());
        assert_eq!(msg.body.trim(), "zlibrary.to/nested");
        assert_eq!(extract_entry(&msg.body), "https://zlibrary.to/nested");
    }

    #[test]
    fn html_to_text_keeps_hrefs_and_entities() {
        let html = "<div><script>bad()</script><a target=\"_blank\" href=\"https://z-lib.by/x?a=1&amp;b=2\">入口</a><br/>下一行</div>";
        let text = html_to_text(html);
        assert!(text.contains("https://z-lib.by/x?a=1&b=2"));
        assert!(text.contains('\n'));
        assert!(!text.contains("bad()"));
        assert!(!text.contains("<div>"));
    }

    #[test]
    fn imap_quote_escapes_quotes_and_backslashes() {
        assert_eq!(imap_quote("abc"), "\"abc\"");
        assert_eq!(imap_quote("a\"b"), "\"a\\\"b\"");
        assert_eq!(imap_quote("a\\b"), "\"a\\\\b\"");
        assert_eq!(imap_quote("a\\\"b"), "\"a\\\\\\\"b\"");
        // 逻辑自检：登录命令里的引号转义结果。
        let cmd = format!("LOGIN {} {}", imap_quote("user@qq.com"), imap_quote("p\"a\\ss"));
        assert_eq!(cmd, "LOGIN \"user@qq.com\" \"p\\\"a\\\\ss\"");
    }

    #[test]
    fn build_magic_message_has_expected_headers_and_utf8_body() {
        let raw = build_magic_message("me@qq.com");
        assert!(raw.starts_with("From: me@qq.com\r\n"));
        assert!(raw.contains("\r\nTo: blackbox@z-library.so\r\n"));
        assert!(raw.contains("\r\nSubject: Z-Library access link\r\n"));
        assert!(raw.contains("Content-Type: text/plain; charset=\"UTF-8\""));
        assert!(raw.contains("Content-Transfer-Encoding: 8bit"));
        assert!(raw.contains(&format!("\r\n\r\n{BODY}\r\n")));
        assert!(raw.ends_with("\r\n"));
        assert!(raw.contains("Message-ID: <"));
        // 邮件头里没有裸 LF 注入。
        assert!(!raw.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn dot_stuffing_prefixes_leading_dots() {
        let raw = "Subject: x\r\n\r\nhello\r\n.dot\r\n..two\r\n";
        let stuffed = dot_stuff_message(raw);
        assert!(stuffed.contains("\r\n..dot\r\n"));
        assert!(stuffed.contains("\r\n...two\r\n"));
        assert!(stuffed.ends_with("\r\n"));
    }

    #[test]
    fn default_account_and_missing_credentials() {
        let acc = MailAccount::default();
        assert_eq!(acc.smtp_port, 465);
        assert_eq!(acc.imap_port, 993);
        assert!(acc.use_ssl);
        let res = send_magic_email(&acc, 1);
        assert!(!res.ok);
        assert_eq!(res.address, "");
        assert!(res.message.contains("密码"));
        let t = test_account(&acc);
        assert!(!t.ok && !t.smtp && !t.imap);
        assert!(t.error.contains("密码"));
    }

    #[test]
    fn serde_accepts_contract_fields() {
        let v = serde_json::json!({
            "email": "a@qq.com",
            "smtp_host": "smtp.qq.com",
            "smtp_port": 465,
            "imap_host": "imap.qq.com",
            "imap_port": 993,
            "password": "secret",
            "use_ssl": true
        });
        let acc: MailAccount = serde_json::from_value(v).unwrap();
        assert_eq!(acc.smtp_port, 465);
        assert_eq!(acc.imap_port, 993);
        assert!(acc.use_ssl);
    }

    #[test]
    fn literal_size_parser() {
        assert_eq!(literal_size_at_end("* 1 FETCH (BODY[] {123}"), Some(123));
        assert_eq!(literal_size_at_end("* 1 FETCH (BODY[] {12+}"), Some(12));
        assert_eq!(literal_size_at_end("a4 OK done"), None);
        assert_eq!(literal_size_at_end("{abc}"), None);
    }

    #[test]
    #[ignore = "真实 TLS 连接：需要设置 DAILY_BOOKS_TEST_MAIL_* 环境变量（QQ/163 邮箱授权码）"]
    fn real_mail_tls_connection_is_ignored_by_default() {
        let Some(email) = std::env::var("DAILY_BOOKS_TEST_MAIL_EMAIL").ok() else {
            return;
        };
        let Some(password) = std::env::var("DAILY_BOOKS_TEST_MAIL_PASSWORD").ok() else {
            return;
        };
        let account = MailAccount {
            email,
            smtp_host: std::env::var("DAILY_BOOKS_TEST_MAIL_SMTP_HOST")
                .unwrap_or_else(|_| "smtp.qq.com".into()),
            smtp_port: 465,
            imap_host: std::env::var("DAILY_BOOKS_TEST_MAIL_IMAP_HOST")
                .unwrap_or_else(|_| "imap.qq.com".into()),
            imap_port: 993,
            password,
            use_ssl: true,
        };
        let res = test_account(&account);
        println!("test_account: {res:?}");
        assert!(res.ok, "err={}", res.error);
    }
}

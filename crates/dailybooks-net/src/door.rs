//! Z-Library 入口发现（纯 HTTP 探测，不依赖数据库）。
//!
//! 行为对齐 `backend/app/services/zlib_door.py`：
//! - `eapi`：先问 `/eapi/info/domains`（顺带拿到官方域名清单），不行再退到
//!   Firefox 扩展使用的 `/eapi/info/ok`；
//! - `mirror`：抓首页，内容里出现 Z-Library 特征词才算活着；
//! - `auto`：先 eapi、后镜像；
//! - `mail`：个人入口由上层（邮件模块 / 服务层）处理，这里只返回空结果。
//!
//! 缓存（`door_state`）与设置里的 `zlib_base` 同样由上层负责；需要把上次
//! 可用入口 / 配置入口排在前面时，用 [`discover_with_hosts`]。

use std::io::Read;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 单个候选的默认探测超时（秒）。
pub const PROBE_TIMEOUT: f64 = 5.0;
/// 一次「获取最新网址」的总预算（秒）：超了就返回中文原因，不让界面无限等。
pub const DISCOVER_BUDGET: f64 = 25.0;
/// 并发探测线程上限。
pub const MAX_WORKERS: usize = 8;
/// 一批探测几个候选，命中就停。
pub const CHUNK_SIZE: usize = 8;
/// `last_good` 的复用时间（秒），供上层缓存判断。
pub const CACHE_TTL: i64 = 6 * 3600;
/// 支持的发现方式；`mail` 由上层处理。
pub const METHODS: &[&str] = &["auto", "eapi", "mirror", "mail"];
/// 探测请求专用 UA。
pub const USER_AGENT: &str = "DailyBooks/1.0 (personal library launcher)";

/// 种子域名：顺序沿用旧项目 bookdoor/config.json（前面几个是最常用的入口）。
pub const SEED_DOMAINS: &[&str] = &[
    "z-lib.by",
    "z-library.biz",
    "libb.la",
    "z-library.hn",
    "z-library.la",
    "z-library.qa",
    "z-library.website",
    "zlib.bz",
    "z-lib.gd",
    "z-lib.gl",
    "article.sk",
    "articles.sk",
    "zlib.re",
    "zlib.tw",
    "z-library.sk",
    "z-library.im",
    "z-lib.sk",
    "z-lib.fm",
    "1lib.sk",
    "z-library.gy",
];

/// 官方 Z-Access 页面列出的镜像（放在种子域名之后探测）。
pub const MIRROR_DOMAINS: &[&str] = &["libb.la", "proxy.zlibraryproxies.workers.dev"];

/// 首页出现任意一个特征词，就认为这个镜像像 Z-Library。
pub const MIRROR_MARKERS: &[&str] = &["z-library", "zlib", "z-lib", "1lib"];

static HOST_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,}$")
        .expect("HOST_RE 编译失败")
});

// ------------------------------------------------------------------ 小工具

/// 当前本地时间，ISO 8601（精确到秒，带时区偏移），与 Python `isoformat(timespec="seconds")` 对齐。
pub fn now_iso() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

/// 主机名是否合法：域名（至少两段、字母 TLD）或 IPv4；不接受端口 / 路径。
///
/// 额外接受 IPv4，方便把本机地址用于调试与测试
/// （`normalise_base("http://127.0.0.1:8080")` 在文档里就是合法例子）。
pub fn valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || !host.is_ascii() {
        return false;
    }
    if is_ipv4(host) {
        return true;
    }
    HOST_RE.is_match(host)
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|part| {
        !part.is_empty()
            && part.len() <= 3
            && part.chars().all(|c| c.is_ascii_digit())
            && (part.len() == 1 || !part.starts_with('0'))
            && part.parse::<u16>().map(|n| n <= 255).unwrap_or(false)
    })
}

/// 从主机名或地址里取出合法主机名，非法则返回空串。
pub fn clean_host(value: &str) -> String {
    let host = value.trim().to_ascii_lowercase();
    if host.contains("://") {
        let parsed = match reqwest::Url::parse(&host) {
            Ok(url) => url,
            Err(_) => return String::new(),
        };
        let host = parsed
            .host_str()
            .unwrap_or("")
            .trim_end_matches('.')
            .to_ascii_lowercase();
        return if valid_host(&host) { host } else { String::new() };
    }
    let host = host.trim_matches('.');
    if valid_host(host) {
        host.to_string()
    } else {
        String::new()
    }
}

fn strip_wrapping(value: &str) -> &str {
    value.trim().trim_matches(|c| matches!(c, '<' | '>' | '(' | ')' | '[' | ']' | '"' | '\''))
}

/// 把任意写法收敛成 `https://host`（可带非默认端口，去掉路径与末尾斜杠）。
///
/// `z-lib.by` / `https://z-lib.by/` / `http://127.0.0.1:8080` 都合法。
pub fn normalise_base(value: &str) -> String {
    let raw = strip_wrapping(value);
    if raw.is_empty() {
        return String::new();
    }
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    let url = match reqwest::Url::parse(&with_scheme) {
        Ok(url) => url,
        Err(_) => return String::new(),
    };
    let scheme = match url.scheme() {
        "http" | "https" => url.scheme().to_string(),
        _ => "https".to_string(),
    };
    let host = url
        .host_str()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if !valid_host(&host) {
        return String::new();
    }
    // 与 Python 对齐：80/443 一律省略，其余端口保留。
    let port = match url.port() {
        Some(port) if port != 80 && port != 443 => Some(port),
        _ => None,
    };
    match port {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    }
}

/// 邮件里给的个人入口：保留路径与查询串，只统一协议与主机。
pub fn normalise_entry(value: &str) -> String {
    let raw = strip_wrapping(value);
    if raw.is_empty() {
        return String::new();
    }
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    let url = match reqwest::Url::parse(&with_scheme) {
        Ok(url) => url,
        Err(_) => return String::new(),
    };
    let host = url
        .host_str()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if !valid_host(&host) {
        return String::new();
    }
    let path = url.path();
    let path = if path == "/" { "" } else { path };
    let query = url
        .query()
        .filter(|q| !q.is_empty())
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    format!("https://{host}{path}{query}")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn short_reqwest_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        return "连接超时".to_string();
    }
    if err.is_connect() {
        let detail = truncate_chars(err.to_string().trim(), 100);
        return format!("连接失败：{detail}");
    }
    let text = truncate_chars(err.to_string().trim(), 120);
    if text.is_empty() {
        "请求失败".to_string()
    } else {
        text
    }
}

fn short_io_error(err: &std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::TimedOut
        || err.to_string().to_ascii_lowercase().contains("timed out")
    {
        return "连接超时".to_string();
    }
    format!("读取响应失败：{}", truncate_chars(err.to_string().trim(), 100))
}

fn sanitize_timeout(timeout_secs: f64) -> Duration {
    let secs = if timeout_secs.is_finite() && timeout_secs > 0.0 {
        timeout_secs.max(0.05)
    } else {
        PROBE_TIMEOUT
    };
    Duration::from_secs_f64(secs)
}

// ------------------------------------------------------------------ 探测

/// 单个候选的探测结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ProbeResult {
    /// 被探测的主机名。
    pub host: String,
    /// 是否可用。
    pub ok: bool,
    /// eapi `/eapi/info/domains` 返回的官方域名清单（去重保序）。
    pub domains: Vec<String>,
    /// 跟随重定向后的最终主机名。
    pub final_host: String,
    /// 失败原因（中文短句）。
    pub error: String,
}

/// 入口发现结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DoorResult {
    /// 可用入口，例如 `https://z-lib.by`；全部失败为空串。
    pub address: String,
    /// 来源：`eapi` / `mirror`（`config` / `mail` 由上层标记）。
    pub source: String,
    /// 试过的候选地址（`https://host` 形式，保序去重）。
    pub candidates: Vec<String>,
    /// eapi 探测顺带拿到的官方域名清单（保序去重；拿不到为空）。
    pub domains: Vec<String>,
    /// 探测完成时间（ISO 8601）。
    pub checked_at: String,
    /// 是否找到可用入口。
    pub ok: bool,
    /// 失败原因（中文短句）；成功时为空串。
    pub error: String,
}

/// GET 一个地址，返回 `(状态码, 正文片段, 最终主机名)`。
fn http_get(
    url: &str,
    timeout_secs: f64,
    read_bytes: usize,
) -> Result<(u16, String, String), String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(sanitize_timeout(timeout_secs))
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .map_err(|e| format!("初始化连接失败：{}", truncate_chars(&e.to_string(), 100)))?;
    let resp = client
        .get(url)
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/json;q=0.9,*/*;q=0.8",
        )
        .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
        .send()
        .map_err(|e| short_reqwest_error(&e))?;
    let status = resp.status().as_u16();
    let final_host = resp
        .url()
        .host_str()
        .map(clean_host)
        .unwrap_or_default();
    let mut buf = Vec::new();
    resp.take(read_bytes as u64)
        .read_to_end(&mut buf)
        .map_err(|e| short_io_error(&e))?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    Ok((status, text, final_host))
}

fn fetch_json(url: &str, timeout_secs: f64) -> Result<(Value, String), String> {
    let (status, text, final_host) = http_get(url, timeout_secs, 2_000_000)?;
    if status >= 400 {
        return Err(format!("HTTP {status}"));
    }
    let value: Value = serde_json::from_str(&text).map_err(|_| "接口没有返回 JSON 对象".to_string())?;
    if !value.is_object() {
        return Err("接口没有返回 JSON 对象".to_string());
    }
    Ok((value, final_host))
}

fn is_eapi_success(payload: &Value) -> bool {
    match payload.get("success") {
        Some(Value::Number(n)) => n.as_i64() == Some(1) || n.as_f64() == Some(1.0),
        Some(Value::String(s)) => s.trim() == "1",
        Some(Value::Bool(b)) => *b,
        _ => false,
    }
}

fn extract_eapi_domains(payload: &Value) -> Option<Vec<String>> {
    if !is_eapi_success(payload) {
        return None;
    }
    let items = payload.get("domains")?.as_array()?;
    let mut domains: Vec<String> = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let domain = clean_host(obj.get("domain").and_then(|v| v.as_str()).unwrap_or(""));
        if domain.is_empty() {
            continue;
        }
        let available = match obj.get("contentAvailable") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => n.as_i64().map(|v| v != 0).unwrap_or(true),
            Some(Value::String(s)) => {
                !matches!(s.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no")
            }
            _ => true,
        };
        if available && !domains.contains(&domain) {
            domains.push(domain);
        }
    }
    if domains.is_empty() {
        None
    } else {
        Some(domains)
    }
}

/// 把探测参数收敛成 `(scheme://host[:port], hostname)`。
///
/// 平时传主机名（默认 `https://`）；调试/测试时也接受完整地址或 `host:port`。
fn target_base(host: &str) -> (String, String) {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return (String::new(), String::new());
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let Ok(url) = reqwest::Url::parse(trimmed) else {
            return (String::new(), String::new());
        };
        let hostname = clean_host(url.host_str().unwrap_or(""));
        if hostname.is_empty() {
            return (String::new(), String::new());
        }
        let port = match url.port() {
            Some(port) if port != 80 && port != 443 => format!(":{port}"),
            _ => String::new(),
        };
        return (
            format!("{}://{hostname}{port}", url.scheme()),
            hostname,
        );
    }
    if let Some((raw_host, port)) = trimmed.rsplit_once(':') {
        if !raw_host.contains(':')
            && !port.is_empty()
            && port.chars().all(|c| c.is_ascii_digit())
        {
            let hostname = clean_host(raw_host);
            if !hostname.is_empty() {
                return (format!("https://{hostname}:{port}"), hostname);
            }
        }
    }
    let hostname = clean_host(trimmed);
    if hostname.is_empty() {
        (String::new(), String::new())
    } else {
        (format!("https://{hostname}"), hostname)
    }
}

/// 用手机接口确认入口可用：先 `/eapi/info/domains`（顺带拿到官方域名清单），
/// 不行再退到官方 Firefox 扩展用的 `/eapi/info/ok`。
pub fn probe_eapi(host: &str, timeout_secs: f64) -> ProbeResult {
    let (base, hostname) = target_base(host);
    let mut result = ProbeResult {
        host: hostname.clone(),
        final_host: hostname.clone(),
        ..Default::default()
    };
    if base.is_empty() {
        result.error = "主机名不合法".to_string();
        return result;
    }

    let mut domains: Vec<String> = Vec::new();
    let mut final_host = hostname.clone();
    let mut confirmed = false;

    match fetch_json(&format!("{base}/eapi/info/domains"), timeout_secs) {
        Ok((payload, resolved_host)) => {
            if !resolved_host.is_empty() {
                final_host = resolved_host;
            }
            if let Some(list) = extract_eapi_domains(&payload) {
                domains = list;
                confirmed = true;
            }
        }
        Err(_) => {
            // 有的入口只回应轻量的 /eapi/info/ok，下面兜底。
        }
    }

    if !confirmed {
        match fetch_json(&format!("{base}/eapi/info/ok"), timeout_secs) {
            Ok((payload, resolved_host)) => {
                if !resolved_host.is_empty() {
                    final_host = resolved_host;
                }
                if is_eapi_success(&payload) {
                    confirmed = true;
                } else {
                    result.error = "接口表示不可用".to_string();
                }
            }
            Err(err) => {
                result.error = err;
            }
        }
    }

    if confirmed {
        result.ok = true;
        result.domains = domains;
        result.final_host = if final_host.is_empty() {
            hostname
        } else {
            final_host
        };
        result.error.clear();
    }
    result
}

/// 镜像探测：能抓到首页、且页面内容像 Z-Library，就算这个镜像活着。
pub fn probe_mirror(host: &str, timeout_secs: f64) -> ProbeResult {
    let (base, hostname) = target_base(host);
    let mut result = ProbeResult {
        host: hostname.clone(),
        final_host: hostname.clone(),
        ..Default::default()
    };
    if base.is_empty() {
        result.error = "主机名不合法".to_string();
        return result;
    }

    match http_get(&format!("{base}/"), timeout_secs, 200_000) {
        Ok((status, text, resolved_host)) => {
            if status >= 400 {
                result.error = format!("HTTP {status}");
                return result;
            }
            let lowered = text.to_lowercase();
            if MIRROR_MARKERS.iter().any(|marker| lowered.contains(marker)) {
                result.ok = true;
                result.final_host = if resolved_host.is_empty() {
                    hostname
                } else {
                    resolved_host
                };
                result.error.clear();
            } else {
                result.error = "页面不像 Z-Library".to_string();
            }
        }
        Err(err) => result.error = err,
    }
    result
}

/// 轻量可达性检查：拿到任何 HTTP 响应就算通（个人入口要登录，不查内容）。
///
/// 只有连不上、或明确 404/410（个人入口过期）才算失效；403/503 是 Z-Library
/// 常见的人机验证，不代表入口坏了。
pub fn probe_reachable(url: &str, timeout_secs: f64) -> ProbeResult {
    let target = if url.contains("://") {
        url.trim().to_string()
    } else {
        format!("https://{}", url.trim())
    };
    let host = reqwest::Url::parse(&target)
        .ok()
        .and_then(|u| u.host_str().map(clean_host))
        .unwrap_or_default();
    let mut result = ProbeResult {
        host: host.clone(),
        final_host: String::new(),
        ..Default::default()
    };
    if target.is_empty() || host.is_empty() {
        result.error = "入口地址不合法".to_string();
        return result;
    }

    match http_get(&target, timeout_secs, 4096) {
        Ok((status, _text, resolved_host)) => {
            if status == 404 || status == 410 {
                result.error = format!("HTTP {status}");
            } else {
                result.ok = true;
                result.final_host = if resolved_host.is_empty() {
                    host
                } else {
                    resolved_host
                };
            }
        }
        Err(err) => result.error = err,
    }
    result
}

fn probe_many<F>(hosts: &[String], prober: &F) -> Vec<ProbeResult>
where
    F: Fn(&str) -> ProbeResult + Sync,
{
    if hosts.is_empty() {
        return Vec::new();
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = hosts
            .iter()
            .take(MAX_WORKERS)
            .map(|host| scope.spawn(|| prober(host.as_str())))
            .collect();
        handles
            .into_iter()
            .zip(hosts.iter())
            .map(|(handle, host)| {
                handle.join().unwrap_or_else(|_| ProbeResult {
                    host: host.clone(),
                    error: "探测线程异常".to_string(),
                    ..Default::default()
                })
            })
            .collect()
    })
}

/// 按顺序小批探测：一批里有一个能用就停，避免一次把所有域名都敲一遍。
#[cfg(test)]
fn probe_in_chunks<F>(hosts: &[String], prober: F) -> Vec<ProbeResult>
where
    F: Fn(&str) -> ProbeResult + Sync,
{
    probe_in_chunks_with_budget(hosts, prober, None)
}

/// 带总预算的版本：超过 `deadline` 就不再开新的一批（已在飞的那批照常等完）。
fn probe_in_chunks_with_budget<F>(
    hosts: &[String],
    prober: F,
    deadline: Option<Instant>,
) -> Vec<ProbeResult>
where
    F: Fn(&str) -> ProbeResult + Sync,
{
    let mut results: Vec<ProbeResult> = Vec::new();
    for chunk in hosts.chunks(CHUNK_SIZE) {
        if let Some(limit) = deadline {
            if Instant::now() >= limit {
                break;
            }
        }
        let chunk_results = probe_many(chunk, &prober);
        let hit = chunk_results.iter().any(|item| item.ok);
        results.extend(chunk_results);
        if hit {
            break;
        }
    }
    results
}

fn extend_candidates(candidates: &mut Vec<String>, probed: &[ProbeResult]) {
    for item in probed {
        if item.host.is_empty() {
            continue;
        }
        let url = format!("https://{}", item.host);
        if !candidates.contains(&url) {
            candidates.push(url);
        }
    }
}

fn candidate_hosts(preferred_hosts: &[String]) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for value in preferred_hosts {
        let host = clean_host(value);
        if !host.is_empty() && !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    for value in SEED_DOMAINS.iter().chain(MIRROR_DOMAINS.iter()) {
        let host = clean_host(value);
        if !host.is_empty() && !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts
}

// ------------------------------------------------------------------ 对外接口

/// 找出当前可用的 Z-Library 入口，并把 `preferred_hosts`（上次可用入口 / 设置里的
/// `zlib_base` / 官方域名）排在最前面探测。
///
/// `preferred_hosts` 可以是主机名，也可以是完整地址；返回的 `source` 只会是
/// `eapi` 或 `mirror`，配置入口的 `config` 标记由上层补。
pub fn discover_with_hosts(
    method: &str,
    probe_timeout_secs: f64,
    preferred_hosts: &[String],
) -> DoorResult {
    let method = if METHODS.contains(&method) {
        method
    } else {
        "auto"
    };
    let checked_at = now_iso();
    let mut candidates: Vec<String> = Vec::new();
    let mut domains: Vec<String> = Vec::new();

    // `mail` 个人入口需要邮件模块与 door_state，由上层处理。
    if method == "mail" {
        return DoorResult {
            address: String::new(),
            source: String::new(),
            candidates,
            domains,
            checked_at,
            ok: false,
            error: "邮件入口由上层处理".to_string(),
        };
    }

    let hosts = candidate_hosts(preferred_hosts);
    // 总预算：地址探测最坏会敲 20+ 个域名，没有上限时界面要等一两分钟。
    let deadline = Instant::now()
        + sanitize_timeout(DISCOVER_BUDGET);

    // 1. eapi 探测
    if method == "auto" || method == "eapi" {
        let probed =
            probe_in_chunks_with_budget(&hosts, |host| probe_eapi(host, probe_timeout_secs), Some(deadline));
        extend_candidates(&mut candidates, &probed);
        for item in &probed {
            for domain in &item.domains {
                if !domains.contains(domain) {
                    domains.push(domain.clone());
                }
            }
        }
        if let Some(item) = probed.iter().find(|item| item.ok) {
            let host = if item.final_host.is_empty() {
                &item.host
            } else {
                &item.final_host
            };
            return DoorResult {
                address: format!("https://{host}"),
                source: "eapi".to_string(),
                candidates,
                domains,
                checked_at,
                ok: true,
                error: String::new(),
            };
        }
    }

    // 2. 镜像探测（抓首页）
    if method == "auto" || method == "mirror" {
        let probed = probe_in_chunks_with_budget(
            &hosts,
            |host| probe_mirror(host, probe_timeout_secs),
            Some(deadline),
        );
        extend_candidates(&mut candidates, &probed);
        if let Some(item) = probed.iter().find(|item| item.ok) {
            let host = if item.final_host.is_empty() {
                &item.host
            } else {
                &item.final_host
            };
            return DoorResult {
                address: format!("https://{host}"),
                source: "mirror".to_string(),
                candidates,
                domains,
                checked_at,
                ok: true,
                error: String::new(),
            };
        }
    }

    let error = if Instant::now() >= deadline {
        "25 秒内没有找到可用入口，请检查网络后重试"
    } else {
        match method {
            "eapi" => "eapi 探测没有找到可用入口",
            "mirror" => "镜像探测没有找到可用入口",
            _ => "所有候选入口都没有响应，请稍后再试",
        }
    };
    DoorResult {
        address: String::new(),
        source: String::new(),
        candidates,
        domains,
        checked_at,
        ok: false,
        error: error.to_string(),
    }
}

/// 找出当前可用的 Z-Library 入口。
///
/// - `method`：`auto` / `eapi` / `mirror`（`mail` 由上层处理；未知值按 `auto`）；
/// - `probe_timeout_secs`：单个候选的探测超时（秒），非正数时用 [`PROBE_TIMEOUT`]。
///
/// 上层负责把结果写进缓存（`door_state("last_good")`）。
pub fn discover(method: &str, probe_timeout_secs: f64) -> DoorResult {
    discover_with_hosts(method, probe_timeout_secs, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_host_accepts_domains_and_rejects_junk() {
        assert!(valid_host("z-lib.by"));
        assert!(valid_host("proxy.zlibraryproxies.workers.dev"));
        assert!(valid_host("a-b.c-d.co"));
        assert!(valid_host("127.0.0.1"));
        assert!(!valid_host("localhost"));
        assert!(!valid_host(""));
        assert!(!valid_host("z-lib.by:8080"));
        assert!(!valid_host("https://z-lib.by"));
        assert!(!valid_host("bad host"));
        assert!(!valid_host("-bad.com"));
        assert!(!valid_host("bad-.com"));
        assert!(!valid_host("zlib"));
        assert!(!valid_host("z-lib.1"));
        assert!(!valid_host(&format!("{}.com", "a".repeat(254))));
    }

    #[test]
    fn clean_host_normalises_urls_and_rejects_garbage() {
        assert_eq!(clean_host("Z-Lib.By"), "z-lib.by");
        assert_eq!(clean_host("  z-lib.by. "), "z-lib.by");
        assert_eq!(clean_host("https://z-lib.by/path?q=1"), "z-lib.by");
        assert_eq!(clean_host("http://Z-LIB.BY:8080/x"), "z-lib.by");
        assert_eq!(clean_host("ftp://files.example.com/a"), "files.example.com");
        assert_eq!(clean_host("https:///nohost"), "");
        assert_eq!(clean_host("https://bad host/"), "");
        assert_eq!(clean_host(""), "");
        assert_eq!(clean_host("not a host"), "");
    }

    #[test]
    fn normalise_base_matches_python_contract() {
        assert_eq!(normalise_base("z-lib.by"), "https://z-lib.by");
        assert_eq!(normalise_base("https://z-lib.by/"), "https://z-lib.by");
        assert_eq!(normalise_base("  <z-lib.by>  "), "https://z-lib.by");
        assert_eq!(normalise_base("z-lib.by/some/path?x=1"), "https://z-lib.by");
        assert_eq!(
            normalise_base("https://z-lib.by:443/x"),
            "https://z-lib.by"
        );
        assert_eq!(
            normalise_base("https://z-lib.by:8443/x"),
            "https://z-lib.by:8443"
        );
        assert_eq!(
            normalise_base("http://127.0.0.1:8080"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            normalise_base("http://127.0.0.1:80/"),
            "http://127.0.0.1"
        );
        assert_eq!(normalise_base("ftp://z-lib.by/a"), "https://z-lib.by");
        assert_eq!(normalise_base(""), "");
        assert_eq!(normalise_base("   "), "");
        assert_eq!(normalise_base("http://[::1]:8080"), "");
        assert_eq!(normalise_base("https://z-lib.by:abc"), "");
    }

    #[test]
    fn normalise_entry_keeps_path_and_query() {
        assert_eq!(
            normalise_entry("z-lib.by/?id=abc&x=1"),
            "https://z-lib.by?id=abc&x=1"
        );
        assert_eq!(
            normalise_entry("http://Z-LIB.BY/entry/abc?token=xyz"),
            "https://z-lib.by/entry/abc?token=xyz"
        );
        assert_eq!(normalise_entry("https://z-lib.by/"), "https://z-lib.by");
        assert_eq!(normalise_entry(""), "");
        assert_eq!(normalise_entry("https://bad host/x"), "");
    }

    #[test]
    fn constants_follow_python_reference() {
        assert_eq!(SEED_DOMAINS[0], "z-lib.by");
        assert_eq!(SEED_DOMAINS.len(), 20);
        assert_eq!(MIRROR_DOMAINS, &["libb.la", "proxy.zlibraryproxies.workers.dev"]);
        assert_eq!(MIRROR_MARKERS, &["z-library", "zlib", "z-lib", "1lib"]);
        assert_eq!(PROBE_TIMEOUT, 5.0);
        assert_eq!(DISCOVER_BUDGET, 25.0);
        assert_eq!(CHUNK_SIZE, MAX_WORKERS);
        assert_eq!(CACHE_TTL, 21600);
    }

    #[test]
    fn eapi_payload_parsing() {
        let payload: Value = serde_json::from_str(
            r#"{"success":1,"domains":[
                {"domain":"Z-Lib.By","contentAvailable":true},
                {"domain":"z-lib.by"},
                {"domain":"dead.example.com","contentAvailable":false},
                {"domain":"bad host","contentAvailable":true},
                "garbage"
            ]}"#,
        )
        .unwrap();
        assert!(is_eapi_success(&payload));
        let domains = extract_eapi_domains(&payload).unwrap();
        assert_eq!(domains, vec!["z-lib.by"]);
        assert!(!is_eapi_success(&serde_json::json!({"success": "0"})));
        assert!(is_eapi_success(&serde_json::json!({"success": "1"})));
        assert!(extract_eapi_domains(&serde_json::json!({"success": 0, "domains": []})).is_none());
        assert!(extract_eapi_domains(&serde_json::json!({"success": 1, "domains": []})).is_none());
    }

    #[test]
    fn probe_in_chunks_stops_after_first_hit_and_keeps_order() {
        let hosts = ["a.test", "b.test", "c.test", "d.test"]
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        // CHUNK_SIZE=8，四个都会探测；b 命中应返回原顺序 a,b,c,d。
        let results = probe_in_chunks(&hosts, |host| ProbeResult {
            host: host.to_string(),
            ok: host == "b.test",
            ..Default::default()
        });
        let got: Vec<&str> = results.iter().map(|r| r.host.as_str()).collect();
        assert_eq!(got, vec!["a.test", "b.test", "c.test", "d.test"]);
        assert!(results[1].ok);
    }

    #[test]
    fn probe_in_chunks_respects_total_budget() {
        // 32 个主机，每个探测 15ms，预算 40ms：只能跑完一两批就停。
        let hosts: Vec<String> = (0..32).map(|i| format!("h{i}.test")).collect();
        let started = Instant::now();
        let results = probe_in_chunks_with_budget(
            &hosts,
            |host| {
                std::thread::sleep(Duration::from_millis(15));
                ProbeResult {
                    host: host.to_string(),
                    ..Default::default()
                }
            },
            Some(started + Duration::from_millis(40)),
        );
        let elapsed = started.elapsed();
        assert!(results.len() < 32, "预算到了还在继续探测：{}", results.len());
        assert!(elapsed < Duration::from_millis(500), "预算失效：{:?}", elapsed);
    }

    #[test]
    fn probe_in_chunks_does_not_probe_later_chunks_after_hit() {
        // 17 个主机：CHUNK_SIZE=8，第一批第 2 个命中后不应再探测后面的批。
        let hosts: Vec<String> = (0..17).map(|i| format!("h{i}.test")).collect();
        let seen = std::sync::Mutex::new(Vec::<String>::new());
        let results = probe_in_chunks(&hosts, |host| {
            seen.lock().unwrap().push(host.to_string());
            ProbeResult {
                host: host.to_string(),
                ok: host == "h1.test",
                ..Default::default()
            }
        });
        assert_eq!(results.len(), 8);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 8);
        assert!(!seen.iter().any(|h| h == "h8.test"));
    }

    #[test]
    fn candidate_hosts_deduplicates_and_keeps_preferred_first() {
        let hosts = candidate_hosts(&[
            "https://last-good.example.com/path".to_string(),
            "z-lib.by".to_string(),
            "bad host".to_string(),
            "libb.la".to_string(),
        ]);
        assert_eq!(hosts[0], "last-good.example.com");
        assert_eq!(hosts[1], "z-lib.by");
        assert_eq!(hosts.iter().filter(|h| *h == "libb.la").count(), 1);
        assert!(hosts.iter().all(|h| !h.is_empty()));
    }

    #[test]
    fn discover_mail_is_left_to_upper_layer() {
        let result = discover("mail", 0.1);
        assert!(!result.ok);
        assert_eq!(result.address, "");
        assert_eq!(result.source, "");
        assert!(result.candidates.is_empty());
        assert!(result.error.contains("上层"));
        assert!(!result.checked_at.is_empty());
    }

    #[test]
    fn now_iso_has_seconds_precision_and_offset() {
        let now = now_iso();
        assert_eq!(now.len(), 25, "形如 2026-12-25T12:34:56+08:00");
        assert_eq!(now.chars().nth(10), Some('T'));
        assert!(matches!(now.chars().nth(19), Some('+') | Some('-')));
        assert_eq!(now.chars().nth(22), Some(':'));
    }

    #[test]
    #[ignore = "需要外网：真正探测 Z-Library 入口"]
    fn discover_auto_network() {
        let result = discover("auto", 4.0);
        println!("{result:?}");
        assert!(!result.checked_at.is_empty());
    }

    // ------------------------------------------------------------ 本地 mock 探测

    struct MockServer {
        base: String,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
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
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stop_thread = stop.clone();
            let handle = std::thread::spawn(move || {
                while !stop_thread.load(std::sync::atomic::Ordering::SeqCst) {
                    match server.recv_timeout(std::time::Duration::from_millis(30)) {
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
            self.stop
                .store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn respond_json(req: tiny_http::Request, status: u16, body: &str) {
        let mut response = tiny_http::Response::from_data(body.as_bytes().to_vec())
            .with_status_code(tiny_http::StatusCode(status));
        if let Ok(header) =
            tiny_http::Header::from_bytes(b"Content-Type".as_slice(), b"application/json")
        {
            response = response.with_header(header);
        }
        let _ = req.respond(response);
    }

    fn respond_text(req: tiny_http::Request, status: u16, body: &str) {
        let mut response = tiny_http::Response::from_data(body.as_bytes().to_vec())
            .with_status_code(tiny_http::StatusCode(status));
        if let Ok(header) = tiny_http::Header::from_bytes(
            b"Content-Type".as_slice(),
            b"text/html; charset=utf-8",
        ) {
            response = response.with_header(header);
        }
        let _ = req.respond(response);
    }

    #[test]
    fn target_base_accepts_hosts_urls_and_ports() {
        assert_eq!(target_base("z-lib.by"), ("https://z-lib.by".into(), "z-lib.by".into()));
        assert_eq!(
            target_base("http://127.0.0.1:8080/some/path"),
            ("http://127.0.0.1:8080".into(), "127.0.0.1".into())
        );
        assert_eq!(
            target_base("127.0.0.1:8080"),
            ("https://127.0.0.1:8080".into(), "127.0.0.1".into())
        );
        assert_eq!(target_base("bad host"), (String::new(), String::new()));
    }

    #[test]
    fn probe_eapi_local_domains_and_ok_fallback() {
        let server = MockServer::start(|req| {
            if req.url() == "/eapi/info/domains" {
                respond_json(
                    req,
                    200,
                    r#"{"success":1,"domains":[{"domain":"z-lib.by","contentAvailable":true},{"domain":"dead.example.com","contentAvailable":false}]}"#,
                );
            } else {
                respond_json(req, 404, r#"{"success":0}"#);
            }
        });
        let result = probe_eapi(&server.base, 2.0);
        assert!(result.ok, "{result:?}");
        assert_eq!(result.domains, vec!["z-lib.by"]);
        assert_eq!(result.host, "127.0.0.1");
        assert_eq!(result.final_host, "127.0.0.1");
        assert_eq!(result.error, "");

        // /eapi/info/domains 不返回域名清单时退到 /eapi/info/ok
        let server = MockServer::start(|req| match req.url() {
            "/eapi/info/domains" => respond_json(req, 200, r#"{"success":0,"domains":[]}"#),
            "/eapi/info/ok" => respond_json(req, 200, r#"{"success":"1"}"#),
            _ => respond_json(req, 404, "{}"),
        });
        let result = probe_eapi(&server.base, 2.0);
        assert!(result.ok, "{result:?}");
        assert!(result.domains.is_empty());
        assert_eq!(result.error, "");
    }

    #[test]
    fn probe_eapi_local_failure_reports_chinese_error() {
        let server = MockServer::start(|req| match req.url() {
            "/eapi/info/domains" => respond_json(req, 200, "not json"),
            "/eapi/info/ok" => respond_json(req, 200, r#"{"success":0}"#),
            _ => respond_json(req, 404, "{}"),
        });
        let result = probe_eapi(&server.base, 2.0);
        assert!(!result.ok);
        assert_eq!(result.error, "接口表示不可用");
    }

    #[test]
    fn probe_mirror_local_hit_and_miss() {
        let server = MockServer::start(|req| {
            respond_text(req, 200, "<html><title>Z-Library</title></html>");
        });
        let result = probe_mirror(&server.base, 2.0);
        assert!(result.ok, "{result:?}");
        assert_eq!(result.host, "127.0.0.1");
        assert_eq!(result.error, "");

        let server = MockServer::start(|req| {
            respond_text(req, 200, "<html><title>Other Site</title></html>");
        });
        let result = probe_mirror(&server.base, 2.0);
        assert!(!result.ok);
        assert_eq!(result.error, "页面不像 Z-Library");

        let server = MockServer::start(|req| respond_text(req, 502, "bad gateway"));
        let result = probe_mirror(&server.base, 2.0);
        assert!(!result.ok);
        assert_eq!(result.error, "HTTP 502");
    }

    #[test]
    fn probe_reachable_local_status_rules() {
        // 403/503 是常见人机验证，算「通」
        let server = MockServer::start(|req| respond_text(req, 403, "forbidden"));
        let result = probe_reachable(&format!("{}/profile/abc", server.base), 2.0);
        assert!(result.ok, "{result:?}");
        assert_eq!(result.host, "127.0.0.1");
        assert_eq!(result.final_host, "127.0.0.1");

        let server = MockServer::start(|req| respond_text(req, 503, "busy"));
        assert!(probe_reachable(&server.base, 2.0).ok);

        // 404/410 才算入口失效
        let server = MockServer::start(|req| respond_text(req, 404, "gone"));
        let result = probe_reachable(&server.base, 2.0);
        assert!(!result.ok);
        assert_eq!(result.error, "HTTP 404");

        let server = MockServer::start(|req| respond_text(req, 410, "gone"));
        let result = probe_reachable(&server.base, 2.0);
        assert!(!result.ok);
        assert_eq!(result.error, "HTTP 410");
    }
}

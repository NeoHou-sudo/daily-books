//! 大模型调用：OpenAI 兼容协议 + Anthropic 协议（`reqwest` blocking）。
//!
//! 行为对齐 `backend/app/services/llm.py`：
//! - OpenAI 兼容：POST `{base}/chat/completions`，`Authorization: Bearer <key>`，
//!   `base` 已含 `/v1` 时不重复拼；取 `choices[0].message.content`；
//! - Anthropic：POST `{base}/messages`，`x-api-key` + `anthropic-version: 2023-06-01`，
//!   `system` 单独一个字段（多条用换行连接），`messages` 只放 `user` / `assistant`，
//!   响应取 `content` 里的文本块（等价于 `content[0].text`，多块自动拼接）。
//!
//! 错误统一是中文短句，响应正文截断到 200 字符；不把 API Key 写进错误。

use std::time::{Duration, Instant};

use reqwest::header::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Anthropic 协议固定版本头。
pub const ANTHROPIC_VERSION: &str = "2023-06-01";
/// 默认请求超时（秒）。
pub const DEFAULT_TIMEOUT: f64 = 120.0;
/// Anthropic 单次回复上限（与旧实现一致）。
pub const ANTHROPIC_MAX_TOKENS: u64 = 512;
/// 错误里截取的响应正文长度（字符）。
pub const ERROR_BRIEF_CHARS: usize = 200;

/// 大模型配置（`llm_providers` 表的一行，`api_key` 来自加密 secrets 表）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LlmProvider {
    pub id: i64,
    pub name: String,
    /// `openai`（OpenAI 兼容）或 `anthropic`；其他值按 OpenAI 兼容处理。
    pub kind: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub enabled: bool,
}

/// 连通性测试结果。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TestResult {
    pub model: String,
    pub reply: String,
    pub elapsed: f64,
}

/// 一次构造好的 HTTP 请求（纯数据，便于单测）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmHttpRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

// ------------------------------------------------------------------ 小工具

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn brief_text(body: &str) -> String {
    let compact = collapse_whitespace(body);
    if compact.is_empty() {
        return "(空响应)".to_string();
    }
    truncate_chars(&compact, ERROR_BRIEF_CHARS)
}

fn timeout_duration(secs: f64) -> Duration {
    let value = if secs.is_finite() && secs > 0.0 && secs >= 0.05 {
        secs
    } else if secs.is_finite() && secs > 0.0 {
        0.05
    } else {
        DEFAULT_TIMEOUT
    };
    Duration::from_secs_f64(value)
}

fn short_transport_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        return "请求超时".to_string();
    }
    if err.is_connect() {
        return format!("连接失败：{}", truncate_chars(err.to_string().trim(), 120));
    }
    truncate_chars(err.to_string().trim(), 160)
}

fn is_anthropic(provider: &LlmProvider) -> bool {
    provider.kind.trim().eq_ignore_ascii_case("anthropic")
}

fn url_has_v1(base: &str) -> bool {
    if let Ok(url) = reqwest::Url::parse(base) {
        if let Some(segments) = url.path_segments() {
            return segments.into_iter().any(|seg| seg.eq_ignore_ascii_case("v1"));
        }
    }
    base.split('/').any(|seg| seg.eq_ignore_ascii_case("v1"))
}

/// OpenAI 兼容接口地址：`base` 已含 `/v1` 则不重复加。
pub fn openai_endpoint(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return String::new();
    }
    if url_has_v1(base) {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

/// Anthropic 接口地址：与旧实现一致，直接拼 `{base}/messages`（`base` 通常已含 `/v1`）。
pub fn anthropic_endpoint(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return String::new();
    }
    format!("{base}/messages")
}

// ------------------------------------------------------------------ 请求体

/// 构造 OpenAI 兼容请求体。
pub fn build_openai_body(
    provider: &LlmProvider,
    messages: &[(String, String)],
    temperature: f64,
) -> Value {
    let items: Vec<Value> = messages
        .iter()
        .map(|(role, content)| json!({"role": role, "content": content}))
        .collect();
    json!({
        "model": provider.model,
        "messages": items,
        "temperature": temperature,
    })
}

/// 构造 Anthropic 请求体：`system` 单独字段，`messages` 只放 `user` / `assistant`。
pub fn build_anthropic_body(
    provider: &LlmProvider,
    messages: &[(String, String)],
    temperature: f64,
) -> Value {
    let system = messages
        .iter()
        .filter(|(role, _)| role.trim().eq_ignore_ascii_case("system"))
        .map(|(_, content)| content.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let convo: Vec<Value> = messages
        .iter()
        .filter_map(|(role, content)| {
            let role = role.trim().to_ascii_lowercase();
            if role == "user" || role == "assistant" {
                Some(json!({"role": role, "content": content}))
            } else {
                None
            }
        })
        .collect();
    let mut body = json!({
        "model": provider.model,
        "max_tokens": ANTHROPIC_MAX_TOKENS,
        "temperature": temperature,
        "messages": convo,
    });
    if !system.is_empty() {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("system".to_string(), Value::String(system));
        }
    }
    body
}

/// 校验配置并构造完整请求（地址、请求头、请求体）。
pub fn build_request(
    provider: &LlmProvider,
    messages: &[(String, String)],
    temperature: f64,
) -> Result<LlmHttpRequest, String> {
    let base = provider.base_url.trim();
    if base.is_empty() {
        return Err("没有配置接口地址".to_string());
    }
    if provider.model.trim().is_empty() {
        return Err("没有配置模型".to_string());
    }
    let api_key = provider.api_key.trim();
    if api_key.is_empty() {
        let name = if provider.name.trim().is_empty() {
            "大模型"
        } else {
            provider.name.trim()
        };
        return Err(format!("「{name}」没有配置 API Key"));
    }

    if is_anthropic(provider) {
        let url = anthropic_endpoint(base);
        let headers = vec![
            ("x-api-key".to_string(), api_key.to_string()),
            (
                "anthropic-version".to_string(),
                ANTHROPIC_VERSION.to_string(),
            ),
            ("Content-Type".to_string(), "application/json".to_string()),
        ];
        let body = build_anthropic_body(provider, messages, temperature);
        Ok(LlmHttpRequest { url, headers, body })
    } else {
        let url = openai_endpoint(base);
        let headers = vec![
            (
                "Authorization".to_string(),
                format!("Bearer {api_key}"),
            ),
            ("Content-Type".to_string(), "application/json".to_string()),
        ];
        let body = build_openai_body(provider, messages, temperature);
        Ok(LlmHttpRequest { url, headers, body })
    }
}

// ------------------------------------------------------------------ 响应解析

fn value_to_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .filter_map(|item| match item {
                    Value::String(text) => Some(text.clone()),
                    Value::Object(obj) => obj.get("text").and_then(|v| v.as_str()).map(|s| s.to_string()),
                    _ => None,
                })
                .collect();
            Some(parts.join(""))
        }
        _ => None,
    }
}

/// 解析 OpenAI 兼容响应，取 `choices[0].message.content`。
pub fn parse_openai_response(body: &str) -> Result<String, String> {
    let data: Value = serde_json::from_str(body)
        .map_err(|_| format!("返回格式无法解析：{}", brief_text(body)))?;
    let content = data
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"));
    let text = value_to_text(content)
        .ok_or_else(|| format!("返回格式无法解析：{}", brief_text(body)))?;
    Ok(text.trim().to_string())
}

/// 解析 Anthropic 响应：取 `content` 里所有文本块（`content[0].text` 为最常见形态）。
pub fn parse_anthropic_response(body: &str) -> Result<String, String> {
    let data: Value = serde_json::from_str(body)
        .map_err(|_| format!("返回格式无法解析：{}", brief_text(body)))?;
    let parts = data
        .get("content")
        .and_then(|content| content.as_array())
        .ok_or_else(|| format!("返回格式无法解析：{}", brief_text(body)))?;
    let mut saw_text = false;
    let mut out = String::new();
    for item in parts {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let kind = obj.get("type").and_then(|v| v.as_str()).unwrap_or("text");
        if !kind.eq_ignore_ascii_case("text") {
            continue;
        }
        if let Some(text) = obj.get("text").and_then(|v| v.as_str()) {
            saw_text = true;
            out.push_str(text);
        }
    }
    if !saw_text {
        return Err(format!("返回格式无法解析：{}", brief_text(body)));
    }
    Ok(out.trim().to_string())
}

// ------------------------------------------------------------------ 对外调用

/// 失败重试次数（v3.5 AC4：单次对话失败后重试一次，总耗时仍在后台线程里）。
pub const RETRIES: usize = 1;

/// 发一次对话，返回纯文本；失败返回中文错误（HTTP 响应正文截断到 200 字符）。
///
/// `messages` 的每个元素是 `(role, content)`，例如
/// `("system", "...")`、`("user", "...")`。`timeout_secs` 非正数时用 120 秒。
///
/// 失败会重试 [`RETRIES`] 次（与 v2 口径一致），全部失败才返回错误。
pub fn chat(
    provider: &LlmProvider,
    messages: &[(String, String)],
    temperature: f64,
    timeout_secs: f64,
) -> Result<String, String> {
    let mut last_error = String::new();
    for attempt in 0..=RETRIES {
        match chat_once(provider, messages, temperature, timeout_secs) {
            Ok(reply) => return Ok(reply),
            Err(message) => {
                last_error = message;
            }
        }
        if attempt < RETRIES {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    Err(last_error)
}

/// 单次对话（不重试）。
fn chat_once(
    provider: &LlmProvider,
    messages: &[(String, String)],
    temperature: f64,
    timeout_secs: f64,
) -> Result<String, String> {
    let request = build_request(provider, messages, temperature)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(timeout_duration(timeout_secs))
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{}", truncate_chars(&e.to_string(), 160)))?;

    let mut builder = client.post(&request.url);
    for (name, value) in &request.headers {
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("请求头名称无效：{name}"))?;
        let header_value = HeaderValue::from_str(value)
            .map_err(|_| format!("请求头内容无效：{name}"))?;
        builder = builder.header(header_name, header_value);
    }
    let resp = builder
        .json(&request.body)
        .send()
        .map_err(|e| format!("请求失败：{}", short_transport_error(&e)))?;
    let status = resp.status().as_u16();
    let body = resp
        .text()
        .map_err(|e| format!("读取响应失败：{}", short_transport_error(&e)))?;
    if status >= 400 {
        return Err(format!("HTTP {status}：{}", brief_text(&body)));
    }
    if is_anthropic(provider) {
        parse_anthropic_response(&body)
    } else {
        parse_openai_response(&body)
    }
}

/// 连通性测试：让模型回一句固定的话，返回模型名、回复（最多 200 字）与耗时（秒）。
pub fn test_provider(provider: &LlmProvider, timeout_secs: f64) -> Result<TestResult, String> {
    let started = Instant::now();
    let messages = vec![
        (
            "system".to_string(),
            "你是一个简洁的助手，只回答一个短句。".to_string(),
        ),
        ("user".to_string(), "用一句中文确认你在线。".to_string()),
    ];
    let reply = chat(provider, &messages, 0.2, timeout_secs)?;
    let elapsed = (started.elapsed().as_secs_f64() * 100.0).round() / 100.0;
    Ok(TestResult {
        model: provider.model.clone(),
        reply: truncate_chars(&reply, 200),
        elapsed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn provider(kind: &str, base_url: &str) -> LlmProvider {
        LlmProvider {
            id: 1,
            name: "Test".to_string(),
            kind: kind.to_string(),
            base_url: base_url.to_string(),
            model: "test-model".to_string(),
            api_key: "sk-test-key".to_string(),
            enabled: true,
        }
    }

    fn messages() -> Vec<(String, String)> {
        vec![
            ("system".to_string(), "你是助手".to_string()),
            ("user".to_string(), "你好".to_string()),
            ("assistant".to_string(), "你好！".to_string()),
            ("user".to_string(), "再说一句".to_string()),
        ]
    }

    // ------------------------------------------------------------ 地址与请求体

    #[test]
    fn endpoints_do_not_duplicate_v1() {
        assert_eq!(
            openai_endpoint("https://api.deepseek.com/v1"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            openai_endpoint("https://api.deepseek.com/v1/"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            openai_endpoint("https://api.deepseek.com"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            openai_endpoint("https://proxy.example.com/openai/v1"),
            "https://proxy.example.com/openai/v1/chat/completions"
        );
        assert_eq!(openai_endpoint("  "), "");

        assert_eq!(
            anthropic_endpoint("https://api.anthropic.com/v1"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            anthropic_endpoint("https://api.anthropic.com/v1/"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            anthropic_endpoint("https://api.anthropic.com"),
            "https://api.anthropic.com/messages"
        );
        assert_eq!(anthropic_endpoint(""), "");
    }

    #[test]
    fn build_openai_request_matches_contract() {
        let p = provider("openai", "https://api.deepseek.com/v1");
        let msgs = messages();
        let req = build_request(&p, &msgs, 0.7).unwrap();
        assert_eq!(req.url, "https://api.deepseek.com/v1/chat/completions");
        assert!(req
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer sk-test-key"));
        assert!(req
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v == "application/json"));
        assert_eq!(req.body["model"], "test-model");
        assert_eq!(req.body["temperature"], 0.7);
        let got = req.body["messages"].as_array().unwrap();
        assert_eq!(got.len(), 4);
        assert_eq!(got[0]["role"], "system");
        assert_eq!(got[0]["content"], "你是助手");
        assert_eq!(got[2]["role"], "assistant");
        // OpenAI 兼容协议保留全部消息，不做 system 拆分
        assert_eq!(got[3]["content"], "再说一句");
    }

    #[test]
    fn build_anthropic_request_splits_system_and_filters_roles() {
        let p = provider("anthropic", "https://api.anthropic.com/v1");
        let mut msgs = messages();
        msgs.push(("system".to_string(), "第二条系统提示".to_string()));
        msgs.push(("tool".to_string(), "忽略我".to_string()));
        let req = build_request(&p, &msgs, 0.2).unwrap();
        assert_eq!(req.url, "https://api.anthropic.com/v1/messages");
        assert!(req
            .headers
            .iter()
            .any(|(k, v)| k == "x-api-key" && v == "sk-test-key"));
        assert!(req
            .headers
            .iter()
            .any(|(k, v)| k == "anthropic-version" && v == ANTHROPIC_VERSION));
        assert!(!req.headers.iter().any(|(k, _)| k == "Authorization"));
        assert_eq!(req.body["model"], "test-model");
        assert_eq!(req.body["max_tokens"], 512);
        assert_eq!(req.body["temperature"], 0.2);
        assert_eq!(req.body["system"], "你是助手\n第二条系统提示");
        let got = req.body["messages"].as_array().unwrap();
        assert_eq!(got.len(), 3, "system 与未知角色都不进 messages");
        assert_eq!(got[0]["role"], "user");
        assert_eq!(got[1]["role"], "assistant");
        assert_eq!(got[2]["role"], "user");
        assert_eq!(got[2]["content"], "再说一句");

        // 没有 system 时不写 system 字段
        let only_user = vec![("user".to_string(), "你好".to_string())];
        let req = build_request(&p, &only_user, 0.5).unwrap();
        assert!(req.body.get("system").is_none());
        assert_eq!(req.body["messages"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn build_request_kind_is_case_insensitive_and_unknown_falls_back_openai() {
        let p = provider("Anthropic", "https://api.anthropic.com/v1");
        assert_eq!(
            build_request(&p, &[], 0.5).unwrap().url,
            "https://api.anthropic.com/v1/messages"
        );
        let p = provider("something-else", "https://example.com/v1");
        let req = build_request(&p, &[], 0.5).unwrap();
        assert_eq!(req.url, "https://example.com/v1/chat/completions");
        assert!(req.headers.iter().any(|(k, _)| k == "Authorization"));
    }

    #[test]
    fn build_request_validates_configuration() {
        let p = provider("openai", "https://api.deepseek.com/v1");
        let mut empty_base = p.clone();
        empty_base.base_url = "  ".into();
        assert!(build_request(&empty_base, &[], 0.7).unwrap_err().contains("接口地址"));

        let mut empty_model = p.clone();
        empty_model.model = "".into();
        assert!(build_request(&empty_model, &[], 0.7).unwrap_err().contains("模型"));

        let mut no_key = p.clone();
        no_key.api_key = "  ".into();
        let err = build_request(&no_key, &[], 0.7).unwrap_err();
        assert!(err.contains("「Test」没有配置 API Key"), "{err}");
    }

    // ------------------------------------------------------------ 响应解析

    #[test]
    fn parse_openai_response_variants() {
        let body = r#"{"choices":[{"message":{"role":"assistant","content":"  你好呀  "}}]}"#;
        assert_eq!(parse_openai_response(body).unwrap(), "你好呀");

        let body = r#"{"choices":[{"message":{"content":[{"type":"text","text":"第一段"},{"type":"text","text":"第二段"}]}}]}"#;
        assert_eq!(parse_openai_response(body).unwrap(), "第一段第二段");

        let body = r#"{"choices":[{"message":{"content":""}}]}"#;
        assert_eq!(parse_openai_response(body).unwrap(), "");

        let err = parse_openai_response(r#"{"choices":[]}"#).unwrap_err();
        assert!(err.contains("返回格式无法解析"), "{err}");
        let err = parse_openai_response("not json").unwrap_err();
        assert!(err.contains("返回格式无法解析"), "{err}");
        let err = parse_openai_response(r#"{"choices":[{"message":{"content":null}}]}"#).unwrap_err();
        assert!(err.contains("返回格式无法解析"), "{err}");
    }

    #[test]
    fn parse_anthropic_response_variants() {
        let body = r#"{"content":[{"type":"text","text":"  在线  "}]}"#;
        assert_eq!(parse_anthropic_response(body).unwrap(), "在线");

        let body = r#"{"content":[{"type":"thinking","text":"不算"},{"type":"text","text":"甲"},{"type":"text","text":"乙"}]}"#;
        assert_eq!(parse_anthropic_response(body).unwrap(), "甲乙");

        // 没有 type 字段但只有 text 时也接受
        let body = r#"{"content":[{"text":"旧格式"}]}"#;
        assert_eq!(parse_anthropic_response(body).unwrap(), "旧格式");

        let err = parse_anthropic_response(r#"{"content":[]}"#).unwrap_err();
        assert!(err.contains("返回格式无法解析"), "{err}");
        let err = parse_anthropic_response(r#"{"content":[{"type":"tool_use"}]}"#).unwrap_err();
        assert!(err.contains("返回格式无法解析"), "{err}");
        let err = parse_anthropic_response(r#"{"error":"bad"}"#).unwrap_err();
        assert!(err.contains("返回格式无法解析"), "{err}");
        let err = parse_anthropic_response("oops").unwrap_err();
        assert!(err.contains("返回格式无法解析"), "{err}");
    }

    #[test]
    fn error_brief_text_is_truncated_and_compact() {
        let long = format!("第一行\n\n  {}\n结尾", "长".repeat(500));
        let brief = brief_text(&long);
        assert_eq!(brief.chars().count(), ERROR_BRIEF_CHARS);
        assert!(!brief.contains('\n'));
        assert!(brief.starts_with("第一行 长"));
        assert_eq!(brief_text("   \n "), "(空响应)");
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

    fn respond(
        req: tiny_http::Request,
        status: u16,
        content_type: &str,
        body: &str,
    ) {
        let mut response = tiny_http::Response::from_data(body.as_bytes().to_vec())
            .with_status_code(tiny_http::StatusCode(status));
        if let Ok(header) =
            tiny_http::Header::from_bytes(b"Content-Type".as_slice(), content_type.as_bytes())
        {
            response = response.with_header(header);
        }
        let _ = req.respond(response);
    }

    fn header_of(req: &tiny_http::Request, name: &str) -> String {
        req.headers()
            .iter()
            .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str().to_string())
            .unwrap_or_default()
    }

    #[test]
    fn mock_openai_chat_roundtrip() {
        let seen: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_handler = seen.clone();
        let server = MockServer::start(move |mut req| {
            let path = req.url().to_string();
            let auth = header_of(&req, "Authorization");
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            seen_handler.lock().unwrap().push((path, auth, body));
            respond(
                req,
                200,
                "application/json",
                r#"{"choices":[{"message":{"role":"assistant","content":"  mock 回复  "}}]}"#,
            );
        });

        // base 不带 /v1，应自动补上
        let p = provider("openai", &server.base);
        let msgs = vec![("user".to_string(), "你好".to_string())];
        let reply = chat(&p, &msgs, 0.3, 5.0).expect("chat 应成功");
        assert_eq!(reply, "mock 回复");

        let logged = seen.lock().unwrap();
        assert_eq!(logged.len(), 1);
        let (path, auth, body) = &logged[0];
        assert_eq!(path, "/v1/chat/completions");
        assert_eq!(auth, "Bearer sk-test-key");
        let parsed: Value = serde_json::from_str(body).unwrap();
        assert_eq!(parsed["model"], "test-model");
        assert_eq!(parsed["temperature"], 0.3);
        assert_eq!(parsed["messages"][0]["content"], "你好");
    }

    #[test]
    fn mock_anthropic_chat_roundtrip() {
        #[derive(Default)]
        struct Capture {
            path: String,
            api_key: String,
            version: String,
            body: String,
        }
        let seen = Arc::new(Mutex::new(Capture::default()));
        let seen_handler = seen.clone();
        let server = MockServer::start(move |mut req| {
            let path = req.url().to_string();
            let api_key = header_of(&req, "x-api-key");
            let version = header_of(&req, "anthropic-version");
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            {
                let mut cap = seen_handler.lock().unwrap();
                cap.path = path;
                cap.api_key = api_key;
                cap.version = version;
                cap.body = body;
            }
            respond(
                req,
                200,
                "application/json",
                r#"{"content":[{"type":"text","text":"anthropic 回复"}]}"#,
            );
        });

        let p = provider("anthropic", &format!("{}/v1", server.base));
        let msgs = vec![
            ("system".to_string(), "系统提示".to_string()),
            ("user".to_string(), "问题".to_string()),
        ];
        let reply = chat(&p, &msgs, 0.1, 5.0).expect("anthropic chat 应成功");
        assert_eq!(reply, "anthropic 回复");

        let cap = seen.lock().unwrap();
        assert_eq!(cap.path, "/v1/messages");
        assert_eq!(cap.api_key, "sk-test-key");
        assert_eq!(cap.version, ANTHROPIC_VERSION);
        let parsed: Value = serde_json::from_str(&cap.body).unwrap();
        assert_eq!(parsed["system"], "系统提示");
        assert_eq!(parsed["messages"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["messages"][0]["role"], "user");
    }

    #[test]
    fn mock_http_error_is_truncated_and_never_leaks_key() {
        let server = MockServer::start(move |req| {
            let long_body = format!("错误详情：{}", "非常长的服务端报错".repeat(80));
            respond(req, 401, "text/plain; charset=utf-8", &long_body);
        });
        let p = provider("openai", &format!("{}/v1", server.base));
        let err = chat(&p, &[], 0.7, 5.0).unwrap_err();
        assert!(err.starts_with("HTTP 401："), "{err}");
        assert!(err.contains("错误详情：非常长的服务端报错"), "{err}");
        assert!(err.chars().count() <= 10 + ERROR_BRIEF_CHARS, "错误信息应截断");
        assert!(!err.contains("sk-test-key"), "错误信息不能带出 API Key");
    }

    #[test]
    fn mock_bad_response_json_reports_truncated_body() {
        let server = MockServer::start(move |req| {
            respond(req, 200, "text/html", "<html>bad gateway</html>");
        });
        let p = provider("openai", &format!("{}/v1", server.base));
        let err = chat(&p, &[], 0.7, 5.0).unwrap_err();
        assert!(err.starts_with("返回格式无法解析："), "{err}");
        assert!(err.contains("<html>bad gateway</html>"), "{err}");
    }

    #[test]
    fn mock_test_provider_reports_model_reply_elapsed_and_truncates_reply() {
        let long_reply = "在".repeat(260);
        let reply_json = serde_json::json!({
            "choices": [{"message": {"role": "assistant", "content": long_reply}}]
        })
        .to_string();
        let server = MockServer::start(move |req| {
            respond(req, 200, "application/json", &reply_json);
        });
        let p = provider("openai", &format!("{}/v1", server.base));
        let result = test_provider(&p, 5.0).expect("连通性测试应成功");
        assert_eq!(result.model, "test-model");
        assert_eq!(result.reply.chars().count(), 200);
        assert!(result.reply.starts_with("在"));
        assert!(result.elapsed >= 0.0);
    }

    #[test]
    fn mock_transport_error_is_chinese() {
        // 直接连一个未监听的本地端口（连接会被立刻拒绝）
        let p = provider("openai", "http://127.0.0.1:1/v1");
        let err = chat(&p, &[], 0.7, 1.0).unwrap_err();
        assert!(err.starts_with("请求失败："), "{err}");
        assert!(!err.contains("sk-test-key"));
    }

    #[test]
    fn llm_provider_serde_defaults() {
        let value: LlmProvider = serde_json::from_str(r#"{"id":7,"name":"X"}"#).unwrap();
        assert_eq!(value.id, 7);
        assert_eq!(value.kind, "");
        assert_eq!(value.api_key, "");
        assert!(!value.enabled);
    }
}

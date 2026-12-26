//! 网络抓取：GET + 书源 headers + 超时 + 自动按 charset/响应头/探测解码。
//!
//! 生产环境用 [`HttpFetcher`]（reqwest blocking）；测试/离线解析可以自己实现 [`Fetcher`]，
//! 把 fixture 页面喂给 `search_with` / `book_info_with` / `toc_with` / `content_with`。

use crate::encoding::decode_html;
use crate::engine::resolve_url;
use crate::error::ScrapeError;
use crate::model::{BookSource, FetchedPage};
use reqwest::blocking::Client;
use reqwest::header::{HeaderName, HeaderValue};
use std::collections::BTreeMap;
use std::time::Duration;
use url::Url;

/// 默认单次请求超时。
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

/// 书源未配置 User-Agent 时使用的默认 UA（移动端 Chrome）。
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 13; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36";

/// 抓取抽象，便于离线测试注入 fixture（不依赖外网）。
pub trait Fetcher {
    fn fetch(
        &self,
        source: &BookSource,
        url: &str,
        timeout: Duration,
    ) -> Result<FetchedPage, ScrapeError>;
}

impl<F> Fetcher for F
where
    F: Fn(&BookSource, &str, Duration) -> Result<FetchedPage, ScrapeError>,
{
    fn fetch(
        &self,
        source: &BookSource,
        url: &str,
        timeout: Duration,
    ) -> Result<FetchedPage, ScrapeError> {
        self(source, url, timeout)
    }
}

/// 真实的 HTTP 抓取器（基于 reqwest blocking）。
#[derive(Debug, Clone, Copy, Default)]
pub struct HttpFetcher;

impl Fetcher for HttpFetcher {
    fn fetch(
        &self,
        source: &BookSource,
        url: &str,
        timeout: Duration,
    ) -> Result<FetchedPage, ScrapeError> {
        fetch_url_impl(source, url, timeout)
    }
}

/// 用默认客户端抓取一个 URL（自动解析相对地址、套用书源 headers、按编码解码）。
pub fn fetch_url(
    source: &BookSource,
    url: &str,
    timeout: Duration,
) -> Result<FetchedPage, ScrapeError> {
    HttpFetcher.fetch(source, url, timeout)
}

/// 校验请求头名称/值是否合法（供 `validate_source` 复用）。
pub fn validate_header(name: &str, value: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("请求头名称为空".to_string());
    }
    HeaderName::from_bytes(name.as_bytes())
        .map_err(|e| format!("请求头名称不合法 `{name}`: {e}"))?;
    HeaderValue::from_str(value).map_err(|e| format!("请求头 `{name}` 的值不合法: {e}"))?;
    Ok(())
}

fn fetch_url_impl(
    source: &BookSource,
    url: &str,
    timeout: Duration,
) -> Result<FetchedPage, ScrapeError> {
    let raw = url.trim();
    if raw.is_empty() {
        return Err(ScrapeError::Url("抓取地址为空".to_string()));
    }
    let target = if source.base_url.trim().is_empty() {
        raw.to_string()
    } else {
        resolve_url(&source.base_url, raw)
    };
    let parsed = Url::parse(&target)
        .map_err(|e| ScrapeError::Url(format!("地址不合法 `{target}`: {e}")))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(ScrapeError::Url(format!(
                "仅支持 http/https 地址，收到 `{other}`: {target}"
            )))
        }
    }

    let timeout = if timeout.is_zero() {
        DEFAULT_TIMEOUT
    } else {
        timeout
    };

    // 合并默认头与书源自定义头（书源覆盖默认，键大小写不敏感）
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    headers.insert("user-agent".to_string(), DEFAULT_USER_AGENT.to_string());
    headers.insert(
        "accept-language".to_string(),
        "zh-CN,zh;q=0.9,en;q=0.5".to_string(),
    );
    headers.insert(
        "accept".to_string(),
        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8".to_string(),
    );
    for (k, v) in &source.headers {
        headers.insert(k.trim().to_ascii_lowercase(), v.clone());
    }

    let client = Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .map_err(|e| ScrapeError::Request(format!("HTTP 客户端初始化失败: {e}")))?;

    let mut request = client.get(parsed.clone());
    for (k, v) in &headers {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| ScrapeError::Header(format!("请求头名称不合法 `{k}`: {e}")))?;
        let value = HeaderValue::from_str(v)
            .map_err(|e| ScrapeError::Header(format!("请求头 `{k}` 的值不合法: {e}")))?;
        request = request.header(name, value);
    }

    let response = request.send().map_err(|e| map_reqwest_error(&target, e))?;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let final_url = response.url().to_string();

    if !(200..300).contains(&status) {
        return Err(ScrapeError::HttpStatus {
            status,
            url: final_url,
        });
    }

    let bytes = response
        .bytes()
        .map_err(|e| map_reqwest_error(&final_url, e))?;

    let declared = {
        let c = source.charset.trim();
        if c.is_empty() {
            None
        } else {
            Some(c)
        }
    };
    let (html, charset) = decode_html(&bytes, declared, content_type.as_deref());

    Ok(FetchedPage {
        url: target,
        final_url,
        status,
        html,
        charset,
    })
}

fn map_reqwest_error(url: &str, err: reqwest::Error) -> ScrapeError {
    if err.is_timeout() {
        ScrapeError::Timeout(format!("{url}: {err}"))
    } else if err.is_connect() {
        ScrapeError::Request(format!("连接失败 {url}: {err}"))
    } else if err.is_redirect() {
        ScrapeError::Request(format!("重定向失败 {url}: {err}"))
    } else {
        ScrapeError::Request(format!("请求 {url} 失败: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn header_validation() {
        assert!(validate_header("User-Agent", "DailyBooks/3.0").is_ok());
        assert!(validate_header("X-Test", "abc").is_ok());
        assert!(validate_header("", "x").is_err());
        assert!(validate_header("Bad Header", "x").is_err());
        assert!(validate_header("X-Test", "a\nb").is_err());
    }

    #[test]
    fn fetch_local_http_follows_redirect_sends_headers_and_decodes_gbk() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;
        use std::thread;
        use std::time::Instant;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel::<Vec<String>>();

        let handle = thread::spawn(move || {
            let (gbk, _, _) = encoding_rs::GBK.encode("<html><body>中文测试 正文</body></html>");
            let body = gbk.into_owned();
            let mut requests: Vec<String> = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(10);
            for i in 0..2 {
                let mut stream = loop {
                    match listener.accept() {
                        Ok((s, _)) => break s,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            if Instant::now() >= deadline {
                                tx.send(requests).ok();
                                return;
                            }
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => {
                            tx.send(requests).ok();
                            return;
                        }
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 1024];
                loop {
                    match stream.read(&mut tmp) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&tmp[..n]);
                            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                requests.push(String::from_utf8_lossy(&buf).to_string());
                if i == 0 {
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{addr}/gbk\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=gbk\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                }
                let _ = stream.flush();
            }
            tx.send(requests).ok();
        });

        let mut headers = BTreeMap::new();
        headers.insert("User-Agent".to_string(), "TestUA/9.9".to_string());
        headers.insert("X-Token".to_string(), "xyz".to_string());
        let source = BookSource {
            base_url: format!("http://{addr}"),
            charset: "auto".to_string(),
            headers,
            ..BookSource::default()
        };
        let page = fetch_url(&source, "/start?q=1", Duration::from_secs(5)).unwrap();
        let requests = rx.recv_timeout(Duration::from_secs(8)).unwrap();
        handle.join().unwrap();

        assert_eq!(requests.len(), 2, "应发生一次 302 重定向: {requests:#?}");
        assert!(requests[0].starts_with("GET /start?q=1 HTTP/1.1"), "{}", requests[0]);
        let req_lower = requests[0].to_ascii_lowercase();
        assert!(req_lower.contains("user-agent: testua/9.9"), "{}", requests[0]);
        assert!(req_lower.contains("x-token: xyz"), "{}", requests[0]);
        assert!(requests[1].starts_with("GET /gbk HTTP/1.1"), "{}", requests[1]);

        assert_eq!(page.url, format!("http://{addr}/start?q=1"));
        assert_eq!(page.final_url, format!("http://{addr}/gbk"));
        assert_eq!(page.status, 200);
        assert!(page.html.contains("中文测试 正文"), "html={}", page.html);
        assert!(page.charset.eq_ignore_ascii_case("gbk"), "charset={}", page.charset);
    }

    #[test]
    fn fetch_rejects_empty_and_non_http_urls_before_network() {
        let source = BookSource {
            base_url: "https://example.com".into(),
            ..BookSource::default()
        };
        let err = fetch_url(&source, "", DEFAULT_TIMEOUT).unwrap_err();
        assert!(matches!(err, ScrapeError::Url(_)));

        let err = fetch_url(&source, "ftp://example.com/a", DEFAULT_TIMEOUT).unwrap_err();
        assert!(matches!(err, ScrapeError::Url(_)));
    }
}

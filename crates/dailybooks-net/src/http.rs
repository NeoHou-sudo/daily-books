//! 公共 HTTP 辅助（统一 UA、超时、编码处理）。
use std::time::Duration;

pub const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";

/// 构造 blocking 客户端。
pub fn client(timeout_secs: f64) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs_f64(timeout_secs.max(1.0)))
        .user_agent(UA)
        .build()
        .map_err(|e| e.to_string())
}

/// GET 文本（自动按响应头/正文探测字符集解码）。
pub fn get_text(url: &str, timeout_secs: f64) -> Result<String, String> {
    let client = client(timeout_secs)?;
    let resp = client.get(url).send().map_err(|e| e.to_string())?;
    let status = resp.status();
    let bytes = resp.bytes().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("HTTP {}：{url}", status.as_u16()));
    }
    Ok(decode_bytes(&bytes, None))
}

/// GET JSON。
pub fn get_json(url: &str, timeout_secs: f64) -> Result<serde_json::Value, String> {
    let client = client(timeout_secs)?;
    let resp = client.get(url).send().map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    resp.json::<serde_json::Value>().map_err(|e| e.to_string())
}

/// 按 charset 解码；未知时用 chardetng 探测。
pub fn decode_bytes(bytes: &[u8], charset: Option<&str>) -> String {
    if let Some(cs) = charset {
        if let Some(enc) = encoding_rs::Encoding::for_label(cs.trim().as_bytes()) {
            let (text, _, _) = enc.decode(bytes);
            return text.into_owned();
        }
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    let enc = detector.guess(None, true);
    let (text, _, _) = enc.decode(bytes);
    text.into_owned()
}

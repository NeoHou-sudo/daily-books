//! 字符集探测与解码。
//!
//! 优先级（先命中先用）：
//! 1. 书源 `charset` 字段（显式声明，忽略空串、`auto`、`detect`）；
//! 2. HTTP 响应头 `Content-Type: ...; charset=xxx`；
//! 3. 字节 BOM（UTF-8 / UTF-16LE / UTF-16BE）；
//! 4. HTML `<meta charset>` / `<meta http-equiv="Content-Type">`（前 4096 字节）；
//! 5. `chardetng` 统计探测；
//! 6. 兜底 UTF-8。

use encoding_rs::{Encoding, UTF_8};
use regex::Regex;
use std::sync::LazyLock;

static META_CHARSET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<meta[^>]+charset\s*=\s*["']?\s*([a-zA-Z0-9._:-]+)"#)
        .expect("meta charset regex 编译失败")
});

/// 从 `Content-Type` 响应头里提取 `charset=` 的值。
pub fn charset_from_content_type(content_type: &str) -> Option<String> {
    let lower = content_type.to_ascii_lowercase();
    let pos = lower.find("charset")?;
    let after = &content_type[pos + "charset".len()..];
    let after = after.trim_start();
    let after = after.strip_prefix('=')?.trim_start();
    let value = if let Some(rest) = after.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else if let Some(rest) = after.strip_prefix('\'') {
        rest.split('\'').next().unwrap_or("")
    } else {
        after
            .split(|c: char| c == ';' || c.is_whitespace())
            .next()
            .unwrap_or("")
    };
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// 从 HTML 头部（前 4096 字节）的 `<meta>` 标签里嗅探 charset。
pub fn sniff_meta_charset(bytes: &[u8]) -> Option<String> {
    let head = &bytes[..bytes.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    META_CHARSET_RE
        .captures(&text)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 把字符集标签解析成 `encoding_rs::Encoding`，无法识别返回 `None`。
pub fn lookup_encoding(label: &str) -> Option<&'static Encoding> {
    let label = label.trim();
    if label.is_empty() || label.eq_ignore_ascii_case("auto") || label.eq_ignore_ascii_case("detect")
    {
        return None;
    }
    Encoding::for_label(label.as_bytes())
}

fn decode_with(encoding: &'static Encoding, bytes: &[u8]) -> String {
    let (cow, _, _) = encoding.decode(bytes);
    let mut s = cow.into_owned();
    if let Some(stripped) = s.strip_prefix('\u{feff}') {
        s = stripped.to_string();
    }
    s
}

/// 按优先级解码 HTTP 响应字节，返回 `(文本, 实际编码名)`。
///
/// `declared` 是书源 `charset` 字段；`content_type` 是响应头原值（可含多个参数）。
pub fn decode_html(bytes: &[u8], declared: Option<&str>, content_type: Option<&str>) -> (String, String) {
    if bytes.is_empty() {
        return (String::new(), "UTF-8".to_string());
    }

    // 1. 书源 charset 字段
    if let Some(label) = declared {
        if let Some(enc) = lookup_encoding(label) {
            return (decode_with(enc, bytes), enc.name().to_string());
        }
    }

    // 2. 响应头 charset
    if let Some(ct) = content_type {
        if let Some(label) = charset_from_content_type(ct) {
            if let Some(enc) = lookup_encoding(&label) {
                return (decode_with(enc, bytes), enc.name().to_string());
            }
        }
    }

    // 3. BOM
    if let Some((enc, bom_len)) = Encoding::for_bom(bytes) {
        return (
            decode_with(enc, &bytes[bom_len..]),
            enc.name().to_string(),
        );
    }

    // 4. HTML meta
    if let Some(label) = sniff_meta_charset(bytes) {
        if let Some(enc) = lookup_encoding(&label) {
            return (decode_with(enc, bytes), enc.name().to_string());
        }
    }

    // 5. 统计探测
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    let guessed = detector.guess(None, true);
    // 纯 ASCII 时 chardetng 可能给出 windows-1252，解码结果与 UTF-8 等价。
    if guessed != UTF_8 || std::str::from_utf8(bytes).is_ok() {
        let text = decode_with(guessed, bytes);
        return (text, guessed.name().to_string());
    }

    // 6. 兜底
    (decode_with(UTF_8, bytes), UTF_8.name().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CN: &str = "第一章 风起云涌 这是一个用于编码探测测试的中文长段落，书籍名称：斗破苍穹。";
    const CN_LONG: &str = "第一章 风起云涌 这是一个用于编码探测测试的中文长段落，书籍名称：斗破苍穹。\
        少年站在山巅，望着远处的云海翻腾，心中满是期待与忐忑。他知道，从今天开始，\
        自己将要踏上一条完全不同的道路。师父说，修行之路漫长而艰苦，唯有坚持不懈，\
        方能有所成就。他深吸一口气，握紧手中的长剑，迈出了第一步。";

    #[test]
    fn decode_declared_gbk() {
        let (bytes, _, _) = encoding_rs::GBK.encode(CN);
        let (text, enc) = decode_html(&bytes, Some("gbk"), None);
        assert_eq!(text, CN);
        assert_eq!(enc.to_ascii_lowercase(), "gbk");
    }

    #[test]
    fn decode_gb2312_alias() {
        let (bytes, _, _) = encoding_rs::GBK.encode(CN);
        let (text, enc) = decode_html(&bytes, Some("gb2312"), None);
        assert_eq!(text, CN);
        assert!(enc.eq_ignore_ascii_case("gbk"));
    }

    #[test]
    fn decode_from_content_type_header() {
        let (bytes, _, _) = encoding_rs::GBK.encode(CN);
        let (text, enc) = decode_html(
            &bytes,
            None,
            Some("text/html; charset=\"gb2312\"; boundary=x"),
        );
        assert_eq!(text, CN);
        assert!(enc.eq_ignore_ascii_case("gbk"));
    }

    #[test]
    fn decode_from_meta_charset() {
        let mut bytes = b"<html><head><meta charset=\"gbk\"><title>t</title></head><body>".to_vec();
        let (gbk, _, _) = encoding_rs::GBK.encode(CN);
        bytes.extend_from_slice(&gbk);
        bytes.extend_from_slice(b"</body></html>");
        let (text, enc) = decode_html(&bytes, None, Some("text/html"));
        assert!(text.contains(CN));
        assert!(enc.eq_ignore_ascii_case("gbk"));
    }

    #[test]
    fn decode_from_meta_http_equiv() {
        let mut bytes = b"<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=GBK\"></head><body>".to_vec();
        let (gbk, _, _) = encoding_rs::GBK.encode(CN);
        bytes.extend_from_slice(&gbk);
        let (text, enc) = decode_html(&bytes, None, None);
        assert!(text.contains(CN));
        assert!(enc.eq_ignore_ascii_case("gbk"));
    }

    #[test]
    fn decode_by_detection_without_hints() {
        let (bytes, _, _) = encoding_rs::GBK.encode(CN_LONG);
        let (text, enc) = decode_html(&bytes, None, None);
        assert_eq!(text, CN_LONG, "探测编码={enc}");
    }

    #[test]
    fn decode_utf8_bom_and_utf16le_bom() {
        let mut bom8 = vec![0xEF, 0xBB, 0xBF];
        bom8.extend_from_slice(CN.as_bytes());
        let (text, enc) = decode_html(&bom8, None, None);
        assert_eq!(text, CN);
        assert!(enc.eq_ignore_ascii_case("utf-8"));

        let mut bom16 = vec![0xFF, 0xFE];
        for unit in CN.encode_utf16() {
            bom16.extend_from_slice(&unit.to_le_bytes());
        }
        let (text, enc) = decode_html(&bom16, None, None);
        assert_eq!(text, CN);
        assert!(enc.eq_ignore_ascii_case("utf-16le"));
    }

    #[test]
    fn declared_has_priority_over_header_and_meta() {
        // 字节是 UTF-8，头部却声称 GBK：显式声明优先
        let html = format!("<meta charset=\"gbk\">{CN}");
        let (text, enc) = decode_html(html.as_bytes(), Some("utf-8"), Some("text/html; charset=gbk"));
        assert_eq!(text, html);
        assert!(enc.eq_ignore_ascii_case("utf-8"));
    }

    #[test]
    fn unknown_declared_falls_through() {
        let (bytes, _, _) = encoding_rs::GBK.encode(CN);
        let (text, enc) = decode_html(&bytes, Some("not-a-real-charset"), Some("text/html; charset=gbk"));
        assert_eq!(text, CN);
        assert!(enc.eq_ignore_ascii_case("gbk"));
    }

    #[test]
    fn content_type_parser_edge_cases() {
        assert_eq!(
            charset_from_content_type("text/html; charset=UTF-8"),
            Some("UTF-8".into())
        );
        assert_eq!(
            charset_from_content_type("text/html;charset=gbk;foo=bar"),
            Some("gbk".into())
        );
        assert_eq!(charset_from_content_type("text/html"), None);
        assert_eq!(charset_from_content_type("text/html; charset="), None);
    }
}

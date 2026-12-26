//! 起点 / QQ 阅读评分抓取（对齐 Python `backend/app/services/ratings.py` 的远程部分）。
//!
//! 只负责“发请求 + 解析网页”，缓存与合并由 `dailybooks-core::ratings` 负责。
//! 任何网络或解析失败都返回 `None`，绝不 panic，也不拖慢书单生成。

use dailybooks_core::model::RatingItem;
use regex::{Regex, RegexBuilder};
use std::sync::LazyLock;

/// 默认单次 HTTP 超时（秒），与 Python `HTTP_TIMEOUT` 一致。
pub const HTTP_TIMEOUT: f64 = 8.0;

const ACCEPT_LANGUAGE: &str = "zh-CN";

static QIDIAN_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        Regex::new(r"评分[^0-9]{0,10}([0-9]+(?:\.[0-9]+)?)").unwrap(),
        RegexBuilder::new(r"score[^0-9]{0,10}([0-9]+(?:\.[0-9]+)?)")
            .case_insensitive(true)
            .build()
            .unwrap(),
    ]
});

static QQ_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        Regex::new(r"评分[^0-9]{0,10}([0-9]+(?:\.[0-9]+)?)").unwrap(),
        RegexBuilder::new(r"([0-9]+(?:\.[0-9]+)?)\s*分")
            .case_insensitive(true)
            .build()
            .unwrap(),
    ]
});

/// 来源展示名（与 Python `SOURCE_LABEL` 一致）。
pub fn source_label(source: &str) -> &'static str {
    match source {
        "qidian" => "起点",
        "qq" => "QQ阅读",
        _ => "QQ阅读",
    }
}

/// 起点 / QQ 阅读搜索地址（与 Python `_search_url` 一致，标题按 UTF-8 完整编码）。
pub fn search_url(source: &str, title: &str) -> String {
    let q = urlencoding::encode(title);
    if source == "qidian" {
        format!("https://www.qidian.com/so/{q}.html")
    } else {
        format!("https://book.qq.com/search?keyword={q}")
    }
}

/// 从搜索结果 HTML 里解析原始评分（0 < value <= 10），匹配不到返回 `None`。
///
/// 与 Python 一样：按模式顺序匹配，命中越界/不可解析的值时继续尝试下一个模式。
pub fn parse_rating(source: &str, html: &str) -> Option<f64> {
    let patterns = if source == "qidian" {
        &*QIDIAN_PATTERNS
    } else {
        &*QQ_PATTERNS
    };
    for pattern in patterns {
        let Some(caps) = pattern.captures(html) else {
            continue;
        };
        let Some(matched) = caps.get(1) else {
            continue;
        };
        let Ok(value) = matched.as_str().parse::<f64>() else {
            continue;
        };
        if value > 0.0 && value <= 10.0 {
            return Some(value);
        }
    }
    None
}

fn round1(value: f64) -> f64 {
    format!("{value:.1}").parse().unwrap_or(value)
}

/// 把解析到的原始分构造成 `RatingItem`（source/label/score/scale/raw/url 对齐 Python）。
pub fn build_rating(source: &str, raw: f64, url: String) -> RatingItem {
    RatingItem {
        source: source.to_string(),
        label: source_label(source).to_string(),
        score: dailybooks_core::ratings::normalise(raw, 10.0),
        scale: 10.0,
        raw: round1(raw),
        votes: 0,
        url,
    }
}

fn http_timeout(timeout_secs: f64) -> f64 {
    if timeout_secs.is_finite() && timeout_secs > 0.0 {
        timeout_secs
    } else {
        HTTP_TIMEOUT
    }
}

fn charset_from_content_type(value: &str) -> Option<String> {
    value.split(';').find_map(|part| {
        let (key, val) = part.split_once('=')?;
        if key.trim().eq_ignore_ascii_case("charset") {
            let cleaned = val.trim().trim_matches('"').trim_matches('\'');
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned.to_string())
            }
        } else {
            None
        }
    })
}

/// 抓取起点/QQ 阅读的评分；HTTP 错误、超时、解析失败一律返回 `None`。
pub fn fetch_remote(source: &str, title: &str, timeout_secs: f64) -> Option<RatingItem> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let url = search_url(source, title);
    let client = crate::http::client(http_timeout(timeout_secs)).ok()?;
    let resp = client
        .get(&url)
        .header(reqwest::header::ACCEPT_LANGUAGE, ACCEPT_LANGUAGE)
        .send()
        .ok()?;
    let status = resp.status();
    if status.as_u16() >= 400 {
        return None;
    }
    let charset = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(charset_from_content_type);
    let bytes = resp.bytes().ok()?;
    let html = crate::http::decode_bytes(&bytes, charset.as_deref());
    let raw = parse_rating(source, &html)?;
    Some(build_rating(source, raw, url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_url_encodes_title_like_python_quote() {
        assert_eq!(
            search_url("qidian", "三体"),
            "https://www.qidian.com/so/%E4%B8%89%E4%BD%93.html"
        );
        assert_eq!(
            search_url("qq", "三体"),
            "https://book.qq.com/search?keyword=%E4%B8%89%E4%BD%93"
        );
        assert_eq!(
            search_url("qq", "The Three-Body Problem"),
            "https://book.qq.com/search?keyword=The%20Three-Body%20Problem"
        );
        // 未知来源按 Python else 分支走 QQ 阅读。
        assert!(search_url("other", "书").starts_with("https://book.qq.com/search?keyword="));
    }

    #[test]
    fn parse_rating_qidian_patterns() {
        assert_eq!(parse_rating("qidian", "<div>评分 8.7</div>"), Some(8.7));
        assert_eq!(parse_rating("qidian", "<span>评分：9.2 分</span>"), Some(9.2));
        assert_eq!(parse_rating("qidian", "<span>SCORE: 7.4</span>"), Some(7.4));
        assert_eq!(parse_rating("qidian", "评分 <b>9</b> 分"), Some(9.0));
        assert_eq!(parse_rating("qidian", "<div>没有评分</div>"), None);
        assert_eq!(parse_rating("qidian", "评分 0"), None);
        assert_eq!(parse_rating("qidian", "评分 10"), Some(10.0));
        assert_eq!(parse_rating("qidian", "评分 10.1"), None);
        assert_eq!(parse_rating("qidian", "评分 0.0"), None);
    }

    #[test]
    fn parse_rating_qq_patterns() {
        assert_eq!(parse_rating("qq", "评分 8.5"), Some(8.5));
        assert_eq!(parse_rating("qq", "<em>9.4 分</em>"), Some(9.4));
        assert_eq!(parse_rating("qq", "读者评分：7.2分"), Some(7.2));
        assert_eq!(parse_rating("qq", "评分 0.0 分"), None);
        assert_eq!(parse_rating("qq", "评分 11.5 分"), None);
        assert_eq!(parse_rating("qq", "暂无评分"), None);
        // 未标注来源时与 Python 相同走 QQ 模式。
        assert_eq!(parse_rating("unknown", "8.8 分"), Some(8.8));
    }

    #[test]
    fn parse_rating_continues_after_out_of_range_match() {
        // 第一个模式命中 12.0（越界），继续尝试下一个模式拿到 8.2。
        let html = "评分 12.0 <span>SCORE 8.2</span>";
        assert_eq!(parse_rating("qidian", html), Some(8.2));
        // 第一个模式命中合法值后立即返回。
        let html2 = "评分 9.1 SCORE 8.2";
        assert_eq!(parse_rating("qidian", html2), Some(9.1));
        // QQ 第二个模式直接搜第一个「数字+分」，命中合法值。
        let html3 = "评分 12.0 点赞 9.3 分";
        assert_eq!(parse_rating("qq", html3), Some(9.3));
    }

    #[test]
    fn build_rating_normalises_and_rounds() {
        let item = build_rating("qidian", 8.76, "https://example.com/s".into());
        assert_eq!(item.source, "qidian");
        assert_eq!(item.label, "起点");
        assert_eq!(item.scale, 10.0);
        assert_eq!(item.score, 8.76);
        assert_eq!(item.raw, 8.8);
        assert_eq!(item.votes, 0);
        assert_eq!(item.url, "https://example.com/s");

        let qq = build_rating("qq", 9.0, "u".into());
        assert_eq!(qq.label, "QQ阅读");
        assert_eq!(qq.score, 9.0);
        assert_eq!(qq.raw, 9.0);
    }

    #[test]
    fn charset_extraction_from_content_type() {
        assert_eq!(
            charset_from_content_type("text/html; charset=GBK"),
            Some("GBK".to_string())
        );
        assert_eq!(
            charset_from_content_type("text/html; Charset=\"utf-8\""),
            Some("utf-8".to_string())
        );
        assert_eq!(charset_from_content_type("text/html"), None);
    }

    #[test]
    fn fetch_remote_empty_title_is_none_without_network() {
        assert!(fetch_remote("qidian", "   ", 1.0).is_none());
        assert!(fetch_remote("qq", "", 1.0).is_none());
    }
}

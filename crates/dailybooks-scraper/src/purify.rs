//! 正文净化：`replace_regex` 替换链 + 去脚本/样式、`<br>` 转换行、剥标签、保留段落。
//!
//! 净化输出是纯文本：每段一行，行内连续空白压成一个空格，空行丢弃，段落之间用 `\n` 连接。

use crate::engine::{clean_text, decode_entities};
use crate::error::ScrapeError;
use regex::Regex;
use std::sync::LazyLock;

static COMMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->").expect("注释正则编译失败"));

static SCRIPT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<script\b[^>]*>.*?</script\s*>|<script\b[^>]*/\s*>")
        .expect("script 正则编译失败")
});

static STYLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<style\b[^>]*>.*?</style\s*>|<style\b[^>]*/\s*>")
        .expect("style 正则编译失败")
});

static BR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<\s*br\b[^>]*>").expect("br 正则编译失败"));

static BLOCK_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)</?\s*(?:p|div|li|h[1-6]|tr|section|article|blockquote|pre|ul|ol|table|dl|dt|dd)\b[^>]*>",
    )
    .expect("块级标签正则编译失败")
});

static CELL_END_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)</\s*(?:td|th)\s*>").expect("单元格正则编译失败"));

static TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)</?[A-Za-z][^>]*>|<![^>]*>|<\?[^>]*\?>"#).expect("标签正则编译失败")
});

/// 依次应用 `content.replace_regex`。
///
/// 每一项可以是：
/// - `模式`：删除所有匹配项（替换为空串）；
/// - `模式##替换`：替换所有匹配项，`$1` 回填捕获组。
pub fn apply_replace_regex(text: &str, patterns: &[String]) -> Result<String, ScrapeError> {
    let mut current = text.to_string();
    for spec in patterns {
        let (pattern, replacement) = match spec.split_once("##") {
            Some((pat, rep)) => (pat.trim(), rep),
            None => (spec.trim(), ""),
        };
        if pattern.is_empty() {
            return Err(ScrapeError::Regex("正文替换正则模式不能为空".to_string()));
        }
        let re = Regex::new(pattern)
            .map_err(|e| ScrapeError::Regex(format!("正文替换正则无效 `{pattern}`: {e}")))?;
        current = re.replace_all(&current, replacement).into_owned();
    }
    Ok(current)
}

/// 把正文 HTML 净化为纯文本。
///
/// 步骤：去注释 → 去 `<script>` / `<style>` → `<br>` 与块级标签换成段落分隔符 →
/// 剥掉所有标签 → 解码 HTML 实体 → 按段落压缩空白（源 HTML 的普通换行按空格处理）、
/// 丢弃空段、以 `\n` 连接。
pub fn purify_html(html: &str) -> String {
    // 用控制字符作段落分隔哨兵，避免源 HTML 的普通换行被误当成段落
    const BREAK: char = '\u{0001}';
    let mut s = html.replace(BREAK, " ");
    s = COMMENT_RE.replace_all(&s, "").into_owned();
    s = SCRIPT_RE.replace_all(&s, "").into_owned();
    s = STYLE_RE.replace_all(&s, "").into_owned();
    s = BR_RE.replace_all(&s, "\u{0001}").into_owned();
    s = BLOCK_TAG_RE.replace_all(&s, "\u{0001}").into_owned();
    s = CELL_END_RE.replace_all(&s, " ").into_owned();
    s = TAG_RE.replace_all(&s, "").into_owned();
    s = decode_entities(&s);

    let mut lines: Vec<String> = Vec::new();
    for para in s.split(BREAK) {
        let cleaned = clean_text(para);
        if !cleaned.is_empty() {
            lines.push(cleaned);
        }
    }
    lines.join("\n")
}

/// 完整正文后处理：先替换正则，再按需净化。
pub fn process_content(raw: &str, replace_regex: &[String], purify: bool) -> Result<String, ScrapeError> {
    let replaced = apply_replace_regex(raw, replace_regex)?;
    if purify {
        Ok(purify_html(&replaced))
    } else {
        Ok(replaced.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn purify_strips_script_style_and_preserves_paragraphs() {
        let html = r#"<style>.ad{display:none}</style><!-- 隐藏注释 -->
<div>第一段<script>alert("x")</script></div>
<p>第二段<br/>换行<br />再来一行</p>
<p>第三&nbsp;段 &amp; &lt;tag&gt; &#20013;&#x6587;</p>"#;
        assert_eq!(
            purify_html(html),
            "第一段\n第二段\n换行\n再来一行\n第三 段 & <tag> 中文"
        );
    }

    #[test]
    fn purify_handles_tables_and_inline_tags() {
        let html = "<table><tr><td>甲</td><td>乙</td></tr><tr><td><b>丙</b></td><td>丁</td></tr></table>";
        assert_eq!(purify_html(html), "甲 乙\n丙 丁");
    }

    #[test]
    fn purify_collapses_unicode_whitespace_and_blank_lines() {
        let html = "<p>  A\u{3000}\u{3000}B  </p><p></p><p>   </p><p>C\nD</p>";
        assert_eq!(purify_html(html), "A B\nC D");
    }

    #[test]
    fn purify_does_not_eat_math_less_than() {
        assert_eq!(purify_html("<p>1 &lt; 2 且 3 &gt; 2</p>"), "1 < 2 且 3 > 2");
        assert_eq!(purify_html("<p>a < b 且 c > d</p>"), "a < b 且 c > d");
    }

    #[test]
    fn replace_regex_delete_and_backfill() {
        let out = apply_replace_regex(
            "正文广告请收藏后续 第12章",
            &["广告.*?请收藏".to_string(), "第(\\d+)章##第$1章!".to_string()],
        )
        .unwrap();
        assert_eq!(out, "正文后续 第12章!");

        let out = apply_replace_regex("A<br>B<br/>C", &["<br\\s*/?>##\n".to_string()]).unwrap();
        assert_eq!(out, "A\nB\nC");
    }

    #[test]
    fn replace_regex_runs_in_order() {
        let out = apply_replace_regex("foo bar", &["foo##baz".into(), "baz##qux".into()]).unwrap();
        assert_eq!(out, "qux bar");
        // 前一条产生的新内容会被后一条继续处理
        let out = apply_replace_regex("123", &[r"\d##A".into(), "A".into()]).unwrap();
        assert_eq!(out, "");
    }

    #[test]
    fn replace_regex_invalid_pattern_errors() {
        let err = apply_replace_regex("x", &["([a-z".to_string()]).unwrap_err();
        assert!(matches!(err, ScrapeError::Regex(_)));
    }

    #[test]
    fn process_content_replaces_then_purifies() {
        let raw = r#"<div>广告请收藏</div><p>正文<br>第二行</p><script>bad()</script>"#;
        let out = process_content(raw, &["广告.*?收藏".to_string()], true).unwrap();
        assert_eq!(out, "正文\n第二行");
        // purify=false 时保留原始 HTML（只做替换和 trim）
        let out = process_content(raw, &[], false).unwrap();
        assert!(out.contains("<p>正文<br>第二行</p>"));
        assert!(out.contains("<script>"));
    }
}

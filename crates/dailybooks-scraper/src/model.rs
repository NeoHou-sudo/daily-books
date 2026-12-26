//! 书源数据模型。
//!
//! 与 `docs/DESIGN.md` §5.1 的 JSON 结构保持一致：
//! - 所有模型都**不**使用 `deny_unknown_fields`，允许第三方书源携带扩展字段；
//! - 字段全部是 `snake_case`，`group` 因是 Rust 关键字，结构体里叫 `group_name`，
//!   序列化时输出 `group`，反序列化同时接受 `group` 与 `group_name`；
//! - 缺省值：`enabled = true`、`charset = "auto"`（按响应头/meta/探测解码）、`group = "默认"`、
//!   `search.method = "GET"`、`content.purify = true`。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const DEFAULT_GROUP: &str = "默认";
pub const DEFAULT_CHARSET: &str = "auto";
pub const DEFAULT_METHOD: &str = "GET";

pub fn default_group() -> String {
    DEFAULT_GROUP.to_string()
}

pub fn default_charset() -> String {
    DEFAULT_CHARSET.to_string()
}

pub fn default_method() -> String {
    DEFAULT_METHOD.to_string()
}

pub fn default_true() -> bool {
    true
}

/// 一个完整书源。`script` 为可选扩展，协议见 `crate::js` 与 crate 的 README。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BookSource {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// JSON 字段名是 `group`（`serialize` 时输出 `group`），避免与 Rust 关键字冲突。
    #[serde(rename = "group", alias = "group_name", default = "default_group")]
    pub group_name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub base_url: String,
    #[serde(default = "default_charset")]
    pub charset: String,
    /// 额外请求头（如 User-Agent、Referer、Cookie）。用 BTreeMap 保证稳定顺序。
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub search: Option<SearchRule>,
    #[serde(default)]
    pub book: Option<BookRule>,
    #[serde(default)]
    pub toc: Option<TocRule>,
    #[serde(default)]
    pub content: Option<ContentRule>,
    /// 可选的 JS 预/后处理脚本对象；默认 feature 关闭时被忽略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Value>,
}

impl Default for BookSource {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            group_name: default_group(),
            enabled: true,
            base_url: String::new(),
            charset: default_charset(),
            headers: BTreeMap::new(),
            search: None,
            book: None,
            toc: None,
            content: None,
            script: None,
        }
    }
}

/// 搜索页规则。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchRule {
    /// 搜索地址模板，如 `{{base}}/search?q={{key}}&page={{page}}`。
    #[serde(default)]
    pub url: String,
    /// 目前仅支持 GET（保留字段以兼容阅读/书源写法）。
    #[serde(default = "default_method")]
    pub method: String,
    /// 列表规则，选中每个搜索结果节点。
    #[serde(default)]
    pub list: String,
    /// 以下字段规则均在列表节点上下文里求值。
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub cover: String,
    #[serde(default)]
    pub intro: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub last_chapter: String,
    #[serde(default)]
    pub book_url: String,
}

impl Default for SearchRule {
    fn default() -> Self {
        Self {
            url: String::new(),
            method: default_method(),
            list: String::new(),
            name: String::new(),
            author: String::new(),
            cover: String::new(),
            intro: String::new(),
            kind: String::new(),
            last_chapter: String::new(),
            book_url: String::new(),
        }
    }
}

/// 详情页规则。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct BookRule {
    /// 可选扩展：详情页地址模板；留空表示直接抓取 `book_url`。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub cover: String,
    #[serde(default)]
    pub intro: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub last_chapter: String,
}

/// 目录页规则。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct TocRule {
    /// 目录页地址模板；留空表示目录就在 `book_url` 页面上。
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub list: String,
    /// 留空时按 `@text` 处理。
    #[serde(default, alias = "name")]
    pub chapter_name: String,
    /// 留空时按 `@href` 处理。
    #[serde(default, alias = "url_rule")]
    pub chapter_url: String,
    /// 非空结果视为卷名行（`is_volume = true`）。
    #[serde(default)]
    pub is_volume: String,
}

/// 正文页规则。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContentRule {
    /// 正文页地址模板；留空表示直接抓取 `chapter_url`。
    #[serde(default)]
    pub url: String,
    /// 正文内容规则；`@html` 可拿到带标签的 HTML 供净化。
    #[serde(default)]
    pub content: String,
    /// 可选扩展：正文页标题规则；留空时回落到页面 `<title>`。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// 下一页（同章分页）链接规则；结果会相对当前页地址解析。
    #[serde(default)]
    pub next_url: String,
    /// 依次执行的替换规则：`模式`（删掉匹配）或 `模式##替换`（`$1` 回填）。
    #[serde(default)]
    pub replace_regex: Vec<String>,
    /// 是否净化：去 script/style、`<br>` 转换行、剥标签并保留段落。
    #[serde(default = "default_true")]
    pub purify: bool,
}

impl Default for ContentRule {
    fn default() -> Self {
        Self {
            url: String::new(),
            content: String::new(),
            title: String::new(),
            next_url: String::new(),
            replace_regex: Vec::new(),
            purify: true,
        }
    }
}

/// 搜索结果（字段与 `docs/API_V3.md` 的 `SearchResult` 对齐）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct SearchResult {
    pub title: String,
    pub author: String,
    pub cover: String,
    pub intro: String,
    pub kind: String,
    pub last_chapter: String,
    pub book_url: String,
    pub source_id: String,
}

/// 书籍详情。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct BookInfo {
    #[serde(alias = "name")]
    pub title: String,
    pub author: String,
    pub cover: String,
    pub intro: String,
    pub kind: String,
    pub last_chapter: String,
    pub book_url: String,
}

/// 目录条目（字段与 `docs/API_V3.md` 的 `Chapter` 对齐；`index` 从 0 开始）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct Chapter {
    pub index: usize,
    pub title: String,
    pub url: String,
    pub is_volume: bool,
}

/// 正文抓取结果。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct ContentResult {
    pub title: String,
    pub content: String,
    /// 若还有下一页（达到 8 页上限时），返回该下一页绝对地址；否则为空。
    pub next_url: String,
}

/// 一次 HTTP 抓取并解码后的页面。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct FetchedPage {
    /// 实际请求的绝对地址。
    pub url: String,
    /// 跟随重定向后的最终地址。
    pub final_url: String,
    pub status: u16,
    /// 已按编码解码的页面文本。
    pub html: String,
    /// 实际采用的编码名（如 `UTF-8`、`GBK`）。
    pub charset: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_source_defaults_and_group_serde() {
        let src: BookSource = serde_json::from_str(
            r##"{
                "id": "s1",
                "name": "示例",
                "base_url": "https://example.com",
                "unknown_extension": {"a": 1},
                "headers": {"User-Agent": "UA"},
                "search": {"url": "{{base}}/s?q={{key}}", "list": "li", "name": "a@text", "book_url": "a@href"},
                "toc": {"list": "a", "chapter_name": "@text", "chapter_url": "@href"},
                "content": {"content": "#content@html"}
            }"##,
        )
        .unwrap();
        assert_eq!(src.group_name, "默认");
        assert!(src.enabled);
        assert_eq!(src.charset, "auto");
        assert_eq!(src.search.as_ref().unwrap().method, "GET");
        assert!(src.content.as_ref().unwrap().purify);
        assert_eq!(src.headers.get("User-Agent").unwrap(), "UA");

        // 序列化时 group 字段名必须是 "group"
        let v = serde_json::to_value(&src).unwrap();
        assert_eq!(v["group"], "默认");
        assert_eq!(v["enabled"], true);
        assert!(v.get("group_name").is_none());

        // 反向兼容 group_name 与显式关闭
        let src2: BookSource = serde_json::from_str(
            r#"{"id":"s2","name":"x","group_name":"分组","enabled":false,"base_url":"https://e.com"}"#,
        )
        .unwrap();
        assert_eq!(src2.group_name, "分组");
        assert!(!src2.enabled);
    }

    #[test]
    fn default_constructors_are_runtime_consistent() {
        let d = BookSource::default();
        assert!(d.enabled);
        assert_eq!(d.charset, "auto");
        assert_eq!(d.group_name, "默认");
        assert_eq!(SearchRule::default().method, "GET");
        assert!(ContentRule::default().purify);
    }
}

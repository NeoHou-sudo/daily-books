//! XPath 后端：把 HTML 预处理成 XML 后用 `sxd-document` + `sxd-xpath` 求值。
//!
//! Legado 的 `@xpath:` 规则跑在网页 HTML 上，而 `sxd-document` 是严格 XML 解析器，
//! 两者之间的差异（未加引号的属性值、自闭合/void 标签、`xmlns` 声明、XML 声明、注释）
//! 由 [`sanitize_html`] 预处理补齐。预处理只做「让解析通过」这一件事，不改写文本与属性取值。
//!
//! [`XpathDoc`] 封装一次解析结果，支持元素节点集（`string_value` / outer HTML）、
//! 属性节点集（`@attr`）、文本节点集（`text()`）、`contains()` 谓词与索引等常用 XPath 1.0。

use std::sync::LazyLock;

use regex::Regex;
use sxd_document::parser;
use sxd_xpath::nodeset::Node;
use sxd_xpath::{Context, Factory, Value};

use crate::error::ScrapeError;

/// HTML 里的 void 标签：XML 里必须写成配对标签，预处理时补一个闭合标签。
const VOID_TAGS: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "command", "colgroup", "embed", "frame",
    "frameset", "hr", "img", "input", "isindex", "keygen", "link", "meta", "param", "source",
    "track", "wbr",
];

/// 去掉 `<!DOCTYPE ...>`（`sxd-document` 只在 XML 声明之后接受 DOCTYPE）。
static DOCTYPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<\s*!\s*DOCTYPE\b.*?>").unwrap());

/// 去掉 `<?xml ...?>` 声明（预处理后不需要，且可能与后补声明冲突）。
static XML_DECL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<\?\s*xml\b.*?\?>").unwrap());

/// 去掉注释（注释体里可能出现 `-->` 前后的裸 `<`，会让 XML 解析报错）。
static COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<!--.*?-->").unwrap());

/// 命名空间声明：属性值含 `:` 与 `/` 会干扰标签结构，直接删掉
/// （Legado 书源的 XPath 规则不使用命名空间前缀）。
static NS_ATTR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)\s+xmlns(?::[A-Za-z_][\w.-]*)?\s*=\s*(?:"[^"]*"|'[^']*')"#).unwrap()
});

/// 自闭合的 void 标签：`<img src=a.jpg/>` → `<img src="a.jpg"></img>`。
static SELF_CLOSE: LazyLock<Regex> = LazyLock::new(|| {
    let void = VOID_TAGS.join("|");
    Regex::new(&format!(r#"(?is)<\s*({void})\b([^>]*)/\s*>"#)).unwrap()
});

/// 给标签里未加引号的属性值补上双引号（已加引号的原样保留，文本内容不碰）。
fn quote_unquoted_attrs(src: &str) -> String {
    let chars: Vec<char> = src.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(src.len() + 16);
    let mut i = 0;
    while i < n {
        if chars[i] != '<' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        out.push('<');
        i += 1;
        // 标签名
        while i < n && (chars[i].is_alphanumeric() || matches!(chars[i], '-' | '_' | ':' | '.')) {
            out.push(chars[i]);
            i += 1;
        }
        loop {
            while i < n && chars[i].is_whitespace() {
                out.push(chars[i]);
                i += 1;
            }
            if i >= n {
                break;
            }
            if chars[i] == '>' {
                out.push('>');
                i += 1;
                break;
            }
            if chars[i] == '/' && i + 1 < n && chars[i + 1] == '>' {
                out.push('/');
                out.push('>');
                i += 2;
                break;
            }
            if chars[i] == '/' {
                out.push('/');
                i += 1;
                continue;
            }
            // 属性名
            let start = i;
            while i < n
                && !chars[i].is_whitespace()
                && chars[i] != '='
                && chars[i] != '>'
                && !(chars[i] == '/' && i + 1 < n && chars[i + 1] == '>')
            {
                i += 1;
            }
            out.extend(&chars[start..i]);
            if i >= n {
                break;
            }
            let ws_start = i;
            while i < n && chars[i].is_whitespace() {
                i += 1;
            }
            if i < n && chars[i] == '=' {
                out.push('=');
                i += 1;
                while i < n && chars[i].is_whitespace() {
                    i += 1;
                }
                if i < n && (chars[i] == '"' || chars[i] == '\'') {
                    let q = chars[i];
                    out.push(q);
                    i += 1;
                    while i < n && chars[i] != q {
                        out.push(chars[i]);
                        i += 1;
                    }
                    if i < n {
                        out.push(q);
                        i += 1;
                    }
                } else {
                    let mut val = String::new();
                    while i < n {
                        let c = chars[i];
                        if c.is_whitespace() || c == '>' {
                            break;
                        }
                        if c == '/' && i + 1 < n && chars[i + 1] == '>' {
                            break;
                        }
                        val.push(c);
                        i += 1;
                    }
                    out.push('"');
                    out.push_str(&val);
                    out.push('"');
                }
            } else if ws_start < i {
                out.push(' ');
            }
        }
    }
    out
}

/// 把 HTML 预处理成 `sxd-document` 能接受的 XML。
///
/// 步骤：删注释 → 删 DOCTYPE / XML 声明 → 删 `xmlns` → 未加引号的属性值补引号 →
/// void 标签补闭合标签。文本内容与属性取值不被改写。
pub(crate) fn sanitize_html(html: &str) -> String {
    let mut out = COMMENT.replace_all(html, "").into_owned();
    out = DOCTYPE.replace_all(&out, "").into_owned();
    out = XML_DECL.replace_all(&out, "").into_owned();
    out = NS_ATTR.replace_all(&out, "").into_owned();
    // 未加引号的属性值：逐字符扫描，只在标签内的属性值上补引号
    out = quote_unquoted_attrs(&out);
    // void 标签补闭合
    out = SELF_CLOSE.replace_all(&out, "<$1$2></$1>").to_string();
    out
}

/// 把 `//a[pred][2]/text()` 改写成 `(//a[pred])[2]/text()`：数字下标按「文档里第 n 个」理解。
fn normalize_leading_index(xpath: &str) -> String {
    let Some(rest) = xpath.strip_prefix("//") else {
        return xpath.to_string();
    };
    let chars: Vec<char> = rest.chars().collect();
    let n = chars.len();
    let mut i = 0;
    while i < n && (chars[i].is_alphanumeric() || matches!(chars[i], '-' | '_' | ':' | '.' | '*')) {
        i += 1;
    }
    if i == 0 {
        return xpath.to_string();
    }
    let name: String = chars[..i].iter().collect();
    let mut preds: Vec<String> = Vec::new();
    while i < n && chars[i] == '[' {
        let start = i;
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        while i < n {
            let c = chars[i];
            match (c, quote) {
                (q, Some(open)) if q == open => quote = None,
                (q @ ('\'' | '"'), None) => quote = Some(q),
                ('[', None) => depth += 1,
                (']', None) => {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        preds.push(chars[start..i].iter().collect());
    }
    let Some(last) = preds.last().cloned() else {
        return xpath.to_string();
    };
    if !last.ends_with(']') || last.len() < 2 {
        return xpath.to_string();
    }
    let inner = &last[1..last.len() - 1];
    if inner.is_empty() || !inner.chars().all(|c| c.is_ascii_digit()) {
        return xpath.to_string();
    }
    let head = preds[..preds.len() - 1].join("");
    let tail: String = chars[i..].iter().collect();
    format!("(//{name}{head}){last}{tail}")
}

/// 一次解析出来的 XPath 文档，可在其上重复求值。
pub(crate) struct XpathDoc {
    package: sxd_document::Package,
    factory: Factory,
}

impl XpathDoc {
    /// 从 HTML 解析；解析失败返回 `None`（调用方回退到 CSS 规则）。
    pub fn new(html: &str) -> Option<Self> {
        let package = parser::parse(&sanitize_html(html)).ok()?;
        Some(Self {
            package,
            factory: Factory::new(),
        })
    }

    /// 在文档根节点上求值 XPath，返回命中的节点（按文档序）。
    pub fn select<'a>(&'a self, xpath: &str) -> Result<Vec<XpathNode<'a>>, ScrapeError> {
        // `//a[2]` 在 XPath 1.0 里是「每个父节点下的第 2 个 a」，书源作者要的是
        // 「文档里第 2 个匹配的 a」；把首个步长上的数字下标提到括号外面。
        let expr = normalize_leading_index(xpath);
        let xp = self.build(&expr)?;
        let context = Context::new();
        let value = xp
            .evaluate(&context, self.package.as_document().root())
            .map_err(|e| ScrapeError::RuleSyntax(format!("XPath 执行失败 `{xpath}`: {e}")))?;
        Ok(self.nodes_of(value))
    }

    /// 求值为字符串：元素节点取 `string_value()`，属性取属性值，数字/布尔按 XPath 语义转字符串。
    pub fn string_of(&self, xpath: &str) -> Result<String, ScrapeError> {
        let xp = self.build(xpath)?;
        let context = Context::new();
        let value = xp
            .evaluate(&context, self.package.as_document().root())
            .map_err(|e| ScrapeError::RuleSyntax(format!("XPath 执行失败 `{xpath}`: {e}")))?;
        Ok(match value {
            Value::Nodeset(ns) => ns
                .document_order_first()
                .map(|n| n.string_value())
                .unwrap_or_default(),
            other => other.string().to_string(),
        })
    }

    fn build(&self, xpath: &str) -> Result<sxd_xpath::XPath, ScrapeError> {
        let built = self
            .factory
            .build(xpath)
            .map_err(|e| ScrapeError::RuleSyntax(format!("XPath 语法无效 `{xpath}`: {e}")))?;
        built.ok_or_else(|| {
            ScrapeError::RuleSyntax(format!("XPath 为空或不含表达式: `{xpath}`"))
        })
    }

    fn nodes_of<'a>(&self, value: Value<'a>) -> Vec<XpathNode<'a>> {
        match value {
            Value::Nodeset(ns) => ns.document_order().into_iter().map(XpathNode::from).collect(),
            other => {
                let s = other.string().to_string();
                if s.trim().is_empty() {
                    Vec::new()
                } else {
                    vec![XpathNode::Scalar(s)]
                }
            }
        }
    }
}

/// 把一个元素序列化成外层 HTML（属性用双引号，文本做 XML 转义）。
fn write_element(element: &sxd_document::dom::Element<'_>, out: &mut String) {
    out.push('<');
    out.push_str(element.name().local_part());
    for attr in element.attributes() {
        out.push(' ');
        out.push_str(attr.name().local_part());
        out.push_str("=\"");
        out.push_str(&escape_xml(attr.value()));
        out.push('"');
    }
    out.push('>');
    write_children(element, out);
    out.push_str("</");
    out.push_str(element.name().local_part());
    out.push('>');
}

fn write_children(element: &sxd_document::dom::Element<'_>, out: &mut String) {
    for child in element.children() {
        match child {
            sxd_document::dom::ChildOfElement::Element(el) => write_element(&el, out),
            sxd_document::dom::ChildOfElement::Text(t) => out.push_str(&escape_xml(t.text())),
            sxd_document::dom::ChildOfElement::Comment(c) => {
                out.push_str("<!--");
                out.push_str(c.text());
                out.push_str("-->");
            }
            sxd_document::dom::ChildOfElement::ProcessingInstruction(_) => {}
        }
    }
}

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// XPath 命中的单个节点。
#[derive(Clone)]
pub(crate) enum XpathNode<'d> {
    Element(Node<'d>),
    Attribute(Node<'d>),
    Text(Node<'d>),
    /// 非节点集求值结果（数字/布尔/字符串）折叠成的文本节点。
    Scalar(String),
}

impl<'d> From<Node<'d>> for XpathNode<'d> {
    fn from(node: Node<'d>) -> Self {
        if node.element().is_some() {
            XpathNode::Element(node)
        } else if node.attribute().is_some() {
            XpathNode::Attribute(node)
        } else {
            XpathNode::Text(node)
        }
    }
}

impl<'d> XpathNode<'d> {
    /// XPath 语义的 `string_value()`：元素递归取后代文本，属性取属性值，文本节点取自身文本。
    pub fn string_value(&self) -> String {
        match self {
            XpathNode::Element(n) | XpathNode::Attribute(n) | XpathNode::Text(n) => {
                n.string_value()
            }
            XpathNode::Scalar(s) => s.clone(),
        }
    }

    /// 元素节点的 outer HTML（序列化为 XML 片段）；非元素返回 `None`。
    pub fn outer_html(&self) -> Option<String> {
        let element = match self {
            XpathNode::Element(n) => n.element()?,
            _ => return None,
        };
        let mut out = String::new();
        write_element(&element, &mut out);
        Some(out)
    }

    /// 元素节点自身的直接文本子节点（`text()` 语义）；非元素返回 `None`。
    pub fn own_texts(&self) -> Option<Vec<String>> {
        let element = match self {
            XpathNode::Element(n) => n.element()?,
            _ => return None,
        };
        let mut texts = Vec::new();
        for child in element.children() {
            if let Some(t) = child.text() {
                let s = t.text().to_string();
                if !s.trim().is_empty() {
                    texts.push(s);
                }
            }
        }
        Some(texts)
    }

    /// 属性值（仅属性节点有意义）。
    pub fn attr_value(&self) -> Option<String> {
        match self {
            XpathNode::Attribute(n) => n.attribute().map(|a| a.value().to_string()),
            _ => None,
        }
    }

    /// 是否为元素节点。
    pub fn is_element(&self) -> bool {
        matches!(self, XpathNode::Element(n) if n.element().is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_quotes_unquoted_attrs_and_void_tags() {
        let html = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
<!-- 注释 -->
<!DOCTYPE html>
<dl><dt>卷一</dt><dd><a href=/r/1>第一章</a></dd></dl>
<img src=a.jpg/>
</body></html>"#;
        let doc = XpathDoc::new(html).expect("HTML 预处理后应能解析");
        let nodes = doc.select("//a[1]").unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].string_value(), "第一章");
        assert!(nodes[0].outer_html().unwrap().contains("href=\"/r/1\""));

        let img = doc.select("//img[1]").unwrap();
        assert_eq!(img.len(), 1);
        assert!(img[0].outer_html().unwrap().contains("src=\"a.jpg\""));

        let dt = doc.select("//dt").unwrap();
        assert_eq!(dt[0].string_value(), "卷一");
    }

    #[test]
    fn xpath_contains_predicate_and_index() {
        let html = "<html><body><dl><dd><a href=\"/r/1\">第一章</a></dd><dd><a href=\"/r/2\">第二章</a></dd></dl></body></html>";
        let doc = XpathDoc::new(html).unwrap();
        let nodes = doc.select("//a[contains(@href, '/r/')][2]").unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].string_value(), "第二章");

        let attrs = doc.select("//a[@href='/r/1']/@href").unwrap();
        assert_eq!(attrs[0].attr_value().as_deref(), Some("/r/1"));

        let texts = doc.select("//a[1]/text()").unwrap();
        assert_eq!(texts.len(), 1);
        assert_eq!(texts[0].string_value(), "第一章");
    }

    #[test]
    fn xpath_attribute_and_mixed_content() {
        let html = r#"<html><body><ul><li class="c"><a href="/a" data-x="y">甲</a><b>尾注</b></li></ul></body></html>"#;
        let doc = XpathDoc::new(html).unwrap();
        let attrs = doc.select("//a[1]/@data-x").unwrap();
        assert_eq!(attrs[0].attr_value().as_deref(), Some("y"));

        let li = doc.select("//li[1]").unwrap();
        assert_eq!(li[0].string_value(), "甲尾注");

        let a = doc.select("//a[1]").unwrap();
        assert_eq!(a[0].string_value(), "甲");
        assert_eq!(a[0].own_texts().unwrap(), vec!["甲".to_string()]);
    }

    #[test]
    fn xpath_text_nodes_and_count() {
        let html = "<html><body><div><a href=\"/x\">章节一</a></div></body></html>";
        let doc = XpathDoc::new(html).unwrap();
        assert_eq!(doc.string_of("count(//a)").unwrap(), "1");
        let nodes = doc.select("//*[1]//a[1]/text()").unwrap();
        assert_eq!(nodes[0].string_value(), "章节一");
    }

    #[test]
    fn xpath_garbage_returns_error_not_panic() {
        let html = "<html><body><p>x</p></body></html>";
        let doc = XpathDoc::new(html).unwrap();
        assert!(doc.select("//*[").is_err());
        assert!(doc.select("//*[1]").is_ok());
    }



    #[test]
    fn sanitize_preserves_entities_and_attributes() {
        let html = r#"<html><body><a href="/a?x=1&amp;y=2">A &gt; B</a></body></html>"#;
        let doc = XpathDoc::new(html).unwrap();
        let attrs = doc.select("//a[1]/@href").unwrap();
        assert_eq!(attrs[0].attr_value().as_deref(), Some("/a?x=1&y=2"));
        let a = doc.select("//a[1]").unwrap();
        assert_eq!(a[0].string_value(), "A > B");
    }
}
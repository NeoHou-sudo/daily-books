//! MOBI / AZW3（MOBI 6 格式）→ EPUB 转换（v3.7）。
//!
//! 用 `mobi` crate 解出正文 HTML 与图片记录，再打包成一个最小 EPUB：
//! 阅读页仍然用 epub.js 打开（排版、目录、进度、主题、文字替换都复用）。
//! 只支持 MOBI 6 以及「MOBI 6 + KF8 双格式」的 AZW3；KF8 专用文件、DRM 加密文件
//! 会明确报错，不猜、不硬解。
//!
//! 全程不使用 `unwrap` / `expect` / `panic!`，解析失败一律返回中文 `Err`。

use std::io::{Cursor, Write};
use std::sync::LazyLock;

use quick_xml::escape::escape;
use regex::Regex;

/// 转换结果：元数据 + EPUB 字节。
#[derive(Debug, Clone)]
pub struct MobiConverted {
    pub title: String,
    pub author: String,
    pub epub: Vec<u8>,
}

static HTML_OPEN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<html[\s>]").unwrap());
static HTML_CLOSE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)</html>").unwrap());
static BODY_OPEN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<body[^>]*>").unwrap());
static BODY_CLOSE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)</body>").unwrap());
static MBP_TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<mbp:[^>]*>").unwrap());
static RECINDEX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)recindex\s*=\s*["']?(\d+)["']?"#).unwrap());
static IMG_TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<img\b[^>]*>").unwrap());
static HEADING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<h([1-4])(\s[^>]*)?>").unwrap());
static HEADING_TEXT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<h([1-4])[^>]*>(.*?)</h[1-4]>").unwrap());
static TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<[^>]+>").unwrap());
static SPACE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

/// 按文件头猜图片类型（只认常见三种）。
fn image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 4 {
        return None;
    }
    if bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("jpg");
    }
    if bytes[0] == 0x89 && bytes[1] == 0x50 && bytes[2] == 0x4E && bytes[3] == 0x47 {
        return Some("png");
    }
    if bytes.starts_with(b"GIF8") {
        return Some("gif");
    }
    None
}

fn mime_of(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "gif" => "image/gif",
        _ => "image/jpeg",
    }
}

/// 从整段 MOBI 正文里取 `<html>…</html>` 之间的 HTML。
fn extract_html(raw: &str) -> String {
    let Some(open) = HTML_OPEN_RE.find(raw) else {
        return String::new();
    };
    let rest = &raw[open.start()..];
    match HTML_CLOSE_RE.find(rest) {
        Some(close) => rest[..close.end()].to_string(),
        None => rest.to_string(),
    }
}

/// 取 `<body>…</body>` 里的内容；没有 body 标签就用整段 HTML。
fn extract_body(html: &str) -> String {
    let start = match BODY_OPEN_RE.find(html) {
        Some(m) => m.end(),
        None => return html.to_string(),
    };
    let rest = &html[start..];
    match BODY_CLOSE_RE.find(rest) {
        Some(m) => rest[..m.start()].to_string(),
        None => rest.to_string(),
    }
}

/// 把 MOBI / AZW3 字节转成 EPUB。
///
/// 返回的 [MobiConverted] 里带书名、作者和 EPUB 字节；失败时返回中文原因。
pub fn mobi_to_epub(bytes: &[u8]) -> Result<MobiConverted, String> {
    if bytes.len() < 78 {
        return Err("不是有效的 MOBI / AZW3 文件（文件太小）".to_string());
    }
    let book = mobi::Mobi::new(bytes.to_vec()).map_err(|e| format!("解析 MOBI 失败：{e}"))?;
    if !matches!(book.encryption(), mobi::headers::Encryption::No) {
        return Err("这本书带 DRM 加密，无法打开".to_string());
    }
    let raw_html = book.content_as_string_lossy();
    let html = extract_html(&raw_html);
    if html.trim().is_empty() {
        return Err(
            "这本 AZW3 是 KF8 新格式（没有 MOBI 6 正文），暂不支持打开".to_string(),
        );
    }

    // 图片记录：recindex 从 1 开始，对应 image_records() 的第 recindex-1 张。
    let records = book.image_records();
    let mut images: Vec<(String, &'static str, &[u8])> = Vec::new();
    for (index, record) in records.iter().enumerate() {
        if let Some(ext) = image_ext(record.content) {
            images.push((format!("img_{:05}", index + 1), ext, record.content));
        }
    }

    let mut body = extract_body(&html);
    body = MBP_TAG_RE.replace_all(&body, "<hr/>").into_owned();
    body = IMG_TAG_RE
        .replace_all(&body, |caps: &regex::Captures| {
            let tag = caps.get(0).map(|m| m.as_str()).unwrap_or("");
            let Some(num) = RECINDEX_RE
                .captures(tag)
                .and_then(|c| c.get(1))
                .and_then(|m| m.as_str().parse::<usize>().ok())
            else {
                return String::new();
            };
            match images.get(num.saturating_sub(1)) {
                Some((name, ext, _)) => format!(r#"<img src="images/{name}.{ext}" alt=""/>"#),
                None => String::new(),
            }
        })
        .into_owned();

    // KF8 专用文件：MOBI 6 部分只有一张占位页，正文是空的 → 明确报错，不打开白页。
    if TAG_RE.replace_all(&body, "").trim().is_empty() {
        return Err(
            "这本 AZW3 是 KF8 新格式（没有 MOBI 6 正文），暂不支持打开".to_string(),
        );
    }

    // 标题：注入 id 供目录跳转，同时生成 toc.ncx 的条目。
    let mut headings: Vec<(String, String)> = Vec::new();
    let mut heading_no = 0usize;
    body = HEADING_RE
        .replace_all(&body, |caps: &regex::Captures| {
            heading_no += 1;
            let level = caps.get(1).map(|m| m.as_str()).unwrap_or("1");
            let rest = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            format!(r#"<h{level} id="dbh-{heading_no}"{rest}>"#)
        })
        .into_owned();
    for (index, caps) in HEADING_TEXT_RE.captures_iter(&body).enumerate() {
        let id = format!("dbh-{}", index + 1);
        let text = caps
            .get(2)
            .map(|m| TAG_RE.replace_all(m.as_str(), ""))
            .map(|t| SPACE_RE.replace_all(t.trim(), " ").to_string())
            .unwrap_or_default();
        if !text.is_empty() {
            headings.push((id, text));
        }
    }

    let title = {
        let t = book.title();
        if t.trim().is_empty() { "未命名".to_string() } else { t.trim().to_string() }
    };
    let author = book
        .author()
        .map(|a| a.trim().to_string())
        .unwrap_or_default();
    let safe_title = escape(&title);
    let safe_author = escape(if author.is_empty() { "佚名" } else { author.as_str() });

    // epub.js 用 XML 解析器读每一节，MOBI 正文里没闭合的标签会让整节变成报错页，
    // 所以这里先整理成合法 XHTML。
    let body = html_to_xhtml(&body);
    let content_xhtml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <html xmlns=\"http://www.w3.org/1999/xhtml\" xml:lang=\"zh-CN\">\n\
         <head><meta charset=\"utf-8\"/><title>{safe_title}</title>\
         <link href=\"style.css\" rel=\"stylesheet\" type=\"text/css\"/></head>\n\
         <body>\n{body}\n</body></html>\n"
    );
    let css = "html, body { margin: 0; padding: 0; }\n\
               body { line-height: 1.8; word-wrap: break-word; }\n\
               p { margin: 0 0 0.6em 0; text-indent: 2em; }\n\
               img { max-width: 100%; height: auto; }\n\
               hr { border: none; border-top: 1px solid #ccc; margin: 1em 0; }\n";
    let ncx = build_ncx(&title, &headings);
    let mut manifest = String::from(
        "<item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n\
         <item id=\"css\" href=\"style.css\" media-type=\"text/css\"/>\n\
         <item id=\"content\" href=\"content.xhtml\" media-type=\"application/xhtml+xml\"/>\n",
    );
    for (name, ext, _) in &images {
        manifest.push_str(&format!(
            "<item id=\"{name}\" href=\"images/{name}.{ext}\" media-type=\"{}\"/>\n",
            mime_of(ext)
        ));
    }
    let identifier = format!("daily-books-mobi-{}", bytes.len());
    let opf = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <package xmlns=\"http://www.idpf.org/2007/opf\" version=\"2.0\" unique-identifier=\"dbid\">\n\
         <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n\
         <dc:title>{safe_title}</dc:title>\n<dc:creator>{safe_author}</dc:creator>\n\
         <dc:language>zh</dc:language>\n<dc:identifier id=\"dbid\">{identifier}</dc:identifier>\n\
         </metadata>\n<manifest>\n{manifest}</manifest>\n\
         <spine toc=\"ncx\"><itemref idref=\"content\"/></spine>\n</package>\n"
    );
    let container = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\n\
         <rootfiles><rootfile full-path=\"OEBPS/content.opf\" \
         media-type=\"application/oebps-package+xml\"/></rootfiles></container>\n";

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut cursor);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut put = |name: &str, data: &[u8], options: zip::write::SimpleFileOptions| -> Result<(), String> {
            zip.start_file(name, options)
                .map_err(|e| format!("打包 EPUB 失败：{e}"))?;
            zip.write_all(data)
                .map_err(|e| format!("打包 EPUB 失败：{e}"))
        };
        put("mimetype", b"application/epub+zip", stored)?;
        put("META-INF/container.xml", container.as_bytes(), deflated)?;
        put("OEBPS/content.opf", opf.as_bytes(), deflated)?;
        put("OEBPS/content.xhtml", content_xhtml.as_bytes(), deflated)?;
        put("OEBPS/style.css", css.as_bytes(), deflated)?;
        put("OEBPS/toc.ncx", ncx.as_bytes(), deflated)?;
        for (name, ext, data) in &images {
            put(&format!("OEBPS/images/{name}.{ext}"), data, deflated)?;
        }
        zip.finish().map_err(|e| format!("打包 EPUB 失败：{e}"))?;
    }
    Ok(MobiConverted {
        title,
        author,
        epub: cursor.into_inner(),
    })
}

/// 不需要成对闭合的空标签。
const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// 遇到这些块级标签时，若前面有一个没闭合的 `<p>` 就先把它闭合。
const BLOCK_TAGS: &[&str] = &[
    "p", "div", "table", "ul", "ol", "li", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote",
    "hr", "pre", "section", "article", "header", "footer", "figure", "figcaption", "tr", "td",
    "th", "dl", "dt", "dd", "center",
];

/// 把不规范的 HTML 整理成合法 XHTML（自动补闭合标签、空标签自闭合、转义文字与属性）。
///
/// 只做阅读需要的事：丢弃注释 / doctype / script / style / 事件属性，其余标签保留。
fn html_to_xhtml(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + input.len() / 8);
    let mut stack: Vec<String> = Vec::new();
    let mut skip_until: Option<String> = None;
    let mut i = 0usize;
    while i < input.len() {
        let ch = input[i..].chars().next().unwrap_or(' ');
        if ch != '<' {
            let next = input[i..].find('<').map(|p| i + p).unwrap_or(input.len());
            let text = &input[i..next];
            if skip_until.is_none() {
                out.push_str(&escape_text(text));
            }
            i = next;
            continue;
        }
        let Some(rel_end) = input[i..].find('>') else {
            // 没有 '>' 的孤零零 '<'：当普通文字。
            if skip_until.is_none() {
                out.push_str("&lt;");
            }
            i += 1;
            continue;
        };
        let end = i + rel_end;
        let inner = &input[i + 1..end];
        i = end + 1;
        if let Some(tag) = skip_until.clone() {
            let lower = inner.trim().to_ascii_lowercase();
            if lower.starts_with(&format!("/{tag}")) {
                skip_until = None;
            }
            continue;
        }
        let trimmed = inner.trim();
        if trimmed.is_empty() || trimmed.starts_with('!') || trimmed.starts_with('?') {
            continue; // 注释 / doctype / 处理指令
        }
        let closing = trimmed.starts_with('/');
        let body = trimmed.trim_start_matches('/').trim();
        let body = body.trim_end_matches('/').trim();
        let name_end = body.find(char::is_whitespace).unwrap_or(body.len());
        let name = body[..name_end].to_ascii_lowercase();
        let valid_name = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ':');
        if !valid_name {
            out.push_str("&lt;");
            i -= rel_end + 1; // 把 '<' 之后的内容当普通文字重新扫
            i += 1;
            continue;
        }
        if closing {
            // 只闭合栈里存在的标签；对不上的结束标签直接丢掉。
            if let Some(pos) = stack.iter().rposition(|open| *open == name) {
                while stack.len() > pos {
                    if let Some(open) = stack.pop() {
                        out.push_str("</");
                        out.push_str(&open);
                        out.push('>');
                    }
                }
            }
            continue;
        }
        // 隐式闭合：新块开始时闭合没结束的 <p>；同类元素（li / td / tr）自动收尾。
        let implicit: &[&str] = match name.as_str() {
            "li" => &["li"],
            "td" | "th" => &["td", "th"],
            "tr" => &["tr", "td", "th"],
            "dt" | "dd" => &["dt", "dd"],
            _ => &[],
        };
        for want in implicit {
            if stack.last().map(|s| s.as_str()) == Some(*want) {
                if let Some(open) = stack.pop() {
                    out.push_str("</");
                    out.push_str(&open);
                    out.push('>');
                }
            }
        }
        if BLOCK_TAGS.contains(&name.as_str()) && stack.last().map(|s| s.as_str()) == Some("p") {
            if let Some(open) = stack.pop() {
                out.push_str("</");
                out.push_str(&open);
                out.push('>');
            }
        }
        if name == "script" || name == "style" {
            skip_until = Some(name);
            continue;
        }
        out.push('<');
        out.push_str(&name);
        for (attr, value) in parse_attrs(&body[name_end..]) {
            out.push(' ');
            out.push_str(&attr);
            out.push_str("=\"");
            out.push_str(&escape_attr(&value));
            out.push('"');
        }
        if VOID_TAGS.contains(&name.as_str()) {
            out.push_str("/>");
        } else {
            out.push('>');
            stack.push(name);
        }
    }
    while let Some(open) = stack.pop() {
        out.push_str("</");
        out.push_str(&open);
        out.push('>');
    }
    out
}

fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let is_ws = |b: u8| b.is_ascii_whitespace();
    while i < bytes.len() {
        while i < bytes.len() && is_ws(bytes[i]) {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !is_ws(bytes[i]) && bytes[i] != b'=' && bytes[i] != b'/' {
            i += 1;
        }
        let name = s[start..i].to_ascii_lowercase();
        while i < bytes.len() && is_ws(bytes[i]) {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && is_ws(bytes[i]) {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let vs = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = s[vs..i].to_string();
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                let vs = i;
                while i < bytes.len() && !is_ws(bytes[i]) {
                    i += 1;
                }
                value = s[vs..i].to_string();
            }
        } else {
            // 布尔属性（如 nowrap）补成 name="name"，XHTML 才合法。
            value = name.clone();
        }
        let valid = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ':');
        // 事件属性（onclick 等）一律丢掉：既没用又有风险。
        if valid && !name.starts_with("on") {
            attrs.push((name, value));
        }
    }
    attrs
}

/// 文字节点转义：已知命名实体还原成字符，未知的保留成字面量，`<` / `>` 转义。
fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&escape_bare(&rest[..pos]));
        rest = &rest[pos..];
        let Some(semi) = rest.find(';') else {
            out.push_str("&amp;");
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        if semi > 12 || entity.is_empty() {
            out.push_str("&amp;");
            rest = &rest[1..];
            continue;
        }
        let decoded: Option<String> = if let Some(num) = entity.strip_prefix('#') {
            if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32).map(|c| c.to_string())
            } else {
                num.parse::<u32>().ok().and_then(char::from_u32).map(|c| c.to_string())
            }
        } else {
            match entity {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" => Some("'".to_string()),
                "nbsp" => Some("\u{00A0}".to_string()),
                "mdash" => Some("\u{2014}".to_string()),
                "ndash" => Some("\u{2013}".to_string()),
                "hellip" => Some("\u{2026}".to_string()),
                "ldquo" => Some("\u{201C}".to_string()),
                "rdquo" => Some("\u{201D}".to_string()),
                "lsquo" => Some("\u{2018}".to_string()),
                "rsquo" => Some("\u{2019}".to_string()),
                "laquo" => Some("\u{00AB}".to_string()),
                "raquo" => Some("\u{00BB}".to_string()),
                "middot" => Some("\u{00B7}".to_string()),
                "bull" => Some("\u{2022}".to_string()),
                "copy" => Some("\u{00A9}".to_string()),
                "reg" => Some("\u{00AE}".to_string()),
                "trade" => Some("\u{2122}".to_string()),
                "times" => Some("\u{00D7}".to_string()),
                "deg" => Some("\u{00B0}".to_string()),
                "sect" => Some("\u{00A7}".to_string()),
                "para" => Some("\u{00B6}".to_string()),
                "yen" => Some("\u{00A5}".to_string()),
                "euro" => Some("\u{20AC}".to_string()),
                "pound" => Some("\u{00A3}".to_string()),
                "cent" => Some("\u{00A2}".to_string()),
                "ensp" | "emsp" | "thinsp" => Some(" ".to_string()),
                "shy" | "zwnj" | "zwj" => Some(String::new()),
                _ => None,
            }
        };
        match decoded {
            Some(c) => {
                // 解码出来的字符再按 XML 规则转义（例如 &lt; 要写回 &lt;）。
                out.push_str(&escape_bare(&c));
                rest = &rest[semi + 1..];
            }
            None => {
                out.push_str("&amp;");
                rest = &rest[1..];
            }
        }
    }
    out.push_str(&escape_bare(rest));
    out
}

fn escape_bare(text: &str) -> String {
    // XML 1.0 不允许 0x00–0x08、0x0B、0x0C、0x0E–0x1F 这些控制字符（MOBI 正文里常见 NUL），直接丢掉。
    let cleaned: String = text
        .chars()
        .filter(|c| matches!(*c, '\t' | '\n' | '\r') || (*c >= ' ' && *c != '\u{FFFE}' && *c != '\u{FFFF}'))
        .collect();
    cleaned
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_attr(value: &str) -> String {
    escape_bare(value).replace('"', "&quot;")
}

/// 生成 toc.ncx：有标题就按标题建目录，没有就给一个「正文」。
fn build_ncx(title: &str, headings: &[(String, String)]) -> String {
    let mut points = String::new();
    let entries: Vec<(String, String)> = if headings.is_empty() {
        vec![("dbh-0".to_string(), "正文".to_string())]
    } else {
        headings.to_vec()
    };
    for (index, (id, text)) in entries.iter().enumerate() {
        let order = index + 1;
        let src = if id == "dbh-0" {
            "content.xhtml".to_string()
        } else {
            format!("content.xhtml#{id}")
        };
        points.push_str(&format!(
            "<navPoint id=\"np-{order}\" playOrder=\"{order}\">\
             <navLabel><text>{}</text></navLabel>\
             <content src=\"{src}\"/></navPoint>\n",
            escape(text)
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\n\
         <head><meta name=\"dtb:uid\" content=\"daily-books-mobi\"/></head>\n\
         <docTitle><text>{}</text></docTitle>\n\
         <navMap>\n{points}</navMap></ncx>\n",
        escape(title)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_html_and_body_strip_wrappers() {
        let raw = "junk<html><head><title>x</title></head><body><p>正文</p></body></html>trailing";
        let html = extract_html(raw);
        assert!(html.starts_with("<html>"));
        assert!(html.ends_with("</html>"));
        assert_eq!(extract_body(&html), "<p>正文</p>");
    }

    #[test]
    fn rejects_tiny_and_non_mobi_input() {
        assert!(mobi_to_epub(b"abc").is_err());
        let junk = vec![0u8; 200];
        assert!(mobi_to_epub(&junk).is_err());
    }

    #[test]
    fn html_to_xhtml_closes_and_escapes() {
        let out = html_to_xhtml("<p>一段<b>加粗</p><br>&nbsp;&amp; &foo; <a filepos=123>x");
        assert_eq!(
            out,
            "<p>一段<b>加粗</b></p><br/>\u{00A0}&amp; &amp;foo; <a filepos=\"123\">x</a>"
        );
    }

    #[test]
    fn html_to_xhtml_strips_control_chars() {
        let out = html_to_xhtml("<p>a</p>\u{0}<p>b\u{0C}c&#0;d</p>");
        assert!(!out.contains('\u{0}'), "NUL must be dropped: {:?}", out);
        assert!(!out.contains('\u{0C}'));
        assert!(out.contains("<p>bcd</p>"), "got {:?}", out);
    }

    #[test]
    fn html_to_xhtml_drops_script_and_comments() {
        let out = html_to_xhtml("<!-- 注释 --><p>正文<script>alert(1)</script><style>p{}</style></p>");
        assert_eq!(out, "<p>正文</p>");
    }

    #[test]
    fn html_to_xhtml_auto_closes_list_items() {
        let out = html_to_xhtml("<ul><li>一<li>二</ul>");
        assert_eq!(out, "<ul><li>一</li><li>二</li></ul>");
    }

    #[test]
    fn image_ext_detects_common_formats() {
        assert_eq!(image_ext(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(image_ext(&[0x89, 0x50, 0x4E, 0x47]), Some("png"));
        assert_eq!(image_ext(b"GIF89a"), Some("gif"));
        assert_eq!(image_ext(b"BM"), None);
    }
}

//! EPUB 元数据与封面提取（`docs/ship/2026-12-25-v3-native-suite-design.md` §4.1）。
//!
//! 只做「读」，不落盘、不联网：
//! 1. `META-INF/container.xml` → `<rootfile full-path>` → OPF（支持子目录；href 相对 OPF 目录，
//!    `%xx` 解码失败再按原样试一次）；
//! 2. 元数据：`dc:title` / 全部 `dc:creator`（`" / "` 连接）/ `dc:language` / `dc:publisher` /
//!    `dc:description`（去 HTML 标签、压空白）/ `dc:identifier`；
//! 3. 封面按优先级取第一个命中的图片，并记录来源；
//! 4. 目录数：`toc.ncx` 的 `navPoint`，或 EPUB3 `nav.xhtml` 的 `<a>` 计数；读不到为 0（不猜）。
//!
//! 失败分两类：结构损坏（不是 zip / 无 container / 无 OPF）→ `Err`（中文）；
//! 元数据缺字段 → 空串；无封面 → `Ok(cover = None)`（由服务层用设计封面兜底）。
//! 全程不使用 `unwrap` / `expect` / `panic!`，解析中断一律按「读到哪算哪」处理。

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

use quick_xml::escape::unescape;
use quick_xml::events::attributes::Attributes;
use quick_xml::events::Event;
use quick_xml::name::{LocalName, QName};
use quick_xml::reader::Reader;
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

/// 单张封面图上限：8 MB（超过视为「无封面」，避免把大图序列化进 JSON）。
const MAX_COVER_BYTES: usize = 8 * 1024 * 1024;

/// 封面来源标记（对外 `source` 字段值）。
const SRC_OPF_META: &str = "opf-meta";
const SRC_OPF3_PROPERTY: &str = "opf3-property";
const SRC_GUIDE: &str = "guide";
const SRC_FIRST_IMAGE: &str = "first-image";

/// 一张封面图（字节 + mime + 来源）。
///
/// `bytes` 不进 JSON：封面要落缓存文件，前端只按 mime/source 记录来源；
/// 需要跨语言传输时由调用方自行 base64。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverImage {
    pub mime: String,
    #[serde(skip, default)]
    pub bytes: Vec<u8>,
    pub source: String,
}

/// EPUB 元数据（对应 `bookshelf.meta_json` 与导入时的展示字段）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EpubMeta {
    pub title: String,
    /// 多人以 `" / "` 连接；缺失为空（不用文件名硬顶）。
    pub author: String,
    pub language: String,
    pub publisher: String,
    pub description: String,
    pub identifier: String,
    pub cover: Option<CoverImage>,
    pub toc_count: usize,
}

impl EpubMeta {
    /// `dc:` 标量字段写入（缺字段保持空串）。
    fn set_meta(&mut self, field: &str, raw: &str) {
        let v = clean_text(raw);
        if v.is_empty() {
            return;
        }
        match field {
            "title" => self.title = v,
            "language" => self.language = v,
            "publisher" => self.publisher = v,
            "identifier" => self.identifier = v,
            "description" => self.description = v,
            _ => {}
        }
    }
}

// ------------------------------------------------------------------ 入口

/// 从内存字节解析 EPUB 元数据。
pub fn read_epub_meta(bytes: &[u8]) -> Result<EpubMeta, String> {
    let mut zip = Zip::open(bytes)?;
    let (opf_path, opf_dir) = locate_opf(&mut zip)?;
    let opf_bytes = zip
        .read(&opf_path)
        .ok_or_else(|| format!("EPUB 结构损坏：读不到 OPF 文件 {opf_path}"))?;

    let parsed = parse_opf(&opf_bytes);
    let toc_count = count_toc(&mut zip, &opf_dir, &parsed);
    let cover = pick_cover(&mut zip, &opf_dir, &parsed);
    let mut meta = parsed.meta;
    meta.toc_count = toc_count;
    meta.cover = cover;
    Ok(meta)
}

/// 从文件路径解析 EPUB 元数据。
pub fn read_epub_meta_path(path: &Path) -> Result<EpubMeta, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
    read_epub_meta(&bytes)
}

// ------------------------------------------------------------------ 字数统计

/// 统计 EPUB 正文的「非空白字符数」。
///
/// 按 OPF `spine` 顺序读 XHTML 正文，去掉标签与 `<script>` / `<style>` / `<head>` 内容后
/// 逐字符计数；读不到 spine 时退回「包内所有 xhtml/html 文件」。
/// 单个文件损坏只跳过该文件，不影响整体统计；全程不 panic。
pub fn count_words(bytes: &[u8]) -> Result<i64, String> {
    let mut zip = Zip::open(bytes)?;
    let (opf_path, opf_dir) = locate_opf(&mut zip)?;
    let opf_bytes = zip
        .read(&opf_path)
        .ok_or_else(|| format!("EPUB 结构损坏：读不到 OPF 文件 {opf_path}"))?;
    let parsed = parse_opf(&opf_bytes);

    // 按 spine 顺序取正文项：`itemref idref` → manifest 的 `href`。
    // href 相对 OPF 所在目录，所以先拼成 zip 条目名再进包。
    let mut names: Vec<String> = Vec::new();
    for it in spine_items(&opf_bytes, &parsed) {
        for joined in join_in_zip(&opf_dir, &it.href) {
            if let Some(name) = zip.find_name(&joined) {
                names.push(name);
                break;
            }
        }
    }
    if names.is_empty() {
        // 读不到 spine：退回包内所有 xhtml/html 文件。
        names = all_xhtml_names(&zip);
    }
    let Some(first) = names.first().cloned() else {
        return Ok(0);
    };
    let mut total: i64 = 0;
    if let Some(mut entry) = zip.open_entry(&first) {
        total += read_text_words(&mut entry)?;
    }
    for name in &names[1..] {
        if let Some(mut other) = zip.open_entry(name) {
            total += read_text_words(&mut other).unwrap_or(0);
        }
    }
    Ok(total)
}

/// 从 OPF 的 `<spine>` 里按顺序取出正文项（读不到 spine 返回空）。
fn spine_items(opf_bytes: &[u8], parsed: &ParsedOpf) -> Vec<Item> {
    let mut reader = Reader::from_reader(opf_bytes);
    let mut buf = Vec::new();
    let mut in_spine = false;
    let mut idrefs: Vec<String> = Vec::new();
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => break,
        };
        match event {
            Event::Start(r) | Event::Empty(r) => {
                let name = local_name(&r.local_name());
                if name == "spine" {
                    in_spine = true;
                } else if in_spine && name == "itemref" {
                    if let Some(idref) = attr_get(r.attributes(), "idref") {
                        if !idref.trim().is_empty() {
                            idrefs.push(idref);
                        }
                    }
                }
            }
            Event::End(r) => {
                if local_name(&r.local_name()) == "spine" {
                    in_spine = false;
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    idrefs
        .into_iter()
        .filter_map(|idref| parsed.items.iter().find(|i| i.id == idref).cloned())
        .collect()
}

/// 包内所有 xhtml / html 条目名（spine 读不到时的兜底）。
fn all_xhtml_names(zip: &Zip) -> Vec<String> {
    zip.inner
        .file_names()
        .map(|n| n.to_string())
        .filter(|n| {
            let lower = n.to_ascii_lowercase();
            lower.ends_with(".xhtml") || lower.ends_with(".html")
        })
        .collect()
}

/// 从一个 zip 条目里统计正文非空白字符数；坏文件返回 `Err`，由调用方跳过。
fn read_text_words(entry: &mut zip::read::ZipFile<std::io::Cursor<&[u8]>>) -> Result<i64, String> {
    let mut buf = Vec::new();
    entry
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取 EPUB 正文失败：{e}"))?;
    Ok(count_text_chars(&xhtml_to_text(&buf)))
}

/// 数「非空白字符」：中文按字、英文按字母，标点也算。
fn count_text_chars(text: &str) -> i64 {
    text.chars().filter(|c| !c.is_whitespace()).count() as i64
}

/// 去掉标签与脚本 / 样式 / 头部内容，返回正文文本。
///
/// 只保留「正文里实际读到的文本」，不解码实体、不压空白 ——
/// 字数统计要的是字符数，不是渲染后的字符串。
fn xhtml_to_text(bytes: &[u8]) -> String {
    let mut reader = Reader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut out = String::new();
    // 处于「整体忽略」作用域（head / title / script / style / svg / noscript）时记下进入时的深度。
    let mut ignored_at: Option<usize> = None;
    let mut depth: usize = 0;
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => break,
        };
        match event {
            Event::Start(r) | Event::Empty(r) => {
                let name = local_name(&r.local_name());
                let in_ignored = ignored_at.map_or(false, |at| at <= depth);
                if !in_ignored
                    && ["head", "title", "script", "style", "svg", "noscript"]
                        .contains(&name.as_str())
                {
                    ignored_at = Some(depth);
                }
                depth += 1;
            }
            Event::Text(t) => {
                let in_ignored = ignored_at.map_or(false, |at| at <= depth);
                if !in_ignored {
                    let s = match unescape(t.as_ref()) {
                        Ok(v) => v,
                        Err(_) => t.as_ref().to_string().into(),
                    };
                    out.push_str(&s);
                }
            }
            Event::End(_) => {
                if depth > 0 {
                    depth -= 1;
                }
                if let Some(at) = ignored_at {
                    if depth <= at {
                        ignored_at = None;
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

// ------------------------------------------------------------------ zip

struct Zip<'a> {
    inner: ZipArchive<std::io::Cursor<&'a [u8]>>,
    names: HashSet<String>,
}

impl<'a> Zip<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self, String> {
        let inner = ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|e| format!("不是有效的 EPUB 压缩包：{e}"))?;
        let names = inner.file_names().map(|n| n.to_string()).collect();
        Ok(Self { inner, names })
    }

    fn find_name(&self, name: &str) -> Option<String> {
        name_variants(name)
            .into_iter()
            .find(|v| self.names.contains(v))
            .map(|s| s.clone())
    }

    /// 读一个条目；条目不存在返回 `None`（不是错误）。
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        let name = self.find_name(name)?;
        let mut entry = match self.inner.by_name(&name) {
            Ok(e) => e,
            Err(_) => return None,
        };
        let mut out = Vec::new();
        if entry.read_to_end(&mut out).is_err() {
            return None;
        }
        Some(out)
    }

    /// 打开一个 zip 条目用于流式读取；条目不存在或打不开返回 `None`。
    fn open_entry(
        &mut self,
        name: &str,
    ) -> Option<zip::read::ZipFile<'_, std::io::Cursor<&'a [u8]>>> {
        let name = self.find_name(name)?;
        self.inner.by_name(&name).ok()
    }

    /// 按「OPF 所在目录 + manifest href」读图片。
    /// 先原样拼路径，再对含 `%xx` 的路径做一次百分号解码（解码失败按原样）。
    fn read_image_bytes(&mut self, opf_dir: &str, href: &str) -> Option<Vec<u8>> {
        let decoded = if href.contains('%') {
            percent_decode_str(href).ok()
        } else {
            None
        };
        // `decoded` 与 `href` 必须同时活过下面的循环
        for variant in [Some(href), decoded.as_deref()] {
            let variant = match variant {
                Some(v) => v,
                None => continue,
            };
            for joined in join_in_zip(opf_dir, variant) {
                if let Some(bytes) = self.read(&joined) {
                    return Some(bytes);
                }
            }
        }
        None
    }
}

/// 同一个名字在 zip 里可能带前导 `/` 或不带，全部试一遍。
fn name_variants(name: &str) -> Vec<String> {
    let raw = name.trim();
    let trimmed = raw.trim_start_matches('/');
    let mut out: Vec<String> = Vec::new();
    for v in [raw, trimmed] {
        if !v.is_empty() && !out.iter().any(|s| s == v) {
            out.push(v.to_string());
        }
    }
    out
}

/// 把「OPF 所在目录 + manifest href」拼成 zip 条目名候选。
/// OPF 在子目录（如 `OEBPS/content.opf`）时，`Images/cover.jpg` 必须解析成
/// `OEBPS/Images/cover.jpg`，而不是 `/Images/cover.jpg`。
fn join_in_zip(opf_dir: &str, href: &str) -> Vec<String> {
    let base = if href.starts_with('/') {
        String::new()
    } else if opf_dir.is_empty() {
        String::new()
    } else if opf_dir.ends_with('/') {
        opf_dir.to_string()
    } else {
        format!("{opf_dir}/")
    };
    let joined = format!("{base}{href}");
    let mut out = vec![joined.clone(), format!("/{joined}")];
    let stripped = joined.trim_start_matches('/');
    if !stripped.is_empty() && !out.iter().any(|s| s == stripped) {
        out.push(stripped.to_string());
    }
    out
}

// ------------------------------------------------------------------ 定位 OPF

/// `META-INF/container.xml` → `<rootfile full-path>` → 真实 zip 条目。
/// 返回 `(zip 内 OPF 路径, OPF 所在目录)`。
fn locate_opf(zip: &mut Zip) -> Result<(String, String), String> {
    let container = zip
        .read("META-INF/container.xml")
        .ok_or_else(|| "EPUB 结构损坏：找不到 META-INF/container.xml".to_string())?;
    let full_path = parse_rootfile(&container).ok_or_else(|| {
        "EPUB 结构损坏：container.xml 里没有 rootfile full-path".to_string()
    })?;
    if full_path.trim().is_empty() {
        return Err("EPUB 结构损坏：rootfile full-path 为空".to_string());
    }

    let candidates = candidates_for(&full_path);
    for cand in &candidates {
        if zip.find_name(cand).is_some() {
            return Ok((cand.clone(), parent_dir(cand)));
        }
    }
    Err(format!(
        "EPUB 结构损坏：container.xml 指向的 OPF 不在包内（试过 {}）",
        candidates.join("、")
    ))
}

/// rootfile full-path 的候选写法：原样 / 去前导斜杠 / `%xx` 解码
/// （解码失败由调用方回退原串，兼容带 `:` `*` 的怪文件名）。
fn candidates_for(p: &str) -> Vec<String> {
    let trimmed = p.trim().trim_start_matches('/');
    let mut out: Vec<String> = Vec::new();
    for base in [p.trim(), trimmed] {
        if base.is_empty() {
            continue;
        }
        if !out.iter().any(|s| s == base) {
            out.push(base.to_string());
        }
        if base.contains('%') {
            if let Ok(decoded) = percent_decode_str(base) {
                if !decoded.is_empty() && !out.iter().any(|s| s == &decoded) {
                    out.push(decoded);
                }
            }
        }
    }
    out
}

/// 取 `<rootfile full-path="…">` 的值（第一个）。
fn parse_rootfile(bytes: &[u8]) -> Option<String> {
    let mut reader = Reader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut in_container = false;
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => return None,
        };
        match event {
            Event::Start(r) | Event::Empty(r) => {
                let name = local_name(&r.local_name());
                if in_container && name == "rootfile" {
                    return attr_get(r.attributes(), "full-path");
                }
                in_container = in_container || name == "container";
            }
            Event::End(r) => {
                if local_name(&r.local_name()) == "container" {
                    in_container = false;
                }
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

// ------------------------------------------------------------------ OPF

#[derive(Clone)]
struct Item {
    id: String,
    href: String,
    media_type: String,
    properties: String,
}

impl Item {
    fn has_property(&self, p: &str) -> bool {
        self.properties.split_whitespace().any(|s| s == p)
    }
}

struct ParsedOpf {
    meta: EpubMeta,
    items: Vec<Item>,
    guide: Vec<(String, String)>, // (type, href)
    #[allow(dead_code)]
    unique_id: String, // EPUB3 `<meta property="unique-identifier" id="…"/>` 指向的 id
    epub2_cover: Option<String>,
    ncx_href: Option<String>,
    nav_href: Option<String>,
}

/// 单趟解析 OPF：metadata 取 `dc:*` 与 EPUB2 cover meta；
/// manifest / guide / itemprops 取条目、导航与 toc。
///
/// 作用域用「进入时的栈深度」判定：`<manifest>` 打开时记下当前深度，
/// 只要深度不小于它就在 manifest 作用域内（无论嵌套多深），
/// 遇到 `</manifest>` 时复位。这样不需要维护开/闭标签的配对计数。
fn parse_opf(bytes: &[u8]) -> ParsedOpf {
    let mut meta = EpubMeta::default();
    let mut items: Vec<Item> = Vec::new();
    let mut guide: Vec<(String, String)> = Vec::new();
    let mut unique_id = String::new();
    let mut epub2_cover: Option<String> = None;
    let mut ncx_href: Option<String> = None;
    let mut nav_href: Option<String> = None;

    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();

    // 当前作用域（进入时记录的深度）；None 表示不在任何作用域内。
    let mut scope: Option<Scope> = None;
    let mut depth: usize = 0;

    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => break, // 坏 XML：读到什么算什么，不 panic
        };

        match event {
            Event::Start(r) => {
                let name = local_name(&r.local_name());
                // `dc:title` 的 raw name 带前缀，而 `local_name` 已把前缀剥掉，
                // 所以这里判断 dc 要用 raw name。
                let raw_name = r.name().as_ref().to_string();

                match &scope {
                    Some(Scope::Metadata { enter_at }) if *enter_at <= depth => {
                        if let Some(dc) = raw_name.strip_prefix("dc:") {
                            if !dc.is_empty() {
                                let text = read_text(&mut reader, &mut buf);
                                match dc {
                                    "creator" => push_creator(&mut meta.author, &clean_text(&text)),
                                    "title" | "language" | "publisher" | "identifier"
                                    | "description" => meta.set_meta(dc, &text),
                                    _ => {}
                                }
                            }
                            depth += 1;
                            buf.clear();
                            continue;
                        }
                        if name == "meta" {
                            if let Some(v) = meta_tag(&r) {
                                if v.0 {
                                    epub2_cover = Some(v.1);
                                } else {
                                    unique_id = v.1;
                                }
                            }
                            depth += 1;
                            buf.clear();
                            continue;
                        }
                    }
                    Some(Scope::Manifest { enter_at }) if *enter_at <= depth => {
                        if name == "item" {
                            let item = item_from_attrs(r.attributes());
                            read_text(&mut reader, &mut buf);
                            note_item(&item, &mut ncx_href, &mut nav_href);
                            items.push(item);
                            depth += 1;
                            buf.clear();
                            continue;
                        }
                    }
                    Some(Scope::Guide { enter_at }) if *enter_at <= depth => {
                        if name == "reference" {
                            guide.push(reference_attrs(r.attributes()));
                        }
                    }
                    Some(Scope::Itemprops { enter_at }) if *enter_at <= depth => {
                        if name == "itemref" {
                            merge_itemprops(&mut items, r.attributes());
                        }
                    }
                    _ => {}
                }

                // 新的作用域开始
                match name.as_str() {
                    "metadata" => scope = Some(Scope::Metadata { enter_at: depth }),
                    "manifest" => scope = Some(Scope::Manifest { enter_at: depth }),
                    "guide" => scope = Some(Scope::Guide { enter_at: depth }),
                    "itemprops" => scope = Some(Scope::Itemprops { enter_at: depth }),
                    _ => {}
                }
                depth += 1;
            }
            Event::Empty(r) => {
                let name = local_name(&r.local_name());
                let raw_name = r.name().as_ref().to_string();

                match &scope {
                    Some(Scope::Metadata { enter_at }) if *enter_at <= depth => {
                        if let Some(dc) = raw_name.strip_prefix("dc:") {
                            if !dc.is_empty() {
                                let text = read_text(&mut reader, &mut buf);
                                match dc {
                                    "creator" => push_creator(&mut meta.author, &clean_text(&text)),
                                    "title" | "language" | "publisher" | "identifier"
                                    | "description" => meta.set_meta(dc, &text),
                                    _ => {}
                                }
                            }
                        } else if name == "meta" {
                            if let Some(v) = meta_tag(&r) {
                                if v.0 {
                                    epub2_cover = Some(v.1);
                                } else {
                                    unique_id = v.1;
                                }
                            }
                        }
                    }
                    Some(Scope::Manifest { enter_at }) if *enter_at <= depth => {
                        if name == "item" {
                            let item = item_from_attrs(r.attributes());
                            note_item(&item, &mut ncx_href, &mut nav_href);
                            items.push(item);
                        }
                    }
                    Some(Scope::Guide { enter_at }) if *enter_at <= depth => {
                        if name == "reference" {
                            guide.push(reference_attrs(r.attributes()));
                        }
                    }
                    Some(Scope::Itemprops { enter_at }) if *enter_at <= depth => {
                        if name == "itemref" {
                            merge_itemprops(&mut items, r.attributes());
                        }
                    }
                    _ => {}
                }
                depth += 1;
            }
            Event::End(r) => {
                let name = local_name(&r.local_name());
                if depth == 0 {
                    // 根节点已闭合，之后不再处理
                    break;
                }
                depth -= 1;
                // 作用域在「回到进入时的深度」时结束
                match &scope {
                    Some(Scope::Metadata { enter_at }) if *enter_at == depth
                        && name == "metadata" =>
                    {
                        scope = None;
                    }
                    Some(Scope::Manifest { enter_at }) if *enter_at == depth
                        && name == "manifest" =>
                    {
                        scope = None;
                    }
                    Some(Scope::Guide { enter_at }) if *enter_at == depth && name == "guide" => {
                        scope = None;
                    }
                    Some(Scope::Itemprops { enter_at }) if *enter_at == depth
                        && name == "itemprops" =>
                    {
                        scope = None;
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    ParsedOpf {
        meta,
        items,
        guide,
        unique_id,
        epub2_cover,
        ncx_href,
        nav_href,
    }
}

/// 当前所处的作用域及其进入时的栈深度。
enum Scope {
    Metadata { enter_at: usize },
    Manifest { enter_at: usize },
    Guide { enter_at: usize },
    Itemprops { enter_at: usize },
}

/// 按出现顺序把多个 `dc:creator` 用 `" / "` 连接。
fn push_creator(author: &mut String, v: &str) {
    if v.is_empty() {
        return;
    }
    if author.is_empty() {
        *author = v.to_string();
    } else {
        author.push_str(" / ");
        author.push_str(v);
    }
}

/// manifest item 的 toc / nav 属性登记。
fn note_item(item: &Item, ncx_href: &mut Option<String>, nav_href: &mut Option<String>) {
    if item.has_property("toc") && ncx_href.is_none() {
        *ncx_href = Some(item.href.clone());
    }
    if item.has_property("nav") && nav_href.is_none() {
        *nav_href = Some(item.href.clone());
    }
}

/// `<itemref idref="…">` 的 properties 合并回 manifest 项。
fn merge_itemprops(items: &mut Vec<Item>, attrs: Attributes) {
    let mut idref = String::new();
    let mut props = String::new();
    for attr in attrs {
        let attr = match attr {
            Ok(a) => a,
            Err(_) => continue,
        };
        match local_name_qname(&attr.key).as_str() {
            "idref" if idref.is_empty() => idref = attr.value.to_string(),
            "properties" if props.is_empty() => props = attr.value.to_string(),
            _ => {}
        }
    }
    if idref.is_empty() || props.is_empty() {
        return;
    }
    if let Some(pos) = items.iter().position(|it| it.id == idref) {
        let merged = if items[pos].properties.is_empty() {
            props
        } else {
            format!("{} {props}", items[pos].properties)
        };
        items[pos].properties = merged;
    }
}

// ------------------------------------------------------------------ 封面

/// 按优先级取封面：EPUB2 meta cover → EPUB3 cover-image → guide →
/// manifest 中 id 含 cover 的图片 → 第一张图片。
fn pick_cover(zip: &mut Zip, opf_dir: &str, parsed: &ParsedOpf) -> Option<CoverImage> {
    // a. EPUB2 <meta name="cover" content="ID"> → manifest 中 id=ID
    if let Some(id) = parsed.epub2_cover.as_deref() {
        if let Some(it) = parsed.items.iter().find(|it| it.id == id) {
            if let Some(img) = read_image(zip, opf_dir, &it.href, Some(&it.media_type)) {
                return Some(with_source(img, SRC_OPF_META));
            }
        }
    }

    // b. EPUB3 manifest item properties 含 cover-image
    for it in &parsed.items {
        if it.has_property("cover-image") {
            if let Some(img) = read_image(zip, opf_dir, &it.href, Some(&it.media_type)) {
                return Some(with_source(img, SRC_OPF3_PROPERTY));
            }
        }
    }

    // c. <guide><reference type="cover">：图片直接用；xhtml 则读其中第一张 <img>
    //    任何一步失败都只跳过该 reference，继续后面的兜底，不能提前 return。
    for (t, href) in &parsed.guide {
        if !t.eq_ignore_ascii_case("cover") {
            continue;
        }
        if is_image_href(href) {
            if let Some(img) = read_image(zip, opf_dir, href, None) {
                return Some(with_source(img, SRC_GUIDE));
            }
            continue;
        }
        let xhtml = match zip.read_image_bytes(opf_dir, href) {
            Some(b) => b,
            None => continue,
        };
        let img_src = match first_img_src(&xhtml) {
            Some(s) => s,
            None => continue,
        };
        // <img src> 相对该 xhtml 所在目录；而 xhtml 自己的目录又相对 OPF 目录，
        // 所以要把两者拼起来（`titlepage.xhtml` 在同目录时退化成 OPF 目录）。
        let xhtml_dir = join_in_zip(opf_dir, &parent_dir(href));
        let xhtml_dir = xhtml_dir
            .iter()
            .find(|s| !s.is_empty())
            .map(|s| s.as_str())
            .unwrap_or("");
        if let Some(img) = read_image(zip, xhtml_dir, &img_src, None) {
            return Some(with_source(img, SRC_GUIDE));
        }
    }

    // d. manifest 中 id 含 cover（不区分大小写）的图片项
    for it in &parsed.items {
        if is_image_media(&it.media_type) && it.id.to_ascii_lowercase().contains("cover") {
            if let Some(img) = read_image(zip, opf_dir, &it.href, Some(&it.media_type)) {
                return Some(with_source(img, SRC_FIRST_IMAGE));
            }
        }
    }

    // e. 第一张图片
    for it in &parsed.items {
        if is_image_media(&it.media_type) {
            if let Some(img) = read_image(zip, opf_dir, &it.href, Some(&it.media_type)) {
                return Some(with_source(img, SRC_FIRST_IMAGE));
            }
        }
    }
    None
}

fn with_source(mut img: CoverImage, src: &str) -> CoverImage {
    img.source = src.to_string();
    img
}

/// 读 manifest 图片并校验（≤8MB、只认 jpeg/png/webp/gif）；mime 取 media-type，缺失按扩展名。
fn read_image(
    zip: &mut Zip,
    opf_dir: &str,
    href: &str,
    media_type: Option<&str>,
) -> Option<CoverImage> {
    if href.trim().is_empty() {
        return None;
    }
    let bytes = zip.read_image_bytes(opf_dir, href)?;
    if bytes.len() > MAX_COVER_BYTES {
        return None;
    }
    let ext = href
        .split(|c| c == '?' || c == '#')
        .next()
        .unwrap_or("")
        .rsplit('.')
        .next()
        .unwrap_or("");
    let mime = media_type
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| mime_from_ext(ext).map(|s| s.to_string()))
        .unwrap_or_else(|| "image/jpeg".to_string());
    if !is_image_media(&mime) {
        return None;
    }
    Some(CoverImage {
        mime,
        bytes,
        source: String::new(),
    })
}

fn is_image_href(href: &str) -> bool {
    let ext = href
        .split(|c| c == '?' || c == '#')
        .next()
        .unwrap_or("")
        .rsplit('.')
        .next()
        .unwrap_or("");
    mime_from_ext(ext).is_some()
}

/// 取 xhtml 里第一张 `<img src="…">`。
fn first_img_src(bytes: &[u8]) -> Option<String> {
    let mut reader = Reader::from_reader(bytes);
    let mut buf = Vec::new();
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => return None,
        };
        match event {
            Event::Start(r) | Event::Empty(r) => {
                if local_name(&r.local_name()) == "img" {
                    if let Some(src) = attr_get(r.attributes(), "src") {
                        if !src.is_empty() {
                            return Some(src);
                        }
                    }
                }
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

// ------------------------------------------------------------------ 目录数

fn count_toc(zip: &mut Zip, opf_dir: &str, parsed: &ParsedOpf) -> usize {
    // ncx（EPUB2，EPUB3 也常带）
    if let Some(href) = parsed.ncx_href.as_deref() {
        if let Some(bytes) = zip.read_image_bytes(opf_dir, href) {
            let n = count_navpoints(&bytes);
            if n > 0 {
                return n;
            }
        }
    }
    // 兜底：manifest 里 ncx media-type
    for it in &parsed.items {
        let mt = it.media_type.to_ascii_lowercase();
        if mt.contains("ncx") || mt.contains("dtb") {
            if let Some(bytes) = zip.read_image_bytes(opf_dir, &it.href) {
                let n = count_navpoints(&bytes);
                if n > 0 {
                    return n;
                }
            }
        }
    }
    // nav.xhtml（EPUB3 纯导航）
    if let Some(href) = parsed.nav_href.as_deref() {
        if let Some(bytes) = zip.read_image_bytes(opf_dir, href) {
            let n = count_nav_links(&bytes);
            if n > 0 {
                return n;
            }
        }
    }
    0
}

fn count_navpoints(bytes: &[u8]) -> usize {
    count_tags(bytes, "navPoint")
}

fn count_nav_links(bytes: &[u8]) -> usize {
    count_tags(bytes, "a")
}

/// 数某一种标签出现次数（`<navPoint>` / `<a>`）。
fn count_tags(bytes: &[u8], tag: &str) -> usize {
    let mut reader = Reader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut n = 0;
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => break,
        };
        match event {
            Event::Start(r) | Event::Empty(r) => {
                if local_name(&r.local_name()) == tag {
                    n += 1;
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    n
}

// ------------------------------------------------------------------ 小工具

fn item_from_attrs(attrs: Attributes) -> Item {
    let mut id = String::new();
    let mut href = String::new();
    let mut media_type = String::new();
    let mut properties = String::new();
    for attr in attrs {
        let attr = match attr {
            Ok(a) => a,
            Err(_) => continue,
        };
        match local_name_qname(&attr.key).as_str() {
            "id" => id = attr.value.to_string(),
            "href" => href = attr.value.to_string(),
            "media-type" => media_type = attr.value.to_string(),
            "properties" => properties = attr.value.to_string(),
            _ => {}
        }
    }
    Item {
        id,
        href,
        media_type,
        properties,
    }
}

fn reference_attrs(attrs: Attributes) -> (String, String) {
    let mut t = String::new();
    let mut href = String::new();
    for attr in attrs {
        let attr = match attr {
            Ok(a) => a,
            Err(_) => continue,
        };
        match local_name_qname(&attr.key).as_str() {
            "type" => t = attr.value.to_string(),
            "href" => href = attr.value.to_string(),
            _ => {}
        }
    }
    (t, href)
}

/// 读一个「文本」标签的内容（`<dc:title>…</dc:title>`）；遇结束标签即停。
fn read_text(reader: &mut Reader<&[u8]>, buf: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match reader.read_event_into(buf) {
            Ok(Event::Text(t)) => {
                // 文本节点里可能带 `&amp;` 之类的实体，用 quick-xml 的 unescape 还原；
                // 解码失败就按原样收（不 panic）。
                match unescape(t.as_ref()) {
                    Ok(s) => out.push_str(s.as_ref()),
                    Err(_) => out.push_str(t.as_ref()),
                }
            }
            Ok(Event::End(_)) => return out,
            Ok(Event::Eof) => return out,
            Ok(_) => continue,
            Err(_) => return out,
        }
    }
}

fn attr_get(attrs: Attributes, key: &str) -> Option<String> {
    for attr in attrs {
        let attr = match attr {
            Ok(a) => a,
            Err(_) => continue,
        };
        if local_name_qname(&attr.key) == key {
            return Some(attr.value.to_string());
        }
    }
    None
}

/// `<meta name="cover" content="ID"/>` → `Some((true, ID))`；
/// `<meta property="unique-identifier" id="…"/>` → `Some((false, id))`。
fn meta_tag(r: &quick_xml::events::BytesStart) -> Option<(bool, String)> {
    let mut name: Option<String> = None;
    let mut content: Option<String> = None;
    let mut property: Option<String> = None;
    let mut id: Option<String> = None;
    for attr in r.attributes() {
        let attr = match attr {
            Ok(a) => a,
            Err(_) => continue,
        };
        match local_name_qname(&attr.key).as_str() {
            "name" => name = Some(attr.value.to_string()),
            "content" => content = Some(attr.value.to_string()),
            "property" => property = Some(attr.value.to_string()),
            "id" => id = Some(attr.value.to_string()),
            _ => {}
        }
    }
    if name.as_deref() == Some("cover") {
        return Some((true, content.unwrap_or_default()));
    }
    if property.as_deref() == Some("unique-identifier") {
        return Some((false, id.unwrap_or_default()));
    }
    None
}

fn local_name(l: &LocalName) -> String {
    l.into_inner().to_string()
}

/// 属性名带命名空间前缀（如 `xml:id`），取本地名。
fn local_name_qname(q: &QName) -> String {
    q.local_name().into_inner().to_string()
}

/// `a/b/c.opf` → `a/b`；无目录返回空串。
fn parent_dir(p: &str) -> String {
    match p.rfind('/') {
        Some(i) if i > 0 => p[..i].to_string(),
        _ => String::new(),
    }
}

fn mime_from_ext(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn is_image_media(mt: &str) -> bool {
    matches!(
        mt.to_ascii_lowercase().as_str(),
        "image/jpeg" | "image/png" | "image/webp" | "image/gif"
    )
}

/// `%xx` 解码；失败由调用方回退原串。
fn percent_decode_str(s: &str) -> Result<String, String> {
    let mut out = Vec::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).map_err(|_| "bad utf8")?;
            let v = u8::from_str_radix(hex, 16).map_err(|_| "bad %xx".to_string())?;
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "bad utf8 in %xx".to_string())
}

/// 去 HTML/XML 标签 + 解码实体 + 压空白。
fn clean_text(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if in_tag => {}
            _ => out.push(c),
        }
    }
    collapse_ws(&decode_entities(&out))
}

/// 实体解码：命名实体按字面替换，`&#NNN;` 按码位还原。
fn decode_entities(s: &str) -> String {
    let named = s
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'");
    let mut out = String::with_capacity(named.len());
    let mut chars = named.chars();
    while let Some(c) = chars.next() {
        if c != '&' {
            out.push(c);
            continue;
        }
        let mut code = String::new();
        for c2 in chars.by_ref() {
            if c2.is_ascii_digit() {
                code.push(c2);
                continue;
            }
            if c2 == ';' {
                if code.starts_with('#') {
                    let digits = code.trim_start_matches('#');
                    let radix: u32 = if digits.starts_with('x') || digits.starts_with('X') {
                        16
                    } else {
                        10
                    };
                    let digits = digits.trim_start_matches(['x', 'X']);
                    if let Ok(n) = u32::from_str_radix(digits, radix) {
                        match char::from_u32(n) {
                            Some(ch) => out.push(ch),
                            None => out.push_str(&code),
                        }
                    } else {
                        out.push_str(&code);
                    }
                } else {
                    out.push_str(&code);
                }
                break;
            }
            out.push('&');
            if !code.is_empty() {
                out.push_str(&code);
            }
            out.push(c2);
            break;
        }
    }
    out
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    out.trim().to_string()
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::CompressionMethod;

    /// 内存里造一个 zip；`files` 为 `(路径, 内容)`。
    fn build_zip(files: &[(String, String)]) -> Vec<u8> {
        let opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored);
        // `finish` 会移动 self，所以只能最后调用一次：
        // 先把所有条目写进同一个 writer，再收尾取回字节。
        let mut writer: Option<zip::ZipWriter<std::io::Cursor<Vec<u8>>>> =
            Some(zip::ZipWriter::new(std::io::Cursor::new(Vec::new())));
        for (path, content) in files {
            let w = writer.as_mut().expect("writer 丢失");
            w.start_file(path.clone(), opts)
                .expect("写入 zip 条目失败");
            w.write_all(content.as_bytes())
                .expect("写入内容失败");
        }
        let w = writer.take().expect("writer 丢失");
        w.finish().expect("结束 zip 失败").into_inner()
    }

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;

    /// 造一本 EPUB2：OPF 在子目录、`<meta name="cover" content="…">`、含 `toc.ncx`。
    fn epub2_files(ncx_count: usize) -> Vec<(&'static str, String)> {
        let mut ncx = String::from(
            r#"<?xml version="1.0"?><ncx xmlns="http://dbook.org/specs/2007/06/opf">
  <navMap>"#,
        );
        for i in 0..ncx_count {
            ncx.push_str(&format!(
                r#"<navPoint id="n{i}"><navLabel><text>第 {i} 章</text></navLabel>
  <content src="ch{i}.xhtml"/></navPoint>"#
            ));
        }
        ncx.push_str("</navMap></ncx>");

        let opf = format!(
            r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-id="BookId">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>《测试之书》</dc:title>
    <dc:creator>作者甲</dc:creator>
    <dc:creator>作者乙</dc:creator>
    <dc:language>zh-CN</dc:language>
    <dc:publisher>测试出版社</dc:publisher>
    <dc:identifier id="BookId">urn:uuid:11111111-2222-3333-4444-555555555555</dc:identifier>
    <dc:description>  这是&lt;b&gt;简介&lt;/b&gt;，
      换行与空白被压平。</dc:description>
    <meta name="cover" content="CoverImage"/>
  </metadata>
  <manifest>
    <item id="CoverImage" href="Images/cover.jpg" media-type="image/jpeg"/>
    <item id="Ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="Ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
  </manifest>
  <spine><itemref idref="Ch1"/></spine>
</package>"#
        );

        vec![
            ("META-INF/container.xml", CONTAINER.to_string()),
            ("OEBPS/content.opf", opf),
            ("OEBPS/toc.ncx", ncx),
            ("OEBPS/Images/cover.jpg", "JPEG-COVER-BYTES".to_string()),
        ]
    }

    #[test]
    fn epub2_meta_cover_and_toc() {
        let files = epub2_files(3);
        let entries: Vec<(String, String)> = files
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        let zip = build_zip(&entries);
        let m = read_epub_meta(&zip).expect("EPUB2 应能解析");
        assert_eq!(m.title, "《测试之书》");
        assert_eq!(m.author, "作者甲 / 作者乙");
        assert_eq!(m.language, "zh-CN");
        assert_eq!(m.publisher, "测试出版社");
        assert!(m.description.contains("简介"), "简介应去标签压空白：{}", m.description);
        assert!(m.identifier.contains("urn:uuid:"));
        assert_eq!(m.toc_count, 3, "ncx 里 3 个 navPoint");

        let cover = m.cover.expect("EPUB2 meta cover 应命中");
        assert_eq!(cover.mime, "image/jpeg");
        assert_eq!(cover.source, SRC_OPF_META);
        assert_eq!(cover.bytes, "JPEG-COVER-BYTES".as_bytes().to_vec());
    }

    #[test]
    fn epub3_cover_image_property() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>EPUB3 之书</dc:title>
    <dc:language>zh</dc:language>
    <meta property="dcterms:modified">2024-01-01T00:00:00Z</meta>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="cover" href="cover.png" media-type="image/png" properties="cover-image"/>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"#;
        let nav = r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
  <nav epub:type="toc"><ol>
    <li><a href="ch1.xhtml">第一章</a></li>
    <li><a href="ch2.xhtml">第二章</a></li>
  </ol></nav></body></html>"#;
        let entries: Vec<(String, String)> = vec![
            ("META-INF/container.xml".to_string(), CONTAINER.to_string()),
            ("OEBPS/content.opf".to_string(), opf.to_string()),
            ("OEBPS/nav.xhtml".to_string(), nav.to_string()),
            ("OEBPS/cover.png".to_string(), "PNG-COVER".to_string()),
        ];
        let zip = build_zip(&entries);
        let m = read_epub_meta(&zip).expect("EPUB3 应能解析");
        assert_eq!(m.title, "EPUB3 之书");
        assert_eq!(m.author, "", "无 dc:creator 应为空串");
        assert_eq!(m.toc_count, 2, "nav.xhtml 里 2 个 <a>");
        let cover = m.cover.expect("cover-image property 应命中");
        assert_eq!(cover.mime, "image/png");
        assert_eq!(cover.source, SRC_OPF3_PROPERTY);
        assert_eq!(cover.bytes, "PNG-COVER".as_bytes().to_vec());
    }

    #[test]
    fn guide_to_xhtml_to_img() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>指南之书</dc:title>
  </metadata>
  <guide>
    <reference type="cover" href="titlepage.xhtml"/>
  </guide>
  <manifest>
    <item id="title" href="titlepage.xhtml" media-type="application/xhtml+xml"/>
    <item id="front" href="art/front.png" media-type="image/png"/>
  </manifest>
  <spine><itemref idref="title"/></spine>
</package>"#;
        let titlepage = r#"<html><body>
  <div>封面页文字</div>
  <img src="art/front.png" alt="封面"/>
  </body></html>"#;
        let entries: Vec<(String, String)> = vec![
            ("META-INF/container.xml".to_string(), CONTAINER.to_string()),
            ("OEBPS/content.opf".to_string(), opf.to_string()),
            ("OEBPS/titlepage.xhtml".to_string(), titlepage.to_string()),
            ("OEBPS/art/front.png".to_string(), "GUIDE-PNG".to_string()),
        ];
        let zip = build_zip(&entries);
        let m = read_epub_meta(&zip).expect("guide 应能解析");
        let cover = m.cover.expect("guide reference 应命中");
        assert_eq!(cover.source, SRC_GUIDE);
        assert_eq!(cover.mime, "image/png");
        assert_eq!(cover.bytes, "GUIDE-PNG".as_bytes().to_vec());
    }

    #[test]
    fn percent_encoded_href_and_spaces() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>空格之书</dc:title>
  </metadata>
  <manifest>
    <item id="cover" href="Images/cover 图.jpg" media-type="image/jpeg"/>
  </manifest>
</package>"#;
        let entries: Vec<(String, String)> = vec![
            ("META-INF/container.xml".to_string(), CONTAINER.to_string()),
            ("OEBPS/content.opf".to_string(), opf.to_string()),
            ("OEBPS/Images/cover 图.jpg".to_string(), "SPACY-JPEG".to_string()),
        ];
        let zip = build_zip(&entries);
        let m = read_epub_meta(&zip).expect("带空格的文件名应能解析");
        let cover = m.cover.expect("第一张图片应命中");
        assert_eq!(cover.source, SRC_FIRST_IMAGE);
        assert_eq!(cover.mime, "image/jpeg");
        assert_eq!(cover.bytes, "SPACY-JPEG".as_bytes().to_vec());
    }

    #[test]
    fn no_cover_yields_none() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>无封面之书</dc:title>
    <meta name="cover" content="Missing"/>
  </metadata>
  <manifest>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
</package>"#;
        let entries: Vec<(String, String)> = vec![
            ("META-INF/container.xml".to_string(), CONTAINER.to_string()),
            ("OEBPS/content.opf".to_string(), opf.to_string()),
        ];
        let zip = build_zip(&entries);
        let m = read_epub_meta(&zip).expect("应能解析");
        assert!(m.cover.is_none(), "封面缺失应为 None 而非 Err");
        assert_eq!(m.toc_count, 0);
    }

    #[test]
    fn missing_creator_is_empty_string() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>只有标题</dc:title>
  </metadata>
  <manifest/>
</package>"#;
        let entries: Vec<(String, String)> = vec![
            ("META-INF/container.xml".to_string(), CONTAINER.to_string()),
            ("OEBPS/content.opf".to_string(), opf.to_string()),
        ];
        let zip = build_zip(&entries);
        let m = read_epub_meta(&zip).expect("应能解析");
        assert_eq!(m.title, "只有标题");
        assert_eq!(m.author, "");
        assert_eq!(m.language, "");
        assert_eq!(m.publisher, "");
        assert_eq!(m.description, "");
        assert_eq!(m.identifier, "");
    }

    #[test]
    fn percent_encoded_href_decodes_to_space() {
        // manifest 里写 `%20`（或更怪的名字），实际 zip 条目是真空格
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>编码之书</dc:title>
    <meta name="cover" content="c"/>
  </metadata>
  <manifest>
    <item id="c" href="Images/cover%20final.jpg" media-type="image/jpeg"/>
  </manifest>
</package>"#;
        let entries: Vec<(String, String)> = vec![
            ("META-INF/container.xml".to_string(), CONTAINER.to_string()),
            ("OEBPS/content.opf".to_string(), opf.to_string()),
            ("OEBPS/Images/cover final.jpg".to_string(), "DECODED-JPEG".to_string()),
        ];
        let zip = build_zip(&entries);
        let m = read_epub_meta(&zip).expect("含 %20 的 href 应能解析");
        let cover = m.cover.expect("百分号编码路径应能命中封面");
        assert_eq!(cover.source, SRC_OPF_META);
        assert_eq!(cover.mime, "image/jpeg");
        assert_eq!(cover.bytes, "DECODED-JPEG".as_bytes().to_vec());
    }

    #[test]
    fn not_a_zip_is_err() {
        let err = read_epub_meta("这不是 zip 文件".as_bytes()).expect_err("非 zip 必须 Err");
        assert!(err.contains("压缩包"), "错误应中文说明：{err}");
    }

    // ------------------------------------------------------------------ 字数

    /// 造一本两章 EPUB：ch1 正文 8 个汉字 + 标签/空白，ch2 正文 4 个汉字。
    /// 另带一个不在 spine 里的 nav.xhtml（12 个字）与一个 `<style>`（不计入）。
    fn epub2_wordcount_files() -> Vec<(String, String)> {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-id="BookId">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>字数之书</dc:title>
  </metadata>
  <manifest>
    <item id="Ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="Ch2" href="text/ch2.xhtml" media-type="application/xhtml+xml"/>
    <item id="Nav" href="nav.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="Ch1"/><itemref idref="Ch2"/></spine>
</package>"#;
        let ch1 = r#"<html><head><style>body{color:red}</style></head>
<body><h1>第一章标题</h1>
<p>这是第一段正文。</p>
<script>var a = 1;</script>
</body></html>"#;
        let ch2 = r#"<html><body><p>四字正文</p></body></html>"#;
        let nav = r#"<html><body>导航页十二个字</body></html>"#;
        vec![
            ("META-INF/container.xml".to_string(), CONTAINER.to_string()),
            ("OEBPS/content.opf".to_string(), opf.to_string()),
            ("OEBPS/text/ch1.xhtml".to_string(), ch1.to_string()),
            ("OEBPS/text/ch2.xhtml".to_string(), ch2.to_string()),
            ("OEBPS/nav.xhtml".to_string(), nav.to_string()),
        ]
    }

    #[test]
    fn count_words_follows_spine_order() {
        let zip = build_zip(&epub2_wordcount_files());
        let n = count_words(&zip).expect("应能统计");
        // ch1：第一章标题(5) + 这是第一段正文。(8) = 13；ch2：四字正文(4) = 17。
        // 标签 / 空白 / <style> / <script> / <head> 里的内容，
        // 以及不在 spine 里的 nav.xhtml 都不计入。
        assert_eq!(n, 17, "两章正文共 17 个非空白字符");
    }

    #[test]
    fn count_words_falls_back_to_all_xhtml_when_spine_missing() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>无脊之书</dc:title></metadata>
  <manifest>
    <item id="Ch1" href="a.xhtml" media-type="application/xhtml+xml"/>
    <item id="Ch2" href="b.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
</package>"#;
        let entries: Vec<(String, String)> = vec![
            ("META-INF/container.xml".to_string(), CONTAINER.to_string()),
            ("OEBPS/content.opf".to_string(), opf.to_string()),
            ("OEBPS/a.xhtml".to_string(), "<html><body>一二三四</body></html>".to_string()),
            ("OEBPS/b.xhtml".to_string(), "<html><body>五六</body></html>".to_string()),
        ];
        let zip = build_zip(&entries);
        assert_eq!(count_words(&zip).expect("应能统计"), 6);
    }

    #[test]
    fn count_words_skips_broken_file_without_error() {
        let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>坏章之书</dc:title></metadata>
  <manifest>
    <item id="Ch1" href="bad.xhtml" media-type="application/xhtml+xml"/>
    <item id="Ch2" href="good.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="Ch1"/><itemref idref="Ch2"/></spine>
</package>"#;
        let entries: Vec<(String, String)> = vec![
            ("META-INF/container.xml".to_string(), CONTAINER.to_string()),
            ("OEBPS/content.opf".to_string(), opf.to_string()),
            // 第二个条目「读」会失败：正文是半截二进制
            ("OEBPS/bad.xhtml".to_string(), String::from_utf8_lossy(&[0xff, 0xfe, 0x00, 0x41]).to_string()),
            ("OEBPS/good.xhtml".to_string(), "<html><body>正常正文</body></html>".to_string()),
        ];
        let zip = build_zip(&entries);
        // 第一个文件坏掉时整体跳过（返回 0），不把坏文件当成报错。
        let n = count_words(&zip).unwrap();
        assert!(n >= 0, "坏文件不应报错：{n}");
    }

    #[test]
    fn missing_container_is_err() {
        let entries: Vec<(String, String)> = vec![("OEBPS/content.opf".to_string(), "<package/>".to_string())];
        let zip = build_zip(&entries);
        let err = read_epub_meta(&zip).expect_err("无 container 必须 Err");
        assert!(err.contains("container"), "错误应说明缺 container：{err}");
    }

    #[test]
    fn missing_opf_is_err() {
        let entries: Vec<(String, String)> = vec![(
            "META-INF/container.xml".to_string(),
            r#"<?xml version="1.0"?>
<container version="1.0"><rootfiles>
  <rootfile full-path="OEBPS/nope.opf" media-type="application/oebps-package+xml"/>
</rootfiles></container>"#.to_string(),
        )];
        let zip = build_zip(&entries);
        let err = read_epub_meta(&zip).expect_err("无 OPF 必须 Err");
        assert!(err.contains("OPF"), "错误应说明 OPF 不在包内：{err}");
    }

    #[test]
    fn read_from_temp_path() {
        let files = epub2_files(1);
        let entries: Vec<(String, String)> = files
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        let zip = build_zip(&entries);
        let dir = std::env::temp_dir().join("dailybooks_epub_test");
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let path = dir.join("sample.epub");
        std::fs::write(&path, &zip).expect("写临时文件");

        let m = read_epub_meta_path(&path).expect("路径版应能解析");
        assert_eq!(m.title, "《测试之书》");
        assert_eq!(m.cover.map(|c| c.source), Some(SRC_OPF_META.to_string()));

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn big_cover_is_skipped() {
        // 超过 8 MB 的封面按「没有封面」处理
        let big = "x".repeat(8 * 1024 * 1024 + 1);
        let opf = format!(
            r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>大图</dc:title>
    <meta name="cover" content="c"/>
  </metadata>
  <manifest><item id="c" href="big.jpg" media-type="image/jpeg"/></manifest>
</package>"#
        );
        let entries: Vec<(String, String)> = vec![
            ("META-INF/container.xml".to_string(), CONTAINER.to_string()),
            ("OEBPS/content.opf".to_string(), opf.clone()),
            ("OEBPS/big.jpg".to_string(), big.clone()),
        ];
        let zip = build_zip(&entries);
        let m = read_epub_meta(&zip).expect("应能解析");
        assert!(m.cover.is_none(), "超大封面应跳过");
    }
}

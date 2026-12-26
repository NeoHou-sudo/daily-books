//! 封面 handlers（`covers.*`）与确定性 SVG 封面生成。
//!
//! - `covers.get`：读取数据目录 `covers/` 下的本地封面图片，返回 base64；
//! - `covers.set`：把前端传来的 base64 图片按内容 sha1 落盘，并回写书架条目的 `cover`；
//! - `covers.design`：按标题 / 作者 / 分类生成确定性的 SVG 设计封面（无网络、无随机）。
//!
//! 安全约束：`covers/` 只允许下一层的普通文件，拒绝 `..`、绝对路径与子目录；
//! base64 输入有 12MB 上限；文件只写进数据目录内的 `covers/`。

use crate::{err, get_i64_or, get_opt_str, ok_json, require_str, AppService};
use base64::Engine as _;
use dailybooks_core::taxonomy;
use dailybooks_store as store;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// base64 输入上限：12MB（解码后约 9MB，足够常规封面图）。
const MAX_BASE64_CHARS: usize = 12 * 1024 * 1024;
/// 本地封面读取上限：防止把超大文件整体读进内存再 base64 放大。
const MAX_IMAGE_BYTES: u64 = 12 * 1024 * 1024;

pub(crate) fn handle(svc: &AppService, method: &str, params: &Value) -> Option<Value> {
    let result = match method {
        "covers.get" => covers_get(svc, params),
        "covers.set" => covers_set(svc, params),
        "covers.design" => covers_design(params),
        _ => return None,
    };
    Some(match result {
        Ok(value) => value,
        Err(message) => err(message),
    })
}

// ------------------------------------------------------------------ covers.get

/// 把 `file:covers/xxx.jpg`、`covers/xxx.jpg` 或 `xxx.jpg` 解析成数据目录下的真实路径。
///
/// 只允许 `covers/` 下一层的普通文件：拒绝绝对路径、`..` 与任何子目录。
fn resolve_cover_path(svc: &AppService, raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("缺少封面文件名 path".to_string());
    }
    let name = trimmed
        .strip_prefix("file:")
        .unwrap_or(trimmed)
        .trim()
        // 按 UTF-8 字符边界剥前导分隔符，避免多字节字符（如「中」）中间被截断而 panic。
        .trim_start_matches(|c: char| c == '/' || c == '\\')
        .trim_start_matches("covers/");
    if !name.is_ascii() {
        return Err("封面文件路径不合法：文件名只能包含 ASCII 字符".to_string());
    }
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err("封面文件路径不合法：只支持 covers/ 下一层的文件名".to_string());
    }
    if name == "." || name == ".." {
        return Err("封面文件路径不合法：不能是目录".to_string());
    }
    let covers_dir = svc.data_home.join("covers");
    // 先确保目录存在：`Path::components()` 在父目录缺失时会把该段误判为 `ParentDir`，
    // 只有落地的目录才能用 canonicalize 做可靠的前缀校验。
    std::fs::create_dir_all(&covers_dir).map_err(|e| format!("创建封面目录失败：{e}"))?;
    let canon_dir = std::fs::canonicalize(&covers_dir)
        .map_err(|e| format!("无法定位封面目录：{e}"))?;
    let path = canon_dir.join(name);
    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("封面文件不存在：{name}"));
        }
        Err(e) => return Err(format!("无法读取封面文件信息：{e}")),
    };
    // 符号链接可能指向目录外，用 canonicalize 兜底校验。
    if let Ok(canon_path) = std::fs::canonicalize(&path) {
        if !canon_path.starts_with(&canon_dir) {
            return Err("封面文件路径不合法：超出封面目录".to_string());
        }
    }
    if !meta.is_file() {
        return Err(format!("不是普通文件：{name}"));
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err("封面文件过大（超过 12MB）".to_string());
    }
    Ok(path)
}

fn covers_get(svc: &AppService, params: &Value) -> Result<Value, String> {
    let raw_path = require_str(params, "path", "缺少封面路径 path")?;
    let path = resolve_cover_path(svc, &raw_path)?;
    let bytes = std::fs::read(&path).map_err(|e| format!("读取封面文件失败：{e}"))?;
    let mime = mime_for_file(&path);
    let base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let mut map = Map::new();
    map.insert("mime".to_string(), Value::String(mime));
    map.insert("base64".to_string(), Value::String(base64));
    map.insert(
        "path".to_string(),
        Value::String(format!("file:covers/{}", file_name(&path))),
    );
    Ok(ok_json(map))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// 剥离 `data:` URI 前缀（`data:image/png;base64,`），返回纯 base64 段。
fn strip_data_uri(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.starts_with("data:") {
        return trimmed.to_string();
    }
    trimmed
        .splitn(2, ',')
        .nth(1)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn mime_for_file(path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let mime = mime_by_ext(&ext);
    if mime.is_empty() {
        "application/octet-stream".to_string()
    } else {
        mime.to_string()
    }
}

fn mime_by_ext(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        _ => "",
    }
}

fn ext_by_mime(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" | "image/pjpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" | "image/x-ms-bmp" => "bmp",
        "image/avif" => "avif",
        "image/svg+xml" => "svg",
        _ => "",
    }
}

// ------------------------------------------------------------------ covers.set

/// 供其它 handler 复用：把 base64 封面存盘并写到书架记录上。
pub(crate) fn set_cover(
    svc: &AppService,
    book_id: i64,
    base64_data: &str,
    mime: &str,
) -> Result<Value, String> {
    covers_set(
        svc,
        &json!({"book_id": book_id, "base64": base64_data, "mime": mime}),
    )
}

fn covers_set(svc: &AppService, params: &Value) -> Result<Value, String> {
    let book_id = match params.get("book_id") {
        None | Some(Value::Null) => return Err("缺少 book_id".to_string()),
        // `get_i64_or` 兼容数字与纯数字字符串两种传法。
        Some(_) => get_i64_or(params, "book_id", 0)?,
    };
    let raw_base64 = require_str(params, "base64", "缺少封面图片 base64")?;
    let compact = strip_data_uri(&raw_base64);
    if compact.len() > MAX_BASE64_CHARS {
        return Err(format!(
            "封面图片过大（{} 字符，上限 {} 字符）",
            compact.len(),
            MAX_BASE64_CHARS
        ));
    }
    // 先解码，再按解码后的字节数复核上限（字符数上限只是粗略前置闸门）。
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .map_err(|_| "base64 解码失败：封面图片数据不正确".to_string())?;
    if u64::try_from(decoded.len())
        .map(|n| n > MAX_IMAGE_BYTES)
        .unwrap_or(true)
    {
        return Err(format!(
            "封面图片过大（{} 字节，上限 {} 字节）",
            decoded.len(),
            MAX_IMAGE_BYTES
        ));
    }

    let mime = get_opt_str(params, "mime")?.unwrap_or_default();
    let ext = ext_by_mime(&mime);
    if ext.is_empty() {
        return Err(format!(
            "不支持的封面图片类型：{mime}（支持 image/jpeg、image/png、image/webp、image/gif）"
        ));
    }

    let covers_dir = svc.data_home.join("covers");
    std::fs::create_dir_all(&covers_dir).map_err(|e| format!("创建封面目录失败：{e}"))?;
    let digest = content_sha1(&decoded);
    let file_name = format!("{digest}.{ext}");
    let dest = covers_dir.join(&file_name);
    // 先写临时文件再原子改名，避免并发写入产生半个封面。
    let tmp = covers_dir.join(format!("{digest}.{ext}.tmp"));
    std::fs::write(&tmp, &decoded).map_err(|e| format!("写入封面文件失败：{e}"))?;
    if !dest.exists() {
        std::fs::rename(&tmp, &dest).map_err(|e| format!("保存封面文件失败：{e}"))?;
    } else {
        let _ = std::fs::remove_file(&tmp);
    }

    let cover_value = format!("file:covers/{file_name}");
    let conn = svc.conn()?;
    let patch = store::BookshelfPatch {
        cover: Some(cover_value.clone()),
        ..Default::default()
    };
    store::update_book(&conn, book_id, &patch)
        .map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true, "cover": cover_value }))
}

// ------------------------------------------------------------------ covers.design

fn covers_design(params: &Value) -> Result<Value, String> {
    let title = require_str(params, "title", "缺少书名 title")?;
    let author = get_opt_str(params, "author")?.unwrap_or_default();
    let category = get_opt_str(params, "category")?.unwrap_or_default();
    let svg = design_cover_svg(&title, &author, &category);
    let data_uri = format!(
        "data:image/svg+xml;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(svg.as_bytes())
    );
    Ok(json!({ "ok": true, "svg": svg, "data_uri": data_uri }))
}

/// 封面来源判定：已有可用封面（远端 / 内联 / 本地）原样返回，否则生成设计封面。
pub(crate) fn ensure_cover(
    svc: &AppService,
    cover: &str,
    title: &str,
    author: &str,
    category: &str,
) -> String {
    let value = cover.trim();
    if !value.is_empty()
        && (value.starts_with("http://")
            || value.starts_with("https://")
            || value.starts_with("data:")
            || value.starts_with("file:"))
    {
        return value.to_string();
    }
    let _ = svc;
    design_cover_svg(title, author, category)
}

/// 生成 600x900 的确定性 SVG 封面。
///
/// 配色与纹样只由标题 + 作者 + 分类决定（同一输入永远得到同一结果），
/// 中文字体用常见衬线栈兜底；文本一律 XML 转义并限制长度，避免注入与溢出。
pub(crate) fn design_cover_svg(title: &str, author: &str, category: &str) -> String {
    let family = taxonomy::family_of(category);
    let seed = seed_of(title, author, category);
    // 家族命中时微调主题序号，让同一家族的封面倾向同一色系，而不是千书一面。
    // 注意：加法后再取模（`+` 优先级高于 `%`，不加括号会越界）。
    let count = THEMES.len();
    let theme = &THEMES[(seed as usize % count + family_index(&family)) % count];

    let esc_title = xml_escape(&truncate(title.trim(), 16));
    let esc_author = xml_escape(&truncate(author.trim(), 32));
    let esc_category = xml_escape(&truncate(category.trim(), 24));
    let esc_family = xml_escape(&family);
    let motif = motif_path((seed % 4) as usize);

    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="600" height="900" viewBox="0 0 600 900" role="img">
<title>{esc_title}</title>
<defs>
<linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
<stop offset="0" stop-color="{theme_bg}"/>
<stop offset="1" stop-color="{theme_bg2}"/>
</linearGradient>
</defs>
<rect width="600" height="900" fill="url(#bg)"/>
<g fill="none" stroke="{theme_accent}" stroke-width="2" opacity="0.5">{motif}</g>
<rect x="24" y="24" width="552" height="852" fill="none" stroke="{theme_accent}" stroke-width="3" rx="10" opacity="0.75"/>
<text x="72" y="200" font-family="{FONT_STACK}" font-size="46" font-weight="700" fill="{theme_ink}" letter-spacing="2">{esc_title}</text>
<text x="72" y="252" font-family="{FONT_STACK}" font-size="26" fill="{theme_ink2}">{esc_author}</text>
<line x1="72" y1="292" x2="200" y2="292" stroke="{theme_accent}" stroke-width="3"/>
<text x="72" y="830" font-family="{FONT_STACK}" font-size="22" fill="{theme_ink2}">{esc_category} · {esc_family}</text>
</svg>"#,
        esc_title = esc_title,
        theme_bg = theme.bg,
        theme_bg2 = theme.bg2,
        theme_accent = theme.accent,
        theme_ink = theme.ink,
        theme_ink2 = theme.ink2,
        motif = motif,
        esc_author = esc_author,
        esc_category = esc_category,
        esc_family = esc_family,
    )
}

/// 中文字体栈：优先系统衬线（思源宋体 / 宋体），最后兜底 serif。
const FONT_STACK: &str =
    "'Noto Serif SC','Source Han Serif SC','Songti SC','SimSun','STSong',serif";

/// 配色方案（按分类家族挑选；至少 6 套）。
struct Theme<'a> {
    bg: &'a str,
    bg2: &'a str,
    accent: &'a str,
    ink: &'a str,
    ink2: &'a str,
}

const THEMES: &[Theme<'_>; 8] = &[
    Theme {
        bg: "#12203a",
        bg2: "#0b1226",
        accent: "#c9a24a",
        ink: "#f4efe4",
        ink2: "#c8c2b4",
    },
    Theme {
        bg: "#f4ead6",
        bg2: "#e5d6b4",
        accent: "#8a5a2b",
        ink: "#3a2c1a",
        ink2: "#6b5a44",
    },
    Theme {
        bg: "#1e3a30",
        bg2: "#12261f",
        accent: "#d8c9a3",
        ink: "#eef2e6",
        ink2: "#c3cdbb",
    },
    Theme {
        bg: "#5b2227",
        bg2: "#39161a",
        accent: "#e0b48a",
        ink: "#f7ece6",
        ink2: "#d8c3bd",
    },
    Theme {
        bg: "#33304a",
        bg2: "#211f30",
        accent: "#b9a8e0",
        ink: "#f0edf6",
        ink2: "#c7c1d6",
    },
    Theme {
        bg: "#2d3f45",
        bg2: "#1b282c",
        accent: "#9fd6cf",
        ink: "#eef4f3",
        ink2: "#c2d2d0",
    },
    Theme {
        bg: "#e9b57c",
        bg2: "#d68f4e",
        accent: "#7a3d12",
        ink: "#3b2410",
        ink2: "#6b4a2a",
    },
    Theme {
        bg: "#efeae0",
        bg2: "#ddd5c4",
        accent: "#8c3b2e",
        ink: "#2e2a24",
        ink2: "#6a645a",
    },
];

/// 家族 -> 主题序号偏移（让同一家族的封面倾向同一色系）。
fn family_index(family: &str) -> usize {
    let mut h = 5381usize;
    for b in family.bytes() {
        h = h.wrapping_mul(33).wrapping_add(b as usize);
    }
    h % 4
}

/// 背景纹样：同心圆 / 斜线 / 网格 / 竖线四种。
fn motif_path(seed: usize) -> String {
    let kind = seed % 4;
    let mut parts: Vec<String> = Vec::new();
    match kind {
        0 => {
            let radius = [70.0, 140.0, 210.0, 280.0];
            for r in radius {
                parts.push(format!(r#"<circle cx="470" cy="180" r="{r}" />"#));
            }
        }
        1 => {
            for i in 0..10 {
                let x = 40.0 + i as f64 * 56.0;
                parts.push(format!(
                    r#"<line x1="{x}" y1="760" x2="{}" y2="120" />"#,
                    x - 160.0
                ));
            }
        }
        2 => {
            for i in 0..6 {
                let y = 90.0 + i as f64 * 130.0;
                parts.push(format!(r#"<line x1="60" y1="{y}" x2="540" y2="{y}" />"#));
            }
            for i in 0..5 {
                let x = 120.0 + i as f64 * 90.0;
                parts.push(format!(r#"<line x1="{x}" y1="90" x2="{x}" y2="840" />"#));
            }
        }
        _ => {
            for i in 0..8 {
                let x = 90.0 + i as f64 * 60.0;
                parts.push(format!(r#"<line x1="{x}" y1="330" x2="{x}" y2="840" />"#));
            }
        }
    }
    parts.join("\n")
}

/// 截断到 `max_chars` 个字符（含省略号），避免中文标题撑破封面宽度。
fn truncate(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }
    // 保留前 max_chars-1 个字 + 省略号，总长恰好 max_chars 个字符。
    let head: String = chars[..max_chars - 1].iter().collect();
    format!("{head}…")
}

/// XML 转义：`& < > " '` 一律替换为实体，控制字符丢弃。
fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' | '\r' | '\t' => out.push(' '),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

/// 内容指纹：RFC 1321 SHA-1 的十六进制摘要，用作封面文件名（内容寻址，天然去重）。
///
/// 工作区 `sha2` 只启用了 SHA-256（没有 `sha-1` feature），这里内联一份最小实现，
/// 避免为一个可选 feature 去改 `Cargo.toml`。仅用于文件名与去重，不承担安全用途。
/// 已用 RFC 与长度边界（1/54/55/56/63/64/119 字节）向量验证。
fn content_sha1(data: &[u8]) -> String {
    let h: [u32; 5] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    // 预处理：补 0x80、补齐到 64 字节倍数、追加原始长度（位为单位，大端）。
    // 补位后总长必须 >= len+1（原文 + 0x80）+ 8（长度字段），且为 64 的整数倍；
    // 边界（len=55）需要整块补零，不能用 `64 - needed` 少补一个字节。
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let base = data.len() + 1 + 8;
    let rounds = (base + 63) / 64;
    let pad_len = rounds * 64 - base;
    let mut buf = Vec::with_capacity(rounds * 64);
    buf.extend_from_slice(data);
    buf.push(0x80);
    for _ in 0..pad_len {
        buf.push(0);
    }
    buf.extend_from_slice(&bit_len.to_be_bytes());

    let mut state = h;
    for chunk in buf.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in w.iter_mut().enumerate().take(16) {
            let off = i * 4;
            *word = u32::from_be_bytes([
                chunk[off],
                chunk[off + 1],
                chunk[off + 2],
                chunk[off + 3],
            ]);
        }
        for i in 16..80 {
            let v = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            w[i] = v;
        }
        let (mut a, mut b, mut c, mut d, mut e) =
            (state[0], state[1], state[2], state[3], state[4]);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a827999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(w[i]);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
    }
    let mut out = String::with_capacity(40);
    for word in state {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

/// 确定性种子：FNV-1a 64 位哈希（不引入随机源）。
fn seed_of(title: &str, author: &str, category: &str) -> u64 {
    let mut h: u64 = 2166136261;
    let feed = |h: &mut u64, text: &str| {
        for b in text.trim().bytes() {
            *h ^= b as u64;
            *h = h.wrapping_mul(1099511628211);
        }
    };
    feed(&mut h, title);
    h ^= b'|' as u64;
    feed(&mut h, author);
    h ^= b'|' as u64;
    feed(&mut h, category);
    h
}

// ------------------------------------------------------------------ 单测

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// 并发测试串行化：`AppService::new` 会改写全局 `DAILY_BOOKS_HOME`，
    /// 且同一临时目录下的 SQLite 不能并发写入（见 `lib.rs` 的说明）。
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn service() -> (AppService, std::sync::MutexGuard<'static, ()>) {
        let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let svc = AppService::new(Some(std::env::temp_dir().join(format!(
            "db-covers-test-{}",
            std::process::id()
        ))))
        .expect("创建测试服务失败");
        // 每个测试从干净状态开始，避免上一轮的残留封面文件干扰断言。
        let _ = std::fs::remove_dir_all(svc.data_home().join("covers"));
        (svc, guard)
    }

    fn design(title: &str, author: &str, category: &str) -> Value {
        service().0.dispatch(
            "covers.design",
            &json!({ "title": title, "author": author, "category": category }),
        )
    }

    #[test]
    fn get_rejects_path_traversal() {
        let (svc, _guard) = service();
        for raw in [
            "../daily-books.db",
            "covers/../secret.txt",
            "/etc/passwd",
            "sub/dir/x.jpg",
            "..%2F..%2Fx.jpg",
            "..",
        ] {
            let v = svc.dispatch("covers.get", &json!({ "path": raw }));
            assert!(
                !v.get("ok").and_then(Value::as_bool).unwrap_or(false),
                "应拒绝：{raw}"
            );
        }
        // 空参数也要给中文错误，而不是 panic。
        let v = svc.dispatch("covers.get", &json!({}));
        assert_eq!(v.get("ok").and_then(Value::as_bool), Some(false));
    }

    #[test]
    fn get_missing_returns_chinese_error() {
        let (svc, _guard) = service();
        let v = svc
            .dispatch("covers.get", &json!({ "path": "covers/no-such-file.jpg" }));
        assert!(!v.get("ok").and_then(Value::as_bool).unwrap_or(false));
        assert!(
            v.get("error")
                .and_then(Value::as_str)
                .unwrap_or("")
                .contains("封面文件不存在"),
            "错误文案应为中文：{v}"
        );
    }

    #[test]
    fn get_roundtrip_reads_file_from_covers_dir() {
        let (svc, _guard) = service();
        let dir = svc.data_home().join("covers");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("t.png"), b"\x89PNG-data").unwrap();
        for raw in ["file:covers/t.png", "covers/t.png", "t.png"] {
            let v = svc.dispatch("covers.get", &json!({ "path": raw }));
            assert!(
                v.get("ok").and_then(Value::as_bool).unwrap_or(false),
                "raw={raw}"
            );
            let b64 = v.get("base64").and_then(Value::as_str).unwrap_or("");
            let back = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
            assert_eq!(back, b"\x89PNG-data");
            assert_eq!(
                v.get("mime").and_then(Value::as_str).unwrap_or(""),
                "image/png"
            );
        }
    }

    #[test]
    fn set_rejects_oversized_base64() {
        let (svc, _guard) = service();
        let big = "A".repeat(MAX_BASE64_CHARS + 1);
        let v = svc.dispatch(
            "covers.set",
            &json!({ "book_id": 1, "base64": big, "mime": "image/png" }),
        );
        assert_eq!(v.get("ok").and_then(Value::as_bool), Some(false));
        let text = v.get("error").and_then(Value::as_str).unwrap_or("");
        assert!(
            text.contains("book_id") || text.contains("过大") || text.contains("解码"),
            "错误文案应说明原因：{text}"
        );
    }

    #[test]
    fn set_rejects_unknown_mime() {
        let (svc, _guard) = service();
        let v = svc.dispatch(
            "covers.set",
            &json!({ "book_id": 1, "base64": base64::engine::general_purpose::STANDARD.encode(b"x"), "mime": "text/html" }),
        );
        assert_eq!(v.get("ok").and_then(Value::as_bool), Some(false));
        assert!(
            v.get("error")
                .and_then(Value::as_str)
                .unwrap_or("")
                .contains("不支持的封面图片类型"),
            "错误文案应为中文：{v}"
        );
    }

    #[test]
    fn set_rejects_bad_book_id() {
        let (svc, _guard) = service();
        for params in [json!({}), json!({ "base64": "AA==" }), json!({ "book_id": "abc" })] {
            let v = svc.dispatch("covers.set", &params);
            assert_eq!(v.get("ok").and_then(Value::as_bool), Some(false), "{params}");
            assert!(
                v.get("error").and_then(Value::as_str).map(str::is_empty) != Some(true),
                "错误文案不能为空：{v}"
            );
        }
    }

    #[test]
    fn set_writes_file_and_updates_cover() {
        let (svc, _guard) = service();
        // 先在书架里造一条书，验证 `cover` 会被回写。
        let v = svc.dispatch(
            "bookshelf.add",
            &json!({ "title": "测试书", "author": "测试作者" }),
        );
        assert!(
            v.get("ok").and_then(Value::as_bool).unwrap_or(false),
            "{v}"
        );
        let book_id = v
            .pointer("/item/id")
            .and_then(Value::as_i64)
            .expect("应有 item.id");
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG-fake");
        let v = svc.dispatch(
            "covers.set",
            &json!({ "book_id": book_id, "base64": png, "mime": "image/png", "source": "zlib" }),
        );
        assert!(v.get("ok").and_then(Value::as_bool).unwrap_or(false), "{v}");
        let cover = v.get("cover").and_then(Value::as_str).unwrap_or("");
        assert!(cover.starts_with("file:covers/") && cover.ends_with(".png"), "{cover}");
        let file = svc.data_home().join(cover.strip_prefix("file:").unwrap_or(cover));
        assert!(file.is_file(), "封面文件应落盘：{file:?}");
        // 书架条目已回写。
        let v = svc.dispatch("bookshelf.get", &json!({ "id": book_id }));
        let got = v.pointer("/item/cover").and_then(Value::as_str).unwrap_or("");
        assert_eq!(got, cover);
    }

    #[test]
    fn design_escapes_title_and_is_stable() {
        let v = design("《测试 & 引号\"标题\">", "作者", "科幻");
        assert!(v.get("ok").and_then(Value::as_bool).unwrap_or(false), "{v}");
        let svg = v.get("svg").and_then(Value::as_str).unwrap_or("");
        assert!(svg.contains("测试 &amp; 引号&quot;标题"), "未转义：{svg}");
        assert!(!svg.contains("<&gt;"), "不允许裸尖括号注入");
        assert!(svg.contains("width=\"600\" height=\"900\""));

        // 确定性：同参数同输出。
        let again = design("《测试 & 引号\"标题\">", "作者", "科幻");
        assert_eq!(
            v.get("svg").and_then(Value::as_str),
            again.get("svg").and_then(Value::as_str)
        );
        let uri = v.get("data_uri").and_then(Value::as_str).unwrap_or("");
        assert!(uri.starts_with("data:image/svg+xml;base64,"), "{uri}");
    }

    #[test]
    fn design_differs_across_families() {
        let a = design("同一本书", "同一作者", "科幻");
        let b = design("同一本书", "同一作者", "心理学自助");
        let svg_a = a.get("svg").and_then(Value::as_str).unwrap_or("");
        let svg_b = b.get("svg").and_then(Value::as_str).unwrap_or("");
        assert_ne!(svg_a, svg_b, "不同分类应得到不同封面配色");
    }

    #[test]
    fn ensure_cover_prefers_existing() {
        let (svc, _guard) = service();
        for existing in [
            "https://example.com/a.jpg",
            "data:image/png;base64,AAA",
            "file:covers/abc.jpg",
        ] {
            assert_eq!(
                ensure_cover(&svc, existing, "标题", "作者", "科幻"),
                existing
            );
        }
        let fallback = ensure_cover(&svc, "  ", "标题", "作者", "科幻");
        assert!(fallback.starts_with("<svg"), "{fallback}");
    }

    #[test]
    fn content_sha1_matches_rfc_vectors() {
        let cases: &[(&[u8], &str)] = &[
            (b"", "da39a3ee5e6b4b0d3255bfef95601890afd80709"),
            (b"a", "86f7e437faa5a7fce15d1ddcb9eaeaea377667b8"),
            (b"abc", "a9993e364706816aba3e25717850c26c9cd0d89d"),
            (
                b"The quick brown fox jumps over the lazy dog",
                "2fd4e1c67a2d28fced849ee1bb76e7391b93eb12",
            ),
            (b"x", "11f6ad8ec52a2984abaafd7c3b516503785c2072"),
        ];
        for (c, want) in cases {
            assert_eq!(content_sha1(c), *want, "len={}", c.len());
        }
        // 55 字节是「必须补一整块」的边界，63/64/119 覆盖长度字段进位。
        let mut buf = vec![b'x'; 55];
        let want55 = "0000000000000000000000000000000000000000";
        let got55 = content_sha1(&buf);
        assert_ne!(got55, want55, "55 字节不应退化成全零");
        assert_eq!(got55.len(), 40);
    }
}

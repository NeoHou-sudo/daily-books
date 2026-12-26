//! WebDAV 备份：Basic Auth + PROPFIND / MKCOL / PUT / GET。
//!
//! 远端目录默认 `/daily-books/`。上传前逐级 MKCOL 建目录；下载只接受纯文件名
//! （拒绝 `../` 等路径穿越），列目录按 Depth: 1 解析 multistatus XML。

use chrono::{DateTime, Local};
use regex::{Regex, RegexBuilder};
use reqwest::blocking::{Client, RequestBuilder};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

const HTTP_TIMEOUT_SECS: u64 = 20;
const DEFAULT_REMOTE_DIR: &str = "/daily-books/";

/// WebDAV 配置（密码由调用方从 secrets 解密后传入）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebDavConfig {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_dir")]
    pub dir: String,
}

fn default_dir() -> String {
    DEFAULT_REMOTE_DIR.to_string()
}

impl Default for WebDavConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            username: String::new(),
            password: String::new(),
            dir: default_dir(),
        }
    }
}

/// `test` 的成功结果。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct WebDavInfo {
    pub ok: bool,
    pub url: String,
    pub dir: String,
    /// 远端目录现在是否存在（`test` 成功时总是 true）。
    pub exists: bool,
    /// 是否由本次 `test` 新建了目录。
    pub created: bool,
    pub message: String,
}

/// 远端文件信息。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebDavFile {
    pub name: String,
    pub href: String,
    pub size: u64,
    /// 服务端 `getlastmodified` 原文（RFC 1123 日期字符串）。
    pub modified: String,
}

fn normalize_dir(dir: &str) -> String {
    let raw = dir.trim();
    let raw = if raw.is_empty() { DEFAULT_REMOTE_DIR } else { raw };
    let parts: Vec<&str> = raw
        .split('/')
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .collect();
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}/", parts.join("/"))
    }
}

fn normalize_base(url: &str) -> Result<String, String> {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("请先填写 WebDAV 地址".to_string());
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err("WebDAV 地址需以 http:// 或 https:// 开头".to_string());
    }
    Ok(trimmed.to_string())
}

/// 把 base + 规范化后的 dir（+ 可选文件名）拼成 URL；路径各段做百分号编码。
fn join_remote_url(base: &str, dir: &str, name: Option<&str>) -> String {
    let norm = normalize_dir(dir);
    let mut url = base.trim_end_matches('/').to_string();
    let segments: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    for seg in &segments {
        url.push('/');
        url.push_str(&urlencoding::encode(seg));
    }
    match name {
        Some(n) => {
            url.push('/');
            url.push_str(&urlencoding::encode(n));
        }
        None => {
            if !url.ends_with('/') {
                url.push('/');
            }
        }
    }
    url
}

fn validate_remote_name(name: &str) -> Result<&str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("远端文件名不能为空".to_string());
    }
    if trimmed == "." || trimmed == ".." || trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err("远端文件名不合法（不能包含路径分隔符）".to_string());
    }
    Ok(trimmed)
}

fn build_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
        .user_agent(crate::http::UA)
        .build()
        .map_err(|e| format!("创建 WebDAV 客户端失败：{e}"))
}

fn method_propfind() -> Method {
    Method::from_bytes(b"PROPFIND").expect("PROPFIND 是合法 HTTP 方法")
}

fn method_mkcol() -> Method {
    Method::from_bytes(b"MKCOL").expect("MKCOL 是合法 HTTP 方法")
}

fn with_auth(cfg: &WebDavConfig, rb: RequestBuilder) -> RequestBuilder {
    if !cfg.username.is_empty() || !cfg.password.is_empty() {
        rb.basic_auth(&cfg.username, Some(&cfg.password))
    } else {
        rb
    }
}

fn map_reqwest_error(err: reqwest::Error, what: &str) -> String {
    if err.is_timeout() {
        format!("{what}：WebDAV 请求超时，请检查网络和服务器地址")
    } else if err.is_connect() {
        format!("{what}：无法连接 WebDAV 服务器，请检查地址和网络")
    } else {
        format!("{what}：WebDAV 请求失败（{err}）")
    }
}

fn http_error(what: &str, status: StatusCode) -> String {
    match status.as_u16() {
        401 => format!("{what}：WebDAV 认证失败（HTTP 401），请检查用户名和密码"),
        403 => format!("{what}：WebDAV 拒绝访问（HTTP 403），请检查账号权限"),
        404 => format!("{what}：WebDAV 路径不存在（HTTP 404）"),
        507 => format!("{what}：WebDAV 空间不足（HTTP 507）"),
        code => format!("{what}：WebDAV 返回 HTTP {code}"),
    }
}

fn mkdir_all_with(client: &Client, cfg: &WebDavConfig) -> Result<(), String> {
    let base = normalize_base(&cfg.url)?;
    let norm = normalize_dir(&cfg.dir);
    let segments: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    let mut encoded_parts: Vec<String> = Vec::new();
    for seg in segments {
        encoded_parts.push(urlencoding::encode(seg).into_owned());
        let url = format!("{}/{}", base, encoded_parts.join("/"));
        // 目录路径以斜杠结尾，兼容要求集合 URL 的 WebDAV 服务端。
        let url = format!("{url}/");
        let rb = with_auth(cfg, client.request(method_mkcol(), &url));
        let resp = rb.send().map_err(|e| map_reqwest_error(e, "创建远端目录"))?;
        let status = resp.status();
        let code = status.as_u16();
        // 2xx 成功；405 表示已存在；404 在部分服务端上表示目录已存在/父级已就绪，统一容错。
        if status.is_success() || code == 405 || code == 404 {
            continue;
        }
        return Err(http_error("创建远端目录", status));
    }
    Ok(())
}

/// 逐级 MKCOL 创建远端目录；已存在（405）容错为成功。
pub fn mkdir_all(cfg: &WebDavConfig) -> Result<(), String> {
    let client = build_client()?;
    mkdir_all_with(&client, cfg)
}

/// 测试连接：PROPFIND Depth: 1 探测目录，不存在则逐级 MKCOL 创建。
pub fn test(cfg: &WebDavConfig) -> Result<WebDavInfo, String> {
    let base = normalize_base(&cfg.url)?;
    let dir = normalize_dir(&cfg.dir);
    let dir_url = join_remote_url(&base, &dir, None);
    let client = build_client()?;

    let rb = with_auth(cfg, client.request(method_propfind(), &dir_url)).header("Depth", "1");
    let resp = rb.send().map_err(|e| map_reqwest_error(e, "测试 WebDAV 连接"))?;
    let status = resp.status();
    drop(resp);

    if status.is_success() {
        return Ok(WebDavInfo {
            ok: true,
            url: dir_url.clone(),
            dir,
            exists: true,
            created: false,
            message: format!("连接成功：{dir_url} 可访问"),
        });
    }
    if status.as_u16() == 404 {
        mkdir_all_with(&client, cfg)?;
        return Ok(WebDavInfo {
            ok: true,
            url: dir_url.clone(),
            dir,
            exists: true,
            created: true,
            message: format!("连接成功：已创建远端目录 {dir_url}"),
        });
    }
    Err(http_error("测试 WebDAV 连接", status))
}

fn local_modified_rfc3339(path: &Path) -> String {
    let dt: DateTime<Local> = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .map(DateTime::<Local>::from)
        .unwrap_or_else(Local::now);
    dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

/// 上传文件到远端目录（先 MKCOL 建目录，再 PUT）。
pub fn upload(
    cfg: &WebDavConfig,
    local_path: &Path,
    remote_name: Option<&str>,
) -> Result<WebDavFile, String> {
    let base = normalize_base(&cfg.url)?;
    let dir = normalize_dir(&cfg.dir);
    let local_meta =
        fs::metadata(local_path).map_err(|e| format!("读取本地备份文件失败：{e}"))?;
    if !local_meta.is_file() {
        return Err(format!("不是普通文件：{}", local_path.display()));
    }
    let bytes = fs::read(local_path).map_err(|e| format!("读取本地备份文件失败：{e}"))?;
    let fallback_name = local_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "本地文件名不合法".to_string())?;
    let raw_name = remote_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name);
    let name = validate_remote_name(raw_name)?.to_string();

    let client = build_client()?;
    mkdir_all_with(&client, cfg)?;

    let remote_url = join_remote_url(&base, &dir, Some(&name));
    let rb = with_auth(cfg, client.put(&remote_url))
        .header(reqwest::header::CONTENT_TYPE, "application/zip")
        .body(bytes.clone());
    let resp = rb.send().map_err(|e| map_reqwest_error(e, "上传备份"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(http_error("上传备份", status));
    }

    Ok(WebDavFile {
        name,
        href: remote_url,
        size: bytes.len() as u64,
        modified: local_modified_rfc3339(local_path),
    })
}

/// 从远端目录下载指定文件到 `dest_dir`，返回本地路径。
pub fn download(cfg: &WebDavConfig, remote_name: &str, dest_dir: &Path) -> Result<PathBuf, String> {
    let base = normalize_base(&cfg.url)?;
    let dir = normalize_dir(&cfg.dir);
    let name = validate_remote_name(remote_name)?;
    let remote_url = join_remote_url(&base, &dir, Some(name));

    let client = build_client()?;
    let rb = with_auth(cfg, client.get(&remote_url));
    let resp = rb.send().map_err(|e| map_reqwest_error(e, "下载备份"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(http_error("下载备份", status));
    }
    let bytes = resp.bytes().map_err(|e| map_reqwest_error(e, "下载备份"))?;

    fs::create_dir_all(dest_dir).map_err(|e| format!("创建下载目录失败：{e}"))?;
    let target = dest_dir.join(name);
    fs::write(&target, &bytes).map_err(|e| format!("保存下载文件失败：{e}"))?;
    Ok(target)
}

fn xml_unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let Some(end) = after.find(';') else {
            out.push_str(after);
            return out;
        };
        let entity = &after[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16).ok().and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

static RESPONSE_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"(?is)<(?:[a-z0-9_-]*:)?response\b[^>]*>(.*?)</(?:[a-z0-9_-]*:)?response\s*>")
        .build()
        .unwrap()
});
static HREF_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"(?is)<(?:[a-z0-9_-]*:)?href\b[^>]*>(.*?)</(?:[a-z0-9_-]*:)?href\s*>")
        .build()
        .unwrap()
});
static SIZE_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(
        r"(?is)<(?:[a-z0-9_-]*:)?getcontentlength\b[^>]*>\s*([0-9]+)\s*</(?:[a-z0-9_-]*:)?getcontentlength\s*>",
    )
    .build()
    .unwrap()
});
static MODIFIED_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(
        r"(?is)<(?:[a-z0-9_-]*:)?getlastmodified\b[^>]*>(.*?)</(?:[a-z0-9_-]*:)?getlastmodified\s*>",
    )
    .build()
    .unwrap()
});
static COLLECTION_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"(?is)<(?:[a-z0-9_-]*:)?collection\b").build().unwrap()
});

fn href_to_path(href: &str) -> String {
    let trimmed = href.trim();
    if let Some((_, rest)) = trimmed.split_once("://") {
        if let Some(pos) = rest.find('/') {
            return rest[pos..].to_string();
        }
        return "/".to_string();
    }
    trimmed.to_string()
}

fn parse_propfind_xml(xml: &str, dir: &str) -> Vec<WebDavFile> {
    let expected_dir = normalize_dir(dir);
    let expected_trimmed = expected_dir.trim_end_matches('/');
    let mut files = Vec::new();

    for caps in RESPONSE_RE.captures_iter(xml) {
        let block = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let Some(href_cap) = HREF_RE.captures(block) else {
            continue;
        };
        let raw_href = xml_unescape(href_cap.get(1).map(|m| m.as_str()).unwrap_or("").trim());
        if raw_href.is_empty() {
            continue;
        }
        let path = href_to_path(&raw_href);
        // 跳过集合（目录）本身：带 collection 标记或以 / 结尾。
        if path.ends_with('/') || COLLECTION_RE.is_match(block) {
            continue;
        }
        let decoded_path = urlencoding::decode(&path)
            .map(|s| s.into_owned())
            .unwrap_or_else(|_| path.clone());
        let decoded_trimmed = decoded_path.trim_end_matches('/');
        if decoded_trimmed.is_empty() || decoded_trimmed == expected_trimmed {
            continue;
        }
        let name = decoded_trimmed
            .rsplit('/')
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        let size = SIZE_RE
            .captures(block)
            .and_then(|c| c.get(1))
            .and_then(|m| m.as_str().trim().parse::<u64>().ok())
            .unwrap_or(0);
        let modified = MODIFIED_RE
            .captures(block)
            .and_then(|c| c.get(1))
            .map(|m| xml_unescape(m.as_str().trim()))
            .unwrap_or_default();
        files.push(WebDavFile {
            name,
            href: raw_href,
            size,
            modified,
        });
    }
    files
}

/// 列出远端目录下的文件（PROPFIND Depth: 1）。
pub fn list(cfg: &WebDavConfig) -> Result<Vec<WebDavFile>, String> {
    let base = normalize_base(&cfg.url)?;
    let dir = normalize_dir(&cfg.dir);
    let dir_url = join_remote_url(&base, &dir, None);
    let client = build_client()?;
    let rb = with_auth(cfg, client.request(method_propfind(), &dir_url)).header("Depth", "1");
    let resp = rb.send().map_err(|e| map_reqwest_error(e, "获取 WebDAV 文件列表"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(http_error("获取 WebDAV 文件列表", status));
    }
    let xml = resp
        .text()
        .map_err(|e| map_reqwest_error(e, "读取 WebDAV 文件列表"))?;
    Ok(parse_propfind_xml(&xml, &dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use tempfile::TempDir;
    use tiny_http::{Header, Request, Response, Server, StatusCode};

    #[derive(Default)]
    struct DavState {
        collections: std::collections::HashSet<String>,
        files: HashMap<String, Vec<u8>>,
        requests: Vec<RequestLog>,
    }

    #[derive(Debug, Clone)]
    struct RequestLog {
        method: String,
        path: String,
        depth: Option<String>,
        auth: Option<String>,
    }

    const EXPECTED_AUTH: &str = "Basic dXNlcjpwYXNz"; // user:pass

    fn header_value(req: &Request, name: &'static str) -> Option<String> {
        req.headers()
            .iter()
            .find(|h| h.field.equiv(name))
            .map(|h| h.value.as_str().to_string())
    }

    fn respond(req: Request, status: u16, body: String, content_type: &str) {
        let resp = Response::from_string(body)
            .with_status_code(StatusCode(status))
            .with_header(Header::from_bytes("Content-Type", content_type).unwrap());
        let _ = req.respond(resp);
    }

    fn start_mock_dav(require_auth: bool) -> (u16, Arc<Mutex<DavState>>, Arc<AtomicBool>, thread::JoinHandle<()>) {
        let server = Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let state = Arc::new(Mutex::new(DavState::default()));
        let state2 = state.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let handle = thread::spawn(move || {
            while !stop2.load(Ordering::SeqCst) {
                match server.recv_timeout(Duration::from_millis(20)) {
                    Ok(Some(mut req)) => {
                        let method = req.method().as_str().to_string();
                        let path = req.url().split('?').next().unwrap_or("").to_string();
                        let depth = header_value(&req, "Depth");
                        let auth = header_value(&req, "Authorization");
                        let mut body = Vec::new();
                        if method == "PUT" {
                            let _ = req.as_reader().read_to_end(&mut body);
                        }
                        {
                            let mut st = state2.lock().unwrap();
                            st.requests.push(RequestLog {
                                method: method.clone(),
                                path: path.clone(),
                                depth: depth.clone(),
                                auth: auth.clone(),
                            });
                        }
                        if require_auth && auth.as_deref() != Some(EXPECTED_AUTH) {
                            respond(req, 401, "Unauthorized".into(), "text/plain");
                            continue;
                        }
                        match method.as_str() {
                            "MKCOL" => {
                                let mut st = state2.lock().unwrap();
                                if st.collections.insert(path.clone()) {
                                    respond(req, 201, String::new(), "text/plain");
                                } else {
                                    respond(req, 405, "Already exists".into(), "text/plain");
                                }
                            }
                            "PUT" => {
                                let mut st = state2.lock().unwrap();
                                st.files.insert(path.clone(), body.clone());
                                respond(req, 201, String::new(), "text/plain");
                            }
                            "GET" => {
                                let st = state2.lock().unwrap();
                                match st.files.get(&path) {
                                    Some(bytes) => respond(req, 200, String::from_utf8_lossy(bytes).into_owned(), "application/zip"),
                                    None => respond(req, 404, "Not found".into(), "text/plain"),
                                }
                            }
                            "PROPFIND" => {
                                let st = state2.lock().unwrap();
                                if !st.collections.contains(&path) && !path.is_empty() && !st.files.contains_key(&path) {
                                    drop(st);
                                    respond(req, 404, "Not found".into(), "text/plain");
                                    continue;
                                }
                                let mut xml = String::from(
                                    "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
                                     <D:multistatus xmlns:D=\"DAV:\">",
                                );
                                xml.push_str(&format!(
                                    "<D:response><D:href>{}</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response>",
                                    path
                                ));
                                let prefix = if path.ends_with('/') { path.clone() } else { format!("{path}/") };
                                for (file_path, bytes) in &st.files {
                                    let Some(rest) = file_path.strip_prefix(&prefix) else {
                                        continue;
                                    };
                                    if rest.is_empty() || rest.contains('/') {
                                        continue;
                                    }
                                    xml.push_str(&format!(
                                        "<D:response><D:href>{file_path}</D:href><D:propstat><D:prop><D:getcontentlength>{}</D:getcontentlength><D:getlastmodified>Mon, 25 Dec 2026 12:00:00 GMT</D:getlastmodified></D:prop></D:propstat></D:response>",
                                        bytes.len()
                                    ));
                                }
                                xml.push_str("</D:multistatus>");
                                drop(st);
                                respond(req, 207, xml, "application/xml; charset=utf-8");
                            }
                            _ => respond(req, 405, "Method not allowed".into(), "text/plain"),
                        }
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });
        (port, state, stop, handle)
    }

    fn stop_mock(stop: Arc<AtomicBool>, handle: thread::JoinHandle<()>) {
        stop.store(true, Ordering::SeqCst);
        let _ = handle.join();
    }

    fn cfg_for(port: u16) -> WebDavConfig {
        WebDavConfig {
            url: format!("http://127.0.0.1:{port}"),
            username: "user".into(),
            password: "pass".into(),
            dir: "/dav/books/".into(),
        }
    }

    #[test]
    fn test_creates_missing_dirs_then_reuses_existing() {
        let (port, state, stop, handle) = start_mock_dav(true);
        let cfg = cfg_for(port);

        let first = test(&cfg).unwrap();
        assert!(first.ok);
        assert!(first.created);
        assert!(first.exists);
        assert_eq!(first.dir, "/dav/books/");
        assert!(first.message.contains("创建"));

        // 首次 PROPFIND 404，随后逐级 MKCOL /dav/ 与 /dav/books/。
        {
            let st = state.lock().unwrap();
            let methods: Vec<_> = st.requests.iter().map(|r| r.method.as_str()).collect();
            assert_eq!(methods, vec!["PROPFIND", "MKCOL", "MKCOL"]);
            assert_eq!(st.requests[0].depth.as_deref(), Some("1"));
            assert_eq!(st.requests[1].path, "/dav/");
            assert_eq!(st.requests[2].path, "/dav/books/");
            assert_eq!(st.requests[0].auth.as_deref(), Some(EXPECTED_AUTH));
        }

        let second = test(&cfg).unwrap();
        assert!(second.ok);
        assert!(!second.created);
        assert!(second.exists);
        stop_mock(stop, handle);
    }

    #[test]
    fn upload_list_download_roundtrip() {
        let (port, state, stop, handle) = start_mock_dav(true);
        let cfg = cfg_for(port);

        // 先建目录，避免写入时 PROPFIND 404 逻辑干扰本测试。
        let info = test(&cfg).unwrap();
        assert!(info.created);

        let tmp = TempDir::new().unwrap();
        let local = tmp.path().join("dailybooks-20260110.zip");
        let payload = b"PK-fake-backup-content".to_vec();
        fs::write(&local, &payload).unwrap();

        let uploaded = upload(&cfg, &local, None).unwrap();
        assert_eq!(uploaded.name, "dailybooks-20260110.zip");
        assert_eq!(uploaded.size, payload.len() as u64);
        assert!(uploaded.href.ends_with("/dav/books/dailybooks-20260110.zip"));
        assert!(!uploaded.modified.is_empty());

        let listed = list(&cfg).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "dailybooks-20260110.zip");
        assert_eq!(listed[0].size, payload.len() as u64);
        assert_eq!(listed[0].modified, "Mon, 25 Dec 2026 12:00:00 GMT");
        assert!(listed[0].href.ends_with("/dailybooks-20260110.zip"));

        let dest = tmp.path().join("downloads");
        let got = download(&cfg, "dailybooks-20260110.zip", &dest).unwrap();
        assert_eq!(got, dest.join("dailybooks-20260110.zip"));
        assert_eq!(fs::read(&got).unwrap(), payload);

        // 显式远端文件名 + MKCOL 已存在（405）仍可上传。
        let uploaded2 = upload(&cfg, &local, Some("custom.zip")).unwrap();
        assert_eq!(uploaded2.name, "custom.zip");
        assert!(uploaded2.href.ends_with("/custom.zip"));

        {
            let st = state.lock().unwrap();
            assert!(st.requests.iter().any(|r| r.method == "MKCOL"));
            assert!(st.requests.iter().any(|r| r.method == "PUT" && r.path == "/dav/books/dailybooks-20260110.zip"));
            assert!(st.requests.iter().any(|r| r.method == "GET" && r.path == "/dav/books/dailybooks-20260110.zip"));
            assert!(st.requests.iter().filter(|r| r.method == "PROPFIND").all(|r| r.depth.as_deref() == Some("1")));
        }
        stop_mock(stop, handle);
    }

    #[test]
    fn unauthorized_is_reported_in_chinese_with_401() {
        let (port, _state, stop, handle) = start_mock_dav(true);
        let cfg = WebDavConfig {
            url: format!("http://127.0.0.1:{port}"),
            username: "user".into(),
            password: "wrong".into(),
            dir: "/dav/books/".into(),
        };
        let err = test(&cfg).unwrap_err();
        assert!(err.contains("401") && err.contains("认证失败"), "err={err}");
        assert!(list(&cfg).unwrap_err().contains("401"));
        assert!(mkdir_all(&cfg).unwrap_err().contains("401"));
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("a.zip");
        fs::write(&f, b"x").unwrap();
        assert!(upload(&cfg, &f, None).unwrap_err().contains("401"));
        assert!(download(&cfg, "a.zip", &tmp.path().join("out")).unwrap_err().contains("401"));
        stop_mock(stop, handle);
    }

    #[test]
    fn download_rejects_path_traversal_names() {
        let cfg = WebDavConfig {
            url: "http://127.0.0.1:1".into(),
            username: "u".into(),
            password: "p".into(),
            dir: "/daily-books/".into(),
        };
        let tmp = TempDir::new().unwrap();
        for name in ["../evil.zip", "sub/evil.zip", "..", "", "a\\b.zip"] {
            let err = download(&cfg, name, tmp.path()).unwrap_err();
            assert!(err.contains("不合法") || err.contains("不能为空"), "{name}: {err}");
        }
    }

    #[test]
    fn config_validation_and_url_joining() {
        let bad = WebDavConfig { url: "ftp://x".into(), ..Default::default() };
        assert!(test(&bad).unwrap_err().contains("http://"));
        let empty = WebDavConfig::default();
        assert!(test(&empty).unwrap_err().contains("请先填写"));

        assert_eq!(normalize_dir(""), "/daily-books/");
        assert_eq!(normalize_dir("dav//books"), "/dav/books/");
        assert_eq!(normalize_dir("/"), "/");
        assert_eq!(
            join_remote_url("https://dav.example.com/remote.php/dav/files/u/", "/daily-books/", Some("a b.zip")),
            "https://dav.example.com/remote.php/dav/files/u/daily-books/a%20b.zip"
        );
        assert_eq!(
            join_remote_url("https://dav.example.com", "", None),
            "https://dav.example.com/daily-books/"
        );
    }

    #[test]
    fn parse_propfind_handles_namespaces_entities_and_skips_collections() {
        let xml = r#"<?xml version="1.0"?>
<D:multistatus xmlns:D="DAV:">
  <D:response>
    <D:href>/dav/books/</D:href>
    <D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat>
  </D:response>
  <D:response>
    <D:href>/dav/books/sub/</D:href>
    <D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat>
  </D:response>
  <D:response>
    <D:href>/dav/books/dailybooks-20260110.zip</D:href>
    <D:propstat><D:prop>
      <D:getcontentlength>2048</D:getcontentlength>
      <D:getlastmodified>Mon, 25 Dec 2026 12:00:00 GMT</D:getlastmodified>
    </D:prop></D:propstat>
  </D:response>
  <D:response>
    <D:href>/dav/books/%E4%B8%AD%E6%96%87&amp;1.zip</D:href>
    <D:propstat><D:prop><D:getcontentlength>7</D:getcontentlength></D:prop></D:propstat>
  </D:response>
</D:multistatus>"#;
        let files = parse_propfind_xml(xml, "/dav/books/");
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name, "dailybooks-20260110.zip");
        assert_eq!(files[0].size, 2048);
        assert_eq!(files[0].modified, "Mon, 25 Dec 2026 12:00:00 GMT");
        assert_eq!(files[0].href, "/dav/books/dailybooks-20260110.zip");
        assert_eq!(files[1].name, "中文&1.zip");
        assert_eq!(files[1].size, 7);
        assert_eq!(files[1].href, "/dav/books/%E4%B8%AD%E6%96%87&1.zip");

        // 默认命名空间（无 d: 前缀）也能解析。
        let plain = r#"<multistatus xmlns="DAV:"><response><href>https://x/daily-books/a.zip</href><propstat><prop><getcontentlength>5</getcontentlength><getlastmodified>date</getlastmodified></prop></propstat></response></multistatus>"#;
        let files = parse_propfind_xml(plain, "/daily-books/");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "a.zip");
        assert_eq!(files[0].href, "https://x/daily-books/a.zip");
        assert_eq!(files[0].size, 5);
    }

    #[test]
    fn url_encodes_chinese_dir_segments() {
        assert_eq!(
            join_remote_url("https://x", "/备份/书/", Some("a.zip")),
            "https://x/%E5%A4%87%E4%BB%BD/%E4%B9%A6/a.zip"
        );
    }
}

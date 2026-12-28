//! v3.10 AC2：Z-Library 兜底简介 / 评论 / 在线试读链接。
//!
//! 网络部分用本地 `tiny_http` 模拟 Z-Library，不访问真实站点。
//! 素材来自真实抓取（`crates/dailybooks-net/tests/fixtures/`）：
//! 《地煞七十二变》书页**没有** `#bookDescriptionBox`（必须返回空串，不编造），
//! 《茶馆》书页有。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use dailybooks_core::config::{SECRET_ZLIB_EMAIL, SECRET_ZLIB_PASSWORD};
use dailybooks_service::AppService;
use dailybooks_store as store;
use serde_json::{json, Value};
use tiny_http::{Header, Response, StatusCode};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn new_service() -> (AppService, tempfile::TempDir) {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("DAILY_BOOKS_NO_NET", "1");
    let dir = tempfile::tempdir().expect("创建临时数据目录失败");
    let svc = AppService::new(Some(dir.path().to_path_buf())).expect("初始化失败");
    (svc, dir)
}

fn call(svc: &AppService, method: &str, params: Value) -> Value {
    svc.dispatch(method, &params)
}

fn db_conn(dir: &tempfile::TempDir) -> rusqlite::Connection {
    store::open(dir.path().join("daily-books.db")).expect("打开数据库失败")
}

fn key_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("secret.key")
}

// ------------------------------------------------------------------ mock 服务器

struct MockServer {
    base: String,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(tiny_http::Request) + Send + Sync + 'static,
    {
        let server = tiny_http::Server::http("127.0.0.1:0").expect("启动 mock 服务失败");
        let base = match server.server_addr() {
            tiny_http::ListenAddr::IP(addr) => format!("http://{addr}"),
            _ => panic!("unexpected listen addr"),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let handle = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match server.recv_timeout(Duration::from_millis(30)) {
                    Ok(Some(request)) => handler(request),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });
        Self {
            base,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn respond(req: tiny_http::Request, status: u16, content_type: &str, body: &str) {
    let response = Response::from_data(body.as_bytes().to_vec())
        .with_status_code(StatusCode(status))
        .with_header(
            Header::from_bytes(&b"Content-Type"[..], content_type.as_bytes()).unwrap(),
        );
    let _ = req.respond(response);
}

fn respond_html(req: tiny_http::Request, status: u16, html: &str) {
    respond(req, status, "text/html; charset=utf-8", html)
}

fn respond_json(req: tiny_http::Request, body: &str) {
    respond(req, 200, "application/json", body)
}

fn point_last_good_at(dir: &tempfile::TempDir, base: &str) {
    let conn = db_conn(dir);
    let state = json!({"address": base, "source": "mirror", "checked_ts": store::now_secs()});
    store::set_state(&conn, "last_good", &state).unwrap();
}

fn install_credentials(dir: &tempfile::TempDir) {
    let conn = db_conn(dir);
    let key = key_path(dir);
    store::set_secret_with_key(&conn, &key, SECRET_ZLIB_EMAIL, "a@b.c").unwrap();
    store::set_secret_with_key(&conn, &key, SECRET_ZLIB_PASSWORD, "pw").unwrap();
}

/// 《地煞七十二变》书页：没有 `#bookDescriptionBox`，有 `reader-link`（`href` 无引号）。
const ZL_DISHA: &str = include_str!("../../dailybooks-net/tests/fixtures/zl_disha.html");
/// 《茶馆》书页：有 `#bookDescriptionBox`。
const ZL_CHAGUAN: &str = include_str!("../../dailybooks-net/tests/fixtures/zl_chaguan.html");
const ZL_COMMENTS: &str =
    include_str!("../../dailybooks-net/tests/fixtures/zl_disha_comments.json");

#[test]
fn books_zlib_info_returns_description_comments_and_reader_url() {
    let (svc, dir) = new_service();
    let server = MockServer::start(|req| {
        let url = req.url().split('?').next().unwrap_or("/").to_string();
        if url.starts_with("/book/") {
            // 详情页 503 与 200 都按书页回（本测试只验证解析链，不验证换入口）。
            respond_html(req, 200, ZL_DISHA);
        } else if url.starts_with("/papi/comments/book/") {
            respond_json(req, ZL_COMMENTS);
        } else if url.starts_with("/s/") || url == "/s" {
            // 搜索结果卡：`<z-bookcard id="28147214" …>`。
            respond_html(
                req,
                200,
                r#"<z-bookcard id="28147214" href="/book/x.html" extension="epub" rating="5.0" language="chinese">
                    <div slot="title">地煞七十二变</div>
                    <div slot="author">合阳祭酒</div>
                </z-bookcard>"#,
            );
        } else if url == "/login" || url.starts_with("/profile") {
            respond_html(req, 200, "<html></html>");
        } else {
            respond_html(req, 404, "<html>not found</html>");
        }
    });
    point_last_good_at(&dir, &server.base);
    install_credentials(&dir);

    let res = call(
        &svc,
        "books.zlib_info",
        json!({"title": "地煞七十二变", "author": "合阳祭酒"}),
    );
    assert_eq!(res["ok"], true, "{res}");
    // 搜索卡片给的 book id 被用上。
    assert_eq!(res["book_id"], "28147214", "{res}");
    // 这本书在 Z-Library 同样没有简介 → 空串，不编造。
    assert_eq!(res["description"].as_str().unwrap(), "", "{res}");
    // 评论：5 条里 1 条是二级回复，剩下 4 条。
    let comments = res["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 4, "{res}");
    assert_eq!(comments[0]["user"], "popopop525");
    assert_eq!(comments[0]["date"], "2024-11-23");
    // 试读链接：`href` 无引号也能取到，且不含 `data-book_id`。
    let reader = res["reader_url"].as_str().unwrap();
    assert!(
        reader.starts_with("https://reader.z-lib.by/read/"),
        "{res}"
    );
    assert!(!reader.contains("data-book_id"), "{reader:?}");

    // 第二次调用走缓存（`cached: true`），不再联网抓评论。
    let cached = call(
        &svc,
        "books.zlib_info",
        json!({"title": "地煞七十二变", "author": "合阳祭酒"}),
    );
    assert_eq!(cached["ok"], true, "{cached}");
    assert_eq!(cached["cached"], true, "{cached}");
    assert_eq!(cached["book_id"], "28147214", "{cached}");
    assert_eq!(cached["comments"].as_array().unwrap().len(), 4, "{cached}");
}

#[test]
fn books_zlib_info_same_title_different_author_do_not_mix() {
    // 《茶馆》老舍 vs 王笛：同名不同作者不能互相串内容。
    let (svc, dir) = new_service();
    let server = MockServer::start(|req| {
        let url = req.url().split('?').next().unwrap_or("/").to_string();
        if url.starts_with("/book/") {
            respond_html(req, 200, ZL_CHAGUAN);
        } else if url.starts_with("/papi/comments/book/") {
            respond_json(req, "{}");
        } else if url.starts_with("/s/") {
            respond_html(req, 200, r#"<z-bookcard id="5241664" href="/book/x.html" extension="epub" rating="5.0" language="chinese">
                <div slot="title">茶馆</div><div slot="author">老舍</div>
            </z-bookcard>"#);
        } else if url == "/login" || url.starts_with("/profile") {
            respond_html(req, 200, "<html></html>");
        } else {
            respond_html(req, 404, "<html>not found</html>");
        }
    });
    point_last_good_at(&dir, &server.base);
    install_credentials(&dir);

    let res = call(&svc, "books.zlib_info", json!({"title": "茶馆", "author": "老舍"}));
    assert_eq!(res["ok"], true, "{res}");
    assert!(
        res["description"].as_str().unwrap().contains("三幕话剧"),
        "{res}"
    );

    // 王笛的《茶馆》是另一本：没有老舍那本缓存可用，会重新联网。
    let other = call(&svc, "books.zlib_info", json!({"title": "茶馆", "author": "王笛"}));
    assert_eq!(other["ok"], true, "{other}");
    assert_eq!(other["cached"], false, "{other}");
    // 键确实按作者分开。
    let conn = db_conn(&dir);
    let laoshe = store::get_zlib_content_for(&conn, "茶馆", "老舍").unwrap().unwrap();
    let wangdi = store::get_zlib_content_for(&conn, "茶馆", "王笛").unwrap().unwrap();
    assert_eq!(laoshe.book_key, "茶馆|老舍");
    assert_eq!(wangdi.book_key, "茶馆|王笛");
}

#[test]
fn books_zlib_info_falls_back_to_nothing_without_login() {
    // 没登录 Z-Library 时不联网、不报错，返回「无内容」。
    let (svc, _dir) = new_service();
    let res = call(
        &svc,
        "books.zlib_info",
        json!({"title": "地煞七十二变", "author": "合阳祭酒"}),
    );
    assert_eq!(res["ok"], false, "{res}");
}

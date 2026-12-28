//! v3.3 批次 A：设置默认值 / 隐私清除 / 退出登录清除 / 搜索过滤 / 同步全链路。
//!
//! 网络部分用本地 `tiny_http` 模拟 Z-Library，不访问真实站点。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dailybooks_core::catalog;
use dailybooks_core::config::{SECRET_ZLIB_EMAIL, SECRET_ZLIB_PASSWORD};
use dailybooks_service::AppService;
use dailybooks_store as store;
use serde_json::{json, Value};
use tiny_http::{Header, Response, StatusCode};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn new_service() -> (AppService, tempfile::TempDir) {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 测试不联网：豆瓣评分后台补齐线程看到这个开关会直接跳过。
    std::env::set_var("DAILY_BOOKS_NO_NET", "1");
    let dir = tempfile::tempdir().expect("创建临时数据目录失败");
    let svc = AppService::new(Some(dir.path().to_path_buf())).expect("初始化 AppService 失败");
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

fn respond_html(req: tiny_http::Request, status: u16, html: &str) {
    let response = Response::from_data(html.as_bytes().to_vec())
        .with_status_code(StatusCode(status))
        .with_header(
            Header::from_bytes(&b"Content-Type"[..], &b"text/html; charset=utf-8"[..]).unwrap(),
        );
    let _ = req.respond(response);
}

fn respond_json(req: tiny_http::Request, body: &str) {
    let response = Response::from_data(body.as_bytes().to_vec())
        .with_status_code(StatusCode(200))
        .with_header(Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap());
    let _ = req.respond(response);
}

fn point_last_good_at(dir: &tempfile::TempDir, base: &str) {
    let conn = db_conn(dir);
    let state = json!({
        "address": base,
        "source": "seed",
        "candidates": [base],
        "domains": [],
        "checked_at": "2026-12-26T00:00:00+0800",
        "checked_ts": store::now_secs(),
    });
    store::set_state(&conn, "last_good", &state).unwrap();
}

// ------------------------------------------------------------------ 测试

#[test]
fn settings_defaults_include_privacy_keys() {
    let (svc, _dir) = new_service();
    let v = call(&svc, "settings.get", json!({}));
    assert_eq!(v["ok"], true);
    let s = &v["settings"];
    assert_eq!(s["zlib_allow_library"], true);
    assert_eq!(s["zlib_allow_downloads"], true);
    assert_eq!(s["zlib_record_search"], false);
    assert_eq!(s["zlib_hide_cbz"], false);
    assert_eq!(s["zlib_sync_done"], false);
    // v3.4 AC10：成人过滤开关已从设置里移除。
    assert!(s.get("zlib_hide_adult").is_none());

    let updated = call(
        &svc,
        "settings.update",
        json!({"zlib_hide_adult": false, "zlib_record_search": true}),
    );
    assert_eq!(updated["ok"], true);
    // 已移除的键被丢弃，不再写进设置。
    assert!(updated["settings"].get("zlib_hide_adult").is_none());
    assert_eq!(updated["settings"]["zlib_record_search"], true);
}

#[test]
fn privacy_clear_history_only_deletes_selected_tables() {
    let (svc, dir) = new_service();
    {
        let conn = db_conn(&dir);
        conn.execute(
            "INSERT INTO downloads(job_id, title, ok, created_at) VALUES('j', '已下载', 1, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO booklists(day, count, payload, created_at) VALUES('2026-12-26', 1, '{}', 0)",
            [],
        )
        .unwrap();
        store::add_search_history(&conn, "三体").unwrap();
        conn.execute(
            "INSERT INTO reading_sessions(book_id, started_at, ended_at, seconds) VALUES(1, 1, 2, 60)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bookshelf(book_key, title) VALUES('k1', '三体')",
            [],
        )
        .unwrap();
    }
    let res = call(
        &svc,
        "privacy.clear_history",
        json!({"targets": ["downloads", "booklists", "search"]}),
    );
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["removed"]["downloads"], 1);
    assert_eq!(res["removed"]["booklists"], 1);
    assert_eq!(res["removed"]["search"], 1);
    assert_eq!(res["removed"]["reading_sessions"], 0);

    let conn = db_conn(&dir);
    let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT COUNT(*) FROM downloads"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM booklists"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM search_history"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM reading_sessions"), 1);
    assert_eq!(count("SELECT COUNT(*) FROM bookshelf"), 1);

    // 没勾选的项目不删；非法项目给中文错误。
    let bad = call(&svc, "privacy.clear_history", json!({"targets": ["nope"]}));
    assert_eq!(bad["ok"], false);
    assert!(bad["error"].as_str().unwrap().contains("不认识的清除项"));
}

#[test]
fn logout_clears_zlib_derived_data_and_keeps_shelf() {
    let (svc, dir) = new_service();
    {
        let conn = db_conn(&dir);
        catalog::import_snapshot(
            &conn,
            &[json!({"title": "书库书", "author": "甲"})],
            &[json!({"title": "下载历史书"})],
            Some(&dailybooks_core::Snapshot {
                zrecommend: vec![json!({"title": "推荐书"})],
                ..Default::default()
            }),
        )
        .unwrap();
        store::add_search_history(&conn, "剑来").unwrap();
        conn.execute(
            "INSERT INTO downloads(job_id, title, ok, created_at) VALUES('j', '已下载', 1, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bookshelf(book_key, title) VALUES('k1', '书架书')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reading_progress(book_id, chapter_index) VALUES(1, 3)",
            [],
        )
        .unwrap();
    }
    let res = call(&svc, "zlib.logout", json!({}));
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["cleared"]["catalog"], 2);
    assert_eq!(res["cleared"]["search"], 1);

    let conn = db_conn(&dir);
    let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT COUNT(*) FROM catalog_books"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM search_history"), 0);
    assert!(catalog::snapshot(&conn).unwrap().zrecommend.is_empty());
    // 用户自己的数据不动
    assert_eq!(count("SELECT COUNT(*) FROM bookshelf"), 1);
    assert_eq!(count("SELECT COUNT(*) FROM reading_progress"), 1);
    assert_eq!(count("SELECT COUNT(*) FROM downloads"), 1);
}

#[test]
fn search_filters_cbz_only_and_records_keyword() {
    let server = MockServer::start(|req| {
        if req.url().starts_with("/s/") {
            respond_html(
                req,
                200,
                r#"<html><body>
                <z-bookcard href="/book/1" extension="epub" rating="4.5" language="chinese"><div slot="title">正常书</div></z-bookcard>
                <z-bookcard href="/book/2" extension="epub" rating="4.5" language="chinese"><div slot="title">某本（略）</div></z-bookcard>
                <z-bookcard href="/book/3" extension="cbz" rating="4.5" language="chinese"><div slot="title">漫画</div></z-bookcard>
                <z-bookcard href="/book/4" extension="epub" rating="4.5" language="english"><div slot="title">Erotic Tales</div></z-bookcard>
                </body></html>"#,
            );
        } else {
            respond_html(req, 404, "");
        }
    });
    let (svc, dir) = new_service();
    point_last_good_at(&dir, &server.base);
    {
        let conn = db_conn(&dir);
        let key = key_path(&dir);
        store::set_secret_with_key(&conn, &key, SECRET_ZLIB_EMAIL, "a@b.c").unwrap();
        store::set_secret_with_key(&conn, &key, SECRET_ZLIB_PASSWORD, "pw").unwrap();
    }
    call(
        &svc,
        "settings.update",
        json!({"zlib_hide_cbz": true, "zlib_record_search": true}),
    );

    let res = call(&svc, "zlib.search", json!({"keyword": "测试"}));
    assert_eq!(res["ok"], true, "{res}");
    // v3.4 AC10：成人标题不再被过滤，只剩 CBZ 漫画被隐藏。
    assert_eq!(res["cards"].as_array().unwrap().len(), 3);
    let titles: Vec<String> = res["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["title"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(titles.contains(&"正常书".to_string()), "{titles:?}");
    assert!(titles.contains(&"某本（略）".to_string()), "{titles:?}");
    assert!(titles.contains(&"Erotic Tales".to_string()), "{titles:?}");
    assert_eq!(res["hidden"], 1);

    let conn = db_conn(&dir);
    assert_eq!(
        store::list_search_history(&conn, 10).unwrap(),
        vec!["测试".to_string()]
    );

    // 关掉记录后不再写
    call(
        &svc,
        "settings.update",
        json!({"zlib_record_search": false}),
    );
    let res2 = call(&svc, "zlib.search", json!({"keyword": "第二个词"}));
    assert_eq!(res2["ok"], true, "{res2}");
    let conn = db_conn(&dir);
    assert_eq!(
        store::list_search_history(&conn, 10).unwrap(),
        vec!["测试".to_string()]
    );

    // 关掉 CBZ 过滤后，漫画重新出现
    call(&svc, "settings.update", json!({"zlib_hide_cbz": false}));
    let res3 = call(&svc, "zlib.search", json!({"keyword": "测试"}));
    assert_eq!(res3["cards"].as_array().unwrap().len(), 4);
    assert_eq!(res3["hidden"], 0);
}

#[test]
fn sync_runs_in_background_and_fills_feed() {
    let server = MockServer::start(|req| {
        let url = req.url().to_string();
        if url == "/" {
            respond_html(
                req,
                200,
                r#"<a href="/users/zrecommended#1,2,3">Z-Recommend</a>"#,
            );
        } else if url.starts_with("/papi/book/recommended/mosaic/30") {
            respond_json(
                req,
                r#"{"success":1,"books":[
                    {"id":1,"isbn":"9781","url":"/book/1/a","title":"三体","author":"刘慈欣","cover":"/c/1.jpg"},
                    {"id":2,"url":"/book/2/b","title":"Dune","author":"Frank","cover":"/c/2.jpg"}
                ]}"#,
            );
        } else if url == "/popular" {
            respond_html(
                req,
                200,
                r#"<z-cover id="9" author="甲" title="热门中文书"><img src="/covers/9.jpg"></z-cover>"#,
            );
        } else {
            respond_html(req, 200, r#"<form id="loginForm"></form>"#);
        }
    });
    let (svc, dir) = new_service();
    point_last_good_at(&dir, &server.base);

    let started = call(&svc, "zlib.sync", json!({"trigger": "manual"}));
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["syncing"], true);

    // 立刻返回（不是同步阻塞）：马上问一次状态，要么在同步中、要么已完成。
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut status = call(&svc, "zlib.sync_status", json!({}));
    while !(status["syncing"] == false && status["last_at"].as_f64().unwrap_or(0.0) > 0.0) {
        assert!(Instant::now() < deadline, "同步超时：{status}");
        std::thread::sleep(Duration::from_millis(50));
        status = call(&svc, "zlib.sync_status", json!({}));
    }
    assert_eq!(status["counts"]["zrecommend"], 2, "{status}");
    assert_eq!(status["counts"]["popular"], 1, "{status}");
    assert_eq!(status["failed"].as_array().unwrap().len(), 0, "{status}");
    // 匿名同步不算「首次启用完成」，登录后还要弹一次
    assert_eq!(status["sync_done"], false);

    let feed = call(&svc, "feed.start", json!({"count": 12}));
    assert_eq!(feed["ok"], true, "{feed}");
    // v3.5 栏目化：还没有今日书单，第一个有货的栏目是「Z-Library 推荐」。
    assert_eq!(feed["phase"], "zrec");
    assert_eq!(feed["column"], "zrec");
    let titles: Vec<&str> = feed["books"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["title"].as_str().unwrap_or(""))
        .collect();
    // v3.8：Z-Library 推荐栏只留中文书（Dune 是英文书，不显示）。
    assert_eq!(titles, vec!["三体", "热门中文书"]);
    let labels: Vec<&str> = feed["books"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["source_label"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(labels[0], "Z-Library 推荐");
    assert_eq!(labels[1], "Z-Library 热门");

    // 6 小时内推荐页自动触发会跳过
    let skipped = call(&svc, "zlib.sync", json!({"trigger": "feed"}));
    assert_eq!(skipped["skipped"], true, "{skipped}");
}

#[test]
fn download_run_rejects_when_quota_is_used_up() {
    let (svc, dir) = new_service();
    {
        let conn = db_conn(&dir);
        let key = key_path(&dir);
        store::set_secret_with_key(&conn, &key, SECRET_ZLIB_EMAIL, "a@b.c").unwrap();
        store::set_secret_with_key(&conn, &key, SECRET_ZLIB_PASSWORD, "pw").unwrap();
        store::set_state(
            &conn,
            "zlib_quota",
            &json!({"used": 10, "limit": 10, "remaining": 0, "reset_text": "", "checked_at": "2026-12-26"}),
        )
        .unwrap();
    }
    let res = call(&svc, "download.run", json!({"titles": ["三体"]}));
    assert_eq!(res["ok"], false, "{res}");
    assert!(res["error"].as_str().unwrap().contains("额度已用完"), "{res}");

    let missing = call(&svc, "download.status", json!({"job_id": "nope"}));
    assert_eq!(missing["ok"], false, "{missing}");
    assert!(missing["error"].as_str().unwrap().contains("下载任务不存在"));
}

const LOGIN_HTML: &str = r#"<!doctype html>
<html><body>
<form id="loginForm" action="/login" method="post">
  <input type="hidden" name="_token" value="csrf123">
  <input type="email" name="email" value="">
  <input type="password" name="password" value="">
  <button type="submit" name="submit" value="Login">登录</button>
</form>
</body></html>"#;

fn respond_redirect(req: tiny_http::Request, location: &str) {
    let header = Header::from_bytes(&b"Location"[..], location.as_bytes()).unwrap();
    let _ = req.respond(
        Response::from_data(Vec::new())
            .with_status_code(StatusCode(302))
            .with_header(header),
    );
}

/// 冷启动（内存里没有登录会话）但本地存着账号密码：同步线程要先登录，再读书库与下载历史。
#[test]
fn logged_in_sync_reads_library_and_downloads_after_cold_start() {
    let server = MockServer::start(|req| {
        let method = req.method().as_str().to_string();
        let url = req.url().to_string();
        let path = url.split('?').next().unwrap_or("").to_string();
        let query = url.split('?').nth(1).unwrap_or("").to_string();
        match (method.as_str(), path.as_str()) {
            ("GET", "/") => respond_html(
                req,
                200,
                r#"<a href="/users/zrecommended#1">Z-Recommend</a>"#,
            ),
            ("GET", "/login") => respond_html(req, 200, LOGIN_HTML),
            ("POST", "/login") => {
                let cookie = Header::from_bytes(
                    &b"Set-Cookie"[..],
                    &b"remix_userkey=secretkey; Path=/; HttpOnly"[..],
                )
                .unwrap();
                let location = Header::from_bytes(&b"Location"[..], &b"/profile/42"[..]).unwrap();
                let _ = req.respond(
                    Response::from_data(Vec::new())
                        .with_status_code(StatusCode(302))
                        .with_header(location)
                        .with_header(cookie),
                );
            }
            ("GET", "/profile") => respond_redirect(req, "/profile/42"),
            ("GET", "/profile/42") => respond_html(req, 200, "<html><body><h1>个人页</h1></body></html>"),
            ("GET", "/profile/42/mylibrary") => {
                if query.contains("page=1") {
                    respond_html(
                        req,
                        200,
                        r#"<z-bookcard href="/book/7" extension="epub" language="chinese">
                        <div slot="title">书架里的书</div><div slot="author">某作者</div></z-bookcard>"#,
                    );
                } else {
                    respond_html(req, 200, "<html><body></body></html>");
                }
            }
            ("GET", "/users/downloads") => {
                if query.contains("page=1") {
                    respond_html(
                        req,
                        200,
                        r#"<table><tr class="dstats-row" data-item_id="55">
                        <td>1</td><td><a href="/book/55/abc">神墓</a></td><td>2026-12-20</td>
                        </tr></table>"#,
                    );
                } else {
                    respond_html(req, 200, "<html><body></body></html>");
                }
            }
            ("POST", "/papi/book/recommended/mosaic/30") => respond_json(req, r#"{"success":1,"books":[]}"#),
            ("GET", "/popular") => respond_html(req, 200, "<html><body></body></html>"),
            _ => respond_html(req, 200, "<html><body></body></html>"),
        }
    });
    let (svc, dir) = new_service();
    point_last_good_at(&dir, &server.base);
    {
        let conn = db_conn(&dir);
        let key = key_path(&dir);
        store::set_secret_with_key(&conn, &key, SECRET_ZLIB_EMAIL, "reader@example.com").unwrap();
        store::set_secret_with_key(&conn, &key, SECRET_ZLIB_PASSWORD, "pw").unwrap();
    }

    let started = call(&svc, "zlib.sync", json!({"trigger": "manual"}));
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["syncing"], true);

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut status = call(&svc, "zlib.sync_status", json!({}));
    while !(status["syncing"] == false && status["last_at"].as_f64().unwrap_or(0.0) > 0.0) {
        assert!(Instant::now() < deadline, "同步超时：{status}");
        std::thread::sleep(Duration::from_millis(50));
        status = call(&svc, "zlib.sync_status", json!({}));
    }
    assert_eq!(status["counts"]["library"], 1, "{status}");
    assert_eq!(status["counts"]["downloads"], 1, "{status}");
    assert_eq!(status["failed"].as_array().unwrap().len(), 0, "{status}");
    // 登录态同步成功 → 首次启用完成，登录弹窗不再重复弹
    assert_eq!(status["sync_done"], true, "{status}");
}

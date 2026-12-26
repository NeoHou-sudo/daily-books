//! 方法分发冒烟测试：对 `docs/API_V3.md` 里的方法逐个走一遍 `AppService::dispatch`。
//!
//! 判据（见 docs/API_V3.md）：
//! - 纯本地方法：`ok == true` 或预期的中文错误；
//! - 未知方法：`ok == false` 且错误里含中文；
//! - 机密键（zlib 密码 / LLM api_key / WebDAV 密码）绝不出现在任何返回里；
//! - `bookshelf.add → list → progress → remove` 闭环；
//! - `export.bundle → import.bundle` 幂等。
//!
//! 网络方法（zlib / mail / webdav 写动作 / download）**只测参数缺失或非法**，不发真实请求。
//! `catalog.refresh_douban` 会真发网络请求（豆瓣榜单），故不在本测试里调用。

use std::sync::Mutex;

use dailybooks_service::AppService;
use serde_json::{json, Value};

/// 全局互斥：`AppService::new` 会改 `DAILY_BOOKS_HOME` 环境变量，测试必须串行。
///
/// 注意：锁**只在创建 `AppService` 时短暂持有**，拿到实例后立即释放。
/// `AppService::dispatch` 只读该环境变量、不修改它，所以之后各测试可以自由并发。
static ENV_LOCK: Mutex<()> = Mutex::new(());

/// 建一个临时数据目录的服务实例。临时目录的 `TempDir` 返回调用方持有（drop 时删目录）。
fn new_service() -> (AppService, tempfile::TempDir) {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("创建临时数据目录失败");
    let svc = AppService::new(Some(dir.path().to_path_buf()))
        .expect("初始化 AppService 失败");
    (svc, dir)
}

fn call(svc: &AppService, method: &str, params: Value) -> Value {
    svc.dispatch(method, &params)
}

fn assert_ok(value: &Value, method: &str) {
    assert!(
        value.get("ok").and_then(Value::as_bool) == Some(true),
        "{method} 应成功，实际：{value}"
    );
}

fn has_chinese(text: &str) -> bool {
    text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

fn assert_chinese_error(value: &Value, method: &str) -> String {
    assert!(
        value.get("ok").and_then(Value::as_bool) == Some(false),
        "{method} 应返回 ok:false，实际：{value}"
    );
    let message = value
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    assert!(
        has_chinese(&message),
        "{method} 的错误应为中文，实际：「{message}」"
    );
    message
}

fn secret_keys() -> Vec<&'static str> {
    vec![
        "zlib_password",
        "zlib_email",
        "webdav_password",
        "api_key",
        "session_secret",
        "admin_password_hash",
        "smtp_password",
        "imap_password",
        // 单独一项：裸 `password` 只匹配键名恰好是 password / xxx_password 的情况，
        // 不匹配 `has_password`（那只是「有没有配密码」的布尔标记，不是密码本身）。
        "plain_password_flag",
    ]
}

/// 递归确认 JSON 里不含任何机密键（按键名包含关系匹配）。
fn assert_no_secrets(value: &Value, method: &str) {
    fn collect_keys(node: &Value, keys: &mut Vec<String>) {
        match node {
            Value::Object(map) => {
                for (k, v) in map {
                    keys.push(k.clone());
                    collect_keys(v, keys);
                }
            }
            Value::Array(items) => {
                for item in items {
                    collect_keys(item, keys);
                }
            }
            _ => {}
        }
    }
    let mut keys = Vec::new();
    collect_keys(value, &mut keys);
    for key in &keys {
        let lower = key.to_ascii_lowercase();
        for secret in secret_keys() {
            if secret == "plain_password_flag" {
                // 只拦「键名就是密码字段」的键：password / xxx_password / password_xxx
                let is_password_field = lower == "password"
                    || lower.ends_with("password")
                    || lower.starts_with("password");
                if is_password_field && !lower.ends_with("has_password") {
                    assert!(
                        false,
                        "{method} 返回里出现了密码字段键 `{key}`：{value}"
                    );
                }
                continue;
            }
            assert!(
                !lower.contains(secret),
                "{method} 返回里出现了机密键 `{key}`：{value}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 基础 / 设置
// ---------------------------------------------------------------------------

#[test]
fn app_info_and_settings_have_no_secrets() {
    let (svc, _home) = new_service();

    assert_ok(&call(&svc, "app.info", json!({})), "app.info");
    assert_no_secrets(&call(&svc, "app.info", json!({})), "app.info");

    let settings = call(&svc, "settings.get", json!({}));
    assert_ok(&settings, "settings.get");
    assert_no_secrets(&settings, "settings.get");

    let updated = call(
        &svc,
        "settings.update",
        json!({"book_count": 5, "theme": "dark"}),
    );
    assert_ok(&updated, "settings.update");
    assert_no_secrets(&updated, "settings.update");
}

#[test]
fn unknown_method_returns_chinese_error() {
    let (svc, _home) = new_service();
    let message = assert_chinese_error(&call(&svc, "nope.nope", json!({})), "nope.nope");
    assert!(
        message.contains("未知方法"),
        "未知方法应说明「未知方法」：「{message}」"
    );
}

#[test]
fn empty_method_and_bad_params_are_chinese_errors() {
    let (svc, _home) = new_service();
    assert_chinese_error(&call(&svc, "", json!({})), "");
    assert_chinese_error(&call(&svc, "app.info", json!([])), "app.info");
}

#[test]
fn settings_and_taste_are_local() {
    let (svc, _home) = new_service();
    assert_ok(&call(&svc, "taste.list", json!({})), "taste.list");
    assert_ok(&call(&svc, "taste.reset", json!({})), "taste.reset");
    assert_ok(&call(&svc, "feedback.list", json!({})), "feedback.list");
    assert_ok(&call(&svc, "feedback.bias", json!({})), "feedback.bias");
}

// ---------------------------------------------------------------------------
// 书架闭环 + 导出导入幂等
// ---------------------------------------------------------------------------

#[test]
fn bookshelf_add_list_progress_remove_loop() {
    let (svc, _home) = new_service();

    let added = call(
        &svc,
        "bookshelf.add",
        json!({"title": "《三体》", "author": "刘慈欣", "category": "科幻"}),
    );
    assert_ok(&added, "bookshelf.add");
    assert_no_secrets(&added, "bookshelf.add");

    let listed = call(&svc, "bookshelf.list", json!({}));
    assert_ok(&listed, "bookshelf.list");
    let items = listed
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(items.len(), 1, "书架应只有 1 条：{listed}");
    assert_eq!(items[0]["title"], "《三体》");

    let book_id = items[0]["id"].clone();
    let progress = call(
        &svc,
        "bookshelf.progress",
        json!({"book_id": book_id, "percent": 0.5, "chapter_index": 2}),
    );
    assert_ok(&progress, "bookshelf.progress");

    let got = call(&svc, "bookshelf.progress.get", json!({"book_id": book_id}));
    assert_ok(&got, "bookshelf.progress.get");
    assert!(
        got["progress"]["percent"].as_f64().unwrap_or(0.0) >= 0.49,
        "进度应为 0.5：{got}"
    );

    let removed = call(&svc, "bookshelf.remove", json!({"id": book_id}));
    assert_ok(&removed, "bookshelf.remove");
    let empty = call(&svc, "bookshelf.list", json!({}));
    assert_ok(&empty, "bookshelf.list");
    assert!(
        empty["items"].as_array().map(|v| v.is_empty()).unwrap_or(false),
        "删除后书架应为空：{empty}"
    );
}

#[test]
fn export_import_bundle_is_idempotent() {
    let (svc, _home) = new_service();

    let exported = call(&svc, "export.bundle", json!({}));
    assert_ok(&exported, "export.bundle");
    let bundle = exported.get("bundle").cloned().unwrap_or(Value::Null);
    assert_no_secrets(&exported, "export.bundle");

    let first = call(&svc, "import.bundle", json!({"bundle": &bundle}));
    assert_ok(&first, "import.bundle");
    let bookshelf_first = first["counts"]["bookshelf"].as_u64().unwrap_or(0);

    let second = call(&svc, "import.bundle", json!({"bundle": &bundle}));
    assert_ok(&second, "import.bundle");
    let bookshelf_second = second["counts"]["bookshelf"].as_u64().unwrap_or(0);

    // 同一份数据导入两次，条数不应翻倍（幂等）。
    assert_eq!(
        bookshelf_first, bookshelf_second,
        "import.bundle 应幂等：第一次 {bookshelf_first}，第二次 {bookshelf_second}"
    );
    let catalog_first = first["counts"]["catalog"].as_u64().unwrap_or(0);
    let catalog_second = second["counts"]["catalog"].as_u64().unwrap_or(0);
    assert_eq!(
        catalog_first, catalog_second,
        "catalog 计数应幂等：{catalog_first} vs {catalog_second}"
    );
}

// ---------------------------------------------------------------------------
// 纯本地方法逐个走一遍（只断言 ok 或中文错误，不做真实抓取）
// ---------------------------------------------------------------------------

#[test]
fn local_methods_smoke() {
    let (svc, _home) = new_service();
    for method in [
        "app.info",
        "settings.get",
        "taste.list",
        "feedback.list",
        "feedback.bias",
        "books.today",
        "books.history",
        "catalog.tags",
        "catalog.formats",
        "catalog.search",
        "catalog.stats",
        "bookshelf.list",
        "bookshelf.groups",
        "bookshelf.stats",
        "sources.list",
        "tts.voices",
        "tts.status",
        "export.bundle",
        "backup.local.list",
        "backup.webdav.get",
        "zlib.status",
        "llm.providers",
        "mail.accounts",
        "download.history",
        // books.fill_llm_why 在未启用大模型时按契约返回 {ok:true, updated:0}，属正常成功。
        "books.fill_llm_why",
    ] {
        let value = call(&svc, method, json!({}));
        let is_ok = value.get("ok").and_then(Value::as_bool) == Some(true);
        if !is_ok {
            assert_chinese_error(&value, method);
        }
        assert_no_secrets(&value, method);
    }
}

// ---------------------------------------------------------------------------
// 网络 / 需凭据方法：只测参数缺失或非法时返回中文错误
// ---------------------------------------------------------------------------

#[test]
fn network_methods_reject_bad_params_in_chinese() {
    let (svc, _home) = new_service();

    for (method, params) in [
        ("zlib.login", json!({"email": "a@b.c"})),
        ("zlib.search", json!({})),
        ("download.run", json!({})),
        ("mail.test", json!({})),
        ("mail.magic", json!({})),
        ("llm.provider.test", json!({})),
        ("backup.webdav.test", json!({})),
        ("backup.webdav.upload", json!({})),
        ("backup.webdav.download", json!({})),
        ("backup.webdav.list", json!({})),
    ] {
        let value = call(&svc, method, params.clone());
        let message = assert_chinese_error(&value, method);
        assert_no_secrets(&value, method);
        eprintln!("  {method} → {message}");
    }
}

#[test]
fn sources_param_validation() {
    let (svc, _home) = new_service();

    for (method, params) in [
        ("sources.search", json!({"keyword": "x"})),
        ("sources.book_info", json!({"source_id": "s"})),
        ("sources.toc", json!({"source_id": "s"})),
        ("sources.content", json!({"source_id": "s"})),
        ("sources.get", json!({"id": "none"})),
        ("sources.save", json!({"rule_json": "{"})),
        ("zlib.address.refresh", json!({"method": "not-a-method"})),
    ] {
        let value = call(&svc, method, params);
        assert_chinese_error(&value, method);
    }
}
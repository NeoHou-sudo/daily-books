//! 书源 / 章节缓存 / 备份记录 的集成测试。

use dailybooks_store::*;
use serde_json::json;

fn source(id: &str, name: &str, group: &str, rule: &str) -> BookSource {
    BookSource {
        id: id.to_string(),
        name: name.to_string(),
        group_name: group.to_string(),
        enabled: true,
        rule_json: rule.to_string(),
        updated_at: 0.0,
    }
}

#[test]
fn source_crud_and_toggle() {
    let conn = in_memory().unwrap();
    assert!(list_sources(&conn).unwrap().is_empty());
    assert_eq!(get_source(&conn, "缺失").unwrap(), None);

    let rule = r#"{"id":"s1","name":"示例书源","base_url":"https://example.com"}"#;
    let id = save_source(&conn, &source("s1", "示例书源", "默认", rule)).unwrap();
    assert_eq!(id, "s1");

    let full = get_source(&conn, "s1").unwrap().unwrap();
    assert_eq!(full.name, "示例书源");
    assert_eq!(full.group_name, "默认");
    assert!(full.enabled);
    assert_eq!(full.rule_json, rule);
    assert!(full.updated_at > 0.0);

    let list = list_sources(&conn).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "s1");
    assert_eq!(list[0].name, "示例书源");
    assert_eq!(list[0].group_name, "默认");
    assert!(list[0].enabled);

    // upsert 同 id 更新
    let id2 = save_source(&conn, &source("s1", "示例书源 v2", "精选", rule)).unwrap();
    assert_eq!(id2, "s1");
    let updated = get_source(&conn, "s1").unwrap().unwrap();
    assert_eq!(updated.name, "示例书源 v2");
    assert_eq!(updated.group_name, "精选");
    assert_eq!(list_sources(&conn).unwrap().len(), 1, "不应多出一行");

    // enabled 切换
    toggle_source(&conn, "s1", false).unwrap();
    assert!(!get_source(&conn, "s1").unwrap().unwrap().enabled);
    toggle_source(&conn, "s1", true).unwrap();
    assert!(get_source(&conn, "s1").unwrap().unwrap().enabled);
    assert!(toggle_source(&conn, "不存在", true).is_err());

    // 空 id / 空 name / 空 rule_json
    let rule2 = r#"{"base_url":"https://no-id.example"}"#;
    let auto_id = save_source(&conn, &source("", "", "", rule2)).unwrap();
    assert!(auto_id.starts_with("src-"));
    assert_eq!(
        save_source(&conn, &source("", "", "", rule2)).unwrap(),
        auto_id,
        "同样的规则应生成稳定 id"
    );
    assert_eq!(get_source(&conn, &auto_id).unwrap().unwrap().name, auto_id);
    assert!(save_source(&conn, &source("x", "x", "", "   ")).is_err());

    // 删除
    assert!(delete_source(&conn, "s1").unwrap());
    assert!(!delete_source(&conn, "s1").unwrap());
    assert_eq!(get_source(&conn, "s1").unwrap(), None);
    assert_eq!(list_sources(&conn).unwrap().len(), 1);
}

#[test]
fn import_sources_skips_duplicates_and_invalid() {
    let conn = in_memory().unwrap();
    let rules = json!([
        {
            "id": "legado-1",
            "name": "书源甲",
            "group": "精选",
            "enabled": true,
            "base_url": "https://a.example",
            "search": {"url": "https://a.example/search?q={{key}}"}
        },
        {
            "id": "legado-2",
            "name": "书源乙",
            "group_name": "备用",
            "enabled": 0,
            "rule_json": "{\"base_url\":\"https://b.example\"}"
        },
        {
            "name": "无 id 书源",
            "base_url": "https://c.example"
        },
        123
    ]);

    let first = import_sources(&conn, &rules).unwrap();
    assert_eq!(first.imported, 3);
    assert_eq!(first.skipped, 1, "数字项算跳过");

    let list = list_sources(&conn).unwrap();
    assert_eq!(list.len(), 3);
    let by_name = |name: &str| {
        list.iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("缺少书源 {name}"))
            .clone()
    };
    let a = by_name("书源甲");
    assert_eq!(a.id, "legado-1");
    assert_eq!(a.group_name, "精选");
    assert!(a.enabled);
    let full_a = get_source(&conn, "legado-1").unwrap().unwrap();
    assert!(full_a.rule_json.contains("https://a.example/search"));
    assert!(full_a.rule_json.contains("legado-1"), "整对象作为 rule_json 保存");

    let b = by_name("书源乙");
    assert_eq!(b.id, "legado-2");
    assert_eq!(b.group_name, "备用");
    assert!(!b.enabled);
    assert_eq!(
        get_source(&conn, "legado-2").unwrap().unwrap().rule_json,
        r#"{"base_url":"https://b.example"}"#,
        "record 形状直接取 rule_json"
    );

    let c = by_name("无 id 书源");
    assert!(c.id.starts_with("src-"));

    // 重复导入：全部跳过
    let second = import_sources(&conn, &rules).unwrap();
    assert_eq!(second.imported, 0);
    assert_eq!(second.skipped, 4);
    assert_eq!(list_sources(&conn).unwrap().len(), 3);

    // JSON 字符串入参（数组 / 单个对象 / 非法 JSON）
    let json_array = r#"[{"id":"legado-3","name":"书源丙","rule_json":"{}"}]"#;
    let third = import_sources_json(&conn, json_array).unwrap();
    assert_eq!(third, SourceImportResult { imported: 1, skipped: 0 });
    let single = import_sources(&conn, &json!({"id":"legado-4","name":"书源丁","rule_json":"{}"})).unwrap();
    assert_eq!(single.imported, 1);
    assert!(import_sources_json(&conn, "{not json").is_err());
    assert!(import_sources(&conn, &json!(42)).is_err());
    assert_eq!(list_sources(&conn).unwrap().len(), 5);

    // 数组元素是字符串 JSON
    let mixed = import_sources(
        &conn,
        &json!([
            "{\"id\":\"legado-5\",\"name\":\"书源戊\",\"rule_json\":\"{}\"}",
            "{bad item"
        ]),
    )
    .unwrap();
    assert_eq!(mixed.imported, 1);
    assert_eq!(mixed.skipped, 1);
}

#[test]
fn chapter_cache_put_get_clear() {
    let conn = in_memory().unwrap();
    assert_eq!(
        get_chapter_cache(&conn, "s1", "https://b/1", 0).unwrap(),
        None
    );

    let mut e = ChapterCacheEntry {
        source_id: "s1".into(),
        book_url: "https://b/1".into(),
        chapter_index: 0,
        title: "第一章".into(),
        content: "正文一".into(),
        cached_at: 0.0,
    };
    put_chapter_cache(&conn, &e).unwrap();
    let got = get_chapter_cache(&conn, "s1", "https://b/1", 0).unwrap().unwrap();
    assert_eq!(got.title, "第一章");
    assert_eq!(got.content, "正文一");
    assert!(got.cached_at > 0.0);

    // 覆盖更新
    e.title = "第一章（改）".into();
    e.content = "正文一（改）".into();
    e.cached_at = 1234.0;
    put_chapter_cache(&conn, &e).unwrap();
    let got = get_chapter_cache(&conn, "s1", "https://b/1", 0).unwrap().unwrap();
    assert_eq!(got.title, "第一章（改）");
    assert_eq!(got.cached_at, 1234.0);

    put_chapter_cache(
        &conn,
        &ChapterCacheEntry {
            source_id: "s1".into(),
            book_url: "https://b/1".into(),
            chapter_index: 1,
            title: "第二章".into(),
            content: "正文二".into(),
            ..Default::default()
        },
    )
    .unwrap();
    put_chapter_cache(
        &conn,
        &ChapterCacheEntry {
            source_id: "s2".into(),
            book_url: "https://b/2".into(),
            chapter_index: 0,
            title: "另一本".into(),
            content: "另一源".into(),
            ..Default::default()
        },
    )
    .unwrap();

    // 按 source + book_url 清
    let removed = clear_chapter_cache(&conn, Some("s1"), Some("https://b/1")).unwrap();
    assert_eq!(removed, 2);
    assert_eq!(get_chapter_cache(&conn, "s1", "https://b/1", 0).unwrap(), None);
    assert!(get_chapter_cache(&conn, "s2", "https://b/2", 0).unwrap().is_some());

    // 按 source 清；空串当作不限制
    put_chapter_cache(
        &conn,
        &ChapterCacheEntry {
            source_id: "s2".into(),
            book_url: "https://b/2".into(),
            chapter_index: 1,
            title: "x".into(),
            content: "y".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let removed = clear_chapter_cache(&conn, Some("s2"), Some("  ")).unwrap();
    assert_eq!(removed, 2);

    // 清空全部
    put_chapter_cache(&conn, &e).unwrap();
    let removed = clear_chapter_cache(&conn, None, None).unwrap();
    assert_eq!(removed, 1);
    assert_eq!(clear_chapter_cache(&conn, None, None).unwrap(), 0);

    // 参数校验
    let mut bad = e.clone();
    bad.source_id = " ".into();
    assert!(put_chapter_cache(&conn, &bad).is_err());
}

#[test]
fn backups_crud() {
    let conn = in_memory().unwrap();
    assert!(list_backups(&conn).unwrap().is_empty());

    let id1 = insert_backup(
        &conn,
        &NewBackup {
            path: "/data/backups/dailybooks-20261225.zip".into(),
            size: 2048,
            created_at: 500.0,
            ..Default::default()
        },
    )
    .unwrap();
    let id2 = insert_backup(
        &conn,
        &NewBackup {
            kind: "webdav".into(),
            path: "/data/backups/upload.zip".into(),
            remote_path: "/daily-books/dailybooks-20261225.zip".into(),
            size: 4096,
            created_at: 1000.0,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(id2 > id1);

    let rows = list_backups(&conn).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, id2, "按 created_at 倒序：1000 的排在 500 前面");
    let r1 = rows.iter().find(|r| r.id == id1).unwrap();
    assert_eq!(r1.kind, "local", "kind 空串默认 local");
    assert_eq!(r1.size, 2048);
    assert_eq!(r1.created_at, 500.0);
    let r2 = rows.iter().find(|r| r.id == id2).unwrap();
    assert_eq!(r2.kind, "webdav");
    assert_eq!(r2.remote_path, "/daily-books/dailybooks-20261225.zip");
    assert_eq!(r2.created_at, 1000.0);

    assert!(delete_backup(&conn, id1).unwrap());
    assert!(!delete_backup(&conn, id1).unwrap());
    assert_eq!(list_backups(&conn).unwrap().len(), 1);
}

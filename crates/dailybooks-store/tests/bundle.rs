//! 导出 / 迁移 bundle 的集成测试。

use dailybooks_store::*;
use rusqlite::Connection;
use serde_json::{json, Value};

fn seed_source(conn: &Connection) -> (i64, i64) {
    save_settings(
        conn,
        &json!({"book_count": 12, "theme": "dark", "explore_ratio": 0.3}),
    )
    .unwrap();

    conn.execute(
        "INSERT INTO catalog_books(title, author, category, year, publisher, language, extension, \
         rating, filesize, book_id, origin, updated_at, dedupe_key) \
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        (
            "诡秘之主",
            "爱潜水的乌贼",
            "男频网文",
            "2018",
            "",
            "中文",
            "epub",
            4.8,
            "2MB",
            "z1",
            "library",
            100.0,
            "",
        ),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO catalog_books(title, author, category, year, publisher, language, extension, \
         rating, filesize, book_id, origin, updated_at, dedupe_key) \
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        (
            "剑来",
            "烽火戏诸侯",
            "男频网文",
            "",
            "",
            "中文",
            "txt",
            4.5,
            "1MB",
            "z2",
            "downloads",
            100.0,
            "",
        ),
    )
    .unwrap();

    set_state(
        conn,
        "catalog_snapshot",
        &json!({
            "captured_at": "2026-12-25T10:00:00+0800",
            "library": [],
            "downloads": [],
            "zrecommend": [{"title": "三体", "author": "刘慈欣"}],
            "zlib_hot_queries": {"玄幻": [{"title": "完美世界", "rating": 5}]}
        }),
    )
    .unwrap();

    conn.execute(
        "INSERT INTO feedback(title_key, title, verdict, family, created_at) VALUES(?1, ?2, ?3, ?4, ?5)",
        ("剑来", "剑来", "like", "webnovel", 200.0),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO feedback(title_key, title, verdict, family, created_at) VALUES(?1, ?2, ?3, ?4, ?5)",
        ("某书", "某书", "dislike", "psychology", 100.0),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO tag_taste(tag_key, alpha, beta, updated_at) VALUES(?1, ?2, ?3, ?4)",
        ("genre:仙侠", 3.0, 1.5, 100.0),
    )
    .unwrap();

    let payload = json!({
        "day": "2026-12-25",
        "count": 1,
        "books": [{"title": "三体"}],
        "pool": [{"title": "候选池书"}]
    });
    conn.execute(
        "INSERT INTO booklists(day, count, payload, created_at) VALUES(?1, ?2, ?3, ?4)",
        (
            "2026-12-25",
            1_i64,
            serde_json::to_string(&payload).unwrap(),
            1000.0,
        ),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO booklists(day, count, payload, created_at) VALUES(?1, ?2, ?3, ?4)",
        (
            "2026-12-24",
            1_i64,
            serde_json::to_string(&json!({"day": "2026-12-24", "count": 1, "books": [{"title": "旧书"}]}))
                .unwrap(),
            900.0,
        ),
    )
    .unwrap();

    let now = now_secs();
    let cache_rows = [
        ("玄幻", "2026-12-25", r#"[{"title":"A"}]"#, now),
        ("玄幻", "2026-12-24", r#"[{"title":"旧"}]"#, now - 3600.0),
        ("过期", "2026-12-01", r#"[{"title":"过期"}]"#, now - 8.0 * 86400.0),
        ("空", "2026-12-25", "[]", now),
        ("另一", "2026-12-25", r#"[{"title":"B"}]"#, now - 100.0),
    ];
    for (keyword, day, payload, created_at) in cache_rows {
        conn.execute(
            "INSERT INTO search_cache(keyword, day, payload, created_at) VALUES(?1, ?2, ?3, ?4)",
            (keyword, day, payload, created_at),
        )
        .unwrap();
    }

    let b1 = add_book(
        conn,
        &NewBookshelfBook {
            book_key: "guimi".into(),
            title: "诡秘之主".into(),
            author: "爱潜水的乌贼".into(),
            cover: "https://img/guimi.jpg".into(),
            category: "男频网文".into(),
            family: "webnovel".into(),
            format: "epub".into(),
            file_path: "/books/guimi.epub".into(),
            source_id: "s1".into(),
            source_url: "https://s1/book/1".into(),
            group_name: "想读".into(),
            status: "reading".into(),
            starred: true,
            rating: 4.9,
            tags: json!(["克苏鲁", "蒸汽朋克"]),
            total_chapters: 100,
            word_count: 800_000,
            price: 42.5,
            price_source: "dangdang".into(),
        },
    )
    .unwrap();
    save_progress(
        conn,
        b1.id,
        &ProgressInput {
            chapter_index: Some(12),
            chapter_title: Some("第十二章".into()),
            page_index: Some(3),
            total_pages: Some(30),
            percent: Some(0.12),
            locator: Some("cfi:/1".into()),
        },
    )
    .unwrap();

    let b2 = add_book(
        conn,
        &NewBookshelfBook {
            book_key: "santi".into(),
            title: "三体".into(),
            status: "finished".into(),
            tags: json!(["科幻"]),
            ..Default::default()
        },
    )
    .unwrap();
    save_progress(
        conn,
        b2.id,
        &ProgressInput {
            chapter_index: Some(30),
            chapter_title: Some("尾声".into()),
            percent: Some(1.0),
            ..Default::default()
        },
    )
    .unwrap();

    // 会话：今天 600 秒 + 昨天 300 秒（直接插一行过去时间）
    let sid = start_session(conn, b1.id, 1).unwrap();
    end_session(conn, sid, 2, 600).unwrap();
    conn.execute(
        "INSERT INTO reading_sessions(book_id, started_at, ended_at, seconds, chapter_start, chapter_end) \
         VALUES(?1, ?2, ?3, 300, 0, 1)",
        (b1.id, now - 86400.0, now - 86400.0 + 300.0),
    )
    .unwrap();

    let rule1 = r#"{"id":"s1","name":"示例源甲","base_url":"https://example.com"}"#;
    save_source(
        conn,
        &BookSource {
            id: "s1".into(),
            name: "示例源甲".into(),
            group_name: "默认".into(),
            enabled: true,
            rule_json: rule1.into(),
            updated_at: 0.0,
        },
    )
    .unwrap();
    save_source(
        conn,
        &BookSource {
            id: "s2".into(),
            name: "示例源乙".into(),
            group_name: "精选".into(),
            enabled: false,
            rule_json: r#"{"id":"s2","base_url":"https://b.example"}"#.into(),
            updated_at: 0.0,
        },
    )
    .unwrap();

    (b1.id, b2.id)
}

fn table_count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
fn build_bundle_shape_safe_settings_and_v3_data() {
    let conn = in_memory().unwrap();
    let (b1_id, _b2_id) = seed_source(&conn);

    // 故意传一份带机密键 / 路径 / provider 引用的设置对象
    let full_settings = json!({
        "book_count": 12,
        "theme": "dark",
        "explore_ratio": 0.3,
        "llm_provider_id": "7",
        "admin_password_hash": "HASH-SECRET-VALUE",
        "session_secret": "SESSION-SECRET-VALUE",
        "webdav_url": "https://secret.example",
        "zlib_base": "https://secret-zlib.example"
    });
    let bundle = build_bundle(&conn, &full_settings, None).unwrap();

    assert_eq!(bundle["format"], "daily-books-bundle-v1");
    assert!(!bundle["version"].as_str().unwrap().is_empty());
    let exported = bundle["exported_at"].as_str().unwrap();
    assert_eq!(exported.len(), 19, "格式应为 YYYY-MM-DD HH:MM:SS");

    // 设置只保留白名单里的非机密项
    assert_eq!(
        bundle["settings"],
        json!({"book_count": 12, "theme": "dark", "explore_ratio": 0.3})
    );

    // catalog
    let catalog = bundle["catalog"].as_array().unwrap();
    assert_eq!(catalog.len(), 2);
    assert_eq!(catalog[0]["title"], "诡秘之主");
    assert_eq!(catalog[0]["rating"], 4.8);
    assert_eq!(catalog[1]["origin"], "downloads");

    // snapshot 来自 door_state
    assert_eq!(bundle["snapshot"]["zrecommend"][0]["title"], "三体");
    assert_eq!(
        bundle["snapshot"]["zlib_hot_queries"]["玄幻"][0]["title"],
        "完美世界"
    );
    assert_eq!(bundle["douban_pool"], json!([]));

    // feedback / tag_taste
    let feedback = bundle["feedback"].as_array().unwrap();
    assert_eq!(feedback.len(), 2);
    assert_eq!(feedback[0]["title"], "剑来", "按 created_at 倒序");
    let taste = bundle["tag_taste"].as_array().unwrap();
    assert_eq!(taste.len(), 1);
    assert_eq!(taste[0]["tag_key"], "genre:仙侠");
    assert_eq!(taste[0]["alpha"], 3.0);

    // booklists：保留 books 与 pool
    let booklists = bundle["booklists"].as_array().unwrap();
    assert_eq!(booklists.len(), 2);
    assert_eq!(booklists[0]["day"], "2026-12-25");
    assert_eq!(booklists[0]["count"], 1);
    assert_eq!(booklists[0]["books"][0]["title"], "三体");
    assert_eq!(booklists[0]["pool"][0]["title"], "候选池书");
    assert!(booklists[1].get("pool").is_none());

    // search_cache：每个关键词只留最新未过期且有结果的一份
    let cache = bundle["search_cache"].as_array().unwrap();
    assert_eq!(cache.len(), 2);
    assert_eq!(cache[0]["keyword"], "玄幻");
    assert_eq!(cache[0]["cards"][0]["title"], "A");
    assert_eq!(cache[1]["keyword"], "另一");

    // bookshelf
    let shelf = bundle["bookshelf"].as_array().unwrap();
    assert_eq!(shelf.len(), 2);
    let guimi = shelf.iter().find(|e| e["book_key"] == "guimi").unwrap();
    assert_eq!(guimi["title"], "诡秘之主");
    assert_eq!(guimi["group_name"], "想读");
    assert_eq!(guimi["status"], "reading");
    assert_eq!(guimi["starred"], true);
    assert_eq!(guimi["rating"], 4.9);
    assert_eq!(guimi["tags"], r#"["克苏鲁","蒸汽朋克"]"#);
    assert_eq!(guimi["total_chapters"], 100);
    assert_eq!(guimi["current_chapter"], 12);
    assert_eq!(guimi["progress"], 0.12);
    assert_eq!(guimi["file_path"], "/books/guimi.epub");
    let santi = shelf.iter().find(|e| e["book_key"] == "santi").unwrap();
    assert_eq!(santi["status"], "finished");
    assert!(santi["finished_at"].as_f64().unwrap() > 0.0);

    // progress
    let progress = bundle["progress"].as_array().unwrap();
    assert_eq!(progress.len(), 2);
    let gp = progress
        .iter()
        .find(|p| p["book_id"] == b1_id)
        .unwrap();
    assert_eq!(gp["book_key"], "guimi");
    assert_eq!(gp["chapter_index"], 12);
    assert_eq!(gp["chapter_title"], "第十二章");
    assert_eq!(gp["page_index"], 3);
    assert_eq!(gp["total_pages"], 30);
    assert_eq!(gp["percent"], 0.12);
    assert_eq!(gp["locator"], "cfi:/1");

    // reading_sessions
    let sessions = bundle["reading_sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let total_exported: i64 = sessions
        .iter()
        .map(|s| s["seconds"].as_i64().unwrap())
        .sum();
    assert_eq!(total_exported, 900);

    // sources
    let sources = bundle["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);
    let s1 = sources.iter().find(|s| s["id"] == "s1").unwrap();
    assert_eq!(s1["name"], "示例源甲");
    assert_eq!(s1["group_name"], "默认");
    assert_eq!(s1["enabled"], true);
    assert!(s1["rule_json"].as_str().unwrap().contains("example.com"));
    let s2 = sources.iter().find(|s| s["id"] == "s2").unwrap();
    assert_eq!(s2["enabled"], false);

    // 整个导出包里绝不能出现机密 / 机密键名 / 本机路径设置 / provider 引用
    let text = serde_json::to_string(&bundle).unwrap();
    for forbidden in [
        "HASH-SECRET-VALUE",
        "SESSION-SECRET-VALUE",
        "admin_password_hash",
        "session_secret",
        "llm_provider_id",
        "webdav_url",
        "secret-zlib.example",
    ] {
        assert!(!text.contains(forbidden), "导出包不应包含 {forbidden}");
    }

    // 带 douban_pool 的版本
    let with_pool = build_bundle_with_pool(
        &conn,
        &full_settings,
        Some(&json!({"zrecommend": [{"title": "显式快照"}], "zlib_hot_queries": {}})),
        Some(&json!([{"title": "豆瓣候选"}])),
    )
    .unwrap();
    assert_eq!(with_pool["douban_pool"][0]["title"], "豆瓣候选");
    assert_eq!(with_pool["snapshot"]["zrecommend"][0]["title"], "显式快照");
    assert_eq!(with_pool["snapshot"]["zlib_hot_queries"], json!({}));

    // build_bundle_auto 读数据库里的设置与快照
    let auto = build_bundle_auto(&conn).unwrap();
    assert_eq!(auto["settings"]["book_count"], 12);
    assert_eq!(auto["settings"]["theme"], "dark");
    assert_eq!(auto["snapshot"]["zrecommend"][0]["title"], "三体");
}

#[test]
fn import_bundle_roundtrip_and_idempotent() {
    let source = in_memory().unwrap();
    seed_source(&source);
    let settings = load_settings(&source).unwrap();
    let bundle = build_bundle(&source, &settings, None).unwrap();

    let target = in_memory().unwrap();
    let first = import_bundle(&target, &bundle).unwrap();
    assert_eq!(
        first,
        ImportCounts {
            settings: 1,
            catalog: 2,
            snapshot: 1,
            feedback: 2,
            tag_taste: 1,
            booklists: 2,
            search_cache: 2,
            bookshelf: 2,
            progress: 2,
            sources: 2,
            reading_sessions: 2,
            achievements: 0,
        }
    );

    // settings
    let loaded = load_settings(&target).unwrap();
    assert_eq!(loaded["book_count"], 12);
    assert_eq!(loaded["theme"], "dark");
    assert_eq!(loaded["explore_ratio"], 0.3);
    assert_eq!(
        loaded["tts_rate"], 1.0,
        "未导入的键应补上默认值（v3.14 起 tts_rate 是 0.5–2.0 倍速）"
    );

    // catalog
    assert_eq!(table_count(&target, "catalog_books"), 2);
    let (author, dedupe): (String, String) = target
        .query_row(
            "SELECT author, dedupe_key FROM catalog_books WHERE title = '诡秘之主'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(author, "爱潜水的乌贼");
    assert!(!dedupe.is_empty(), "导入时应按 core_key 填 dedupe_key");

    // snapshot
    let snap = get_state(&target, "catalog_snapshot").unwrap().unwrap();
    assert_eq!(snap["zrecommend"][0]["title"], "三体");
    assert_eq!(snap["zlib_hot_queries"]["玄幻"][0]["title"], "完美世界");

    // feedback / tag_taste
    assert_eq!(table_count(&target, "feedback"), 2);
    let verdict: String = target
        .query_row("SELECT verdict FROM feedback WHERE title_key = '剑来'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(verdict, "like");
    let (alpha, beta): (f64, f64) = target
        .query_row(
            "SELECT alpha, beta FROM tag_taste WHERE tag_key = 'genre:仙侠'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((alpha, beta), (3.0, 1.5));

    // booklists（含 pool）
    assert_eq!(table_count(&target, "booklists"), 2);
    let payload_text: String = target
        .query_row(
            "SELECT payload FROM booklists WHERE day = '2026-12-25'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let payload: Value = serde_json::from_str(&payload_text).unwrap();
    assert_eq!(payload["books"][0]["title"], "三体");
    assert_eq!(payload["pool"][0]["title"], "候选池书");

    // search_cache
    assert_eq!(table_count(&target, "search_cache"), 2);
    let cards_text: String = target
        .query_row(
            "SELECT payload FROM search_cache WHERE keyword = '玄幻' ORDER BY created_at DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let cards: Value = serde_json::from_str(&cards_text).unwrap();
    assert_eq!(cards[0]["title"], "A");

    // bookshelf
    let guimi = get_by_key(&target, "guimi").unwrap().unwrap();
    assert_eq!(guimi.title, "诡秘之主");
    assert_eq!(guimi.group_name, "想读");
    assert_eq!(guimi.status, "reading");
    assert!(guimi.starred);
    assert_eq!(guimi.rating, 4.9);
    assert_eq!(guimi.tags, r#"["克苏鲁","蒸汽朋克"]"#);
    assert_eq!(guimi.total_chapters, 100);
    assert_eq!(guimi.current_chapter, 12);
    assert_eq!(guimi.progress, 0.12);
    assert_eq!(guimi.file_path, "/books/guimi.epub");
    assert_eq!(guimi.source_id, "s1");
    let santi = get_by_key(&target, "santi").unwrap().unwrap();
    assert_eq!(santi.status, "finished");
    assert!(santi.finished_at > 0.0);
    assert_eq!(santi.progress, 1.0);

    // progress 映射到了新的 book_id
    let gp = get_progress(&target, guimi.id).unwrap().unwrap();
    assert_eq!(gp.chapter_index, 12);
    assert_eq!(gp.chapter_title, "第十二章");
    assert_eq!(gp.page_index, 3);
    assert_eq!(gp.total_pages, 30);
    assert_eq!(gp.percent, 0.12);
    assert_eq!(gp.locator, "cfi:/1");
    let sp = get_progress(&target, santi.id).unwrap().unwrap();
    assert_eq!(sp.percent, 1.0);
    assert_eq!(sp.chapter_index, 30);

    // reading_sessions 与统计
    assert_eq!(table_count(&target, "reading_sessions"), 2);
    let rs = reading_stats(&target).unwrap();
    assert_eq!(rs.total_seconds, 900);
    assert_eq!(rs.finished_books, 1);

    // sources
    let sources = list_sources(&target).unwrap();
    assert_eq!(sources.len(), 2);
    let s1 = get_source(&target, "s1").unwrap().unwrap();
    assert_eq!(s1.name, "示例源甲");
    assert_eq!(s1.group_name, "默认");
    assert!(s1.enabled);
    assert!(s1.rule_json.contains("example.com"));
    let s2 = get_source(&target, "s2").unwrap().unwrap();
    assert!(!s2.enabled);
    assert_eq!(s2.group_name, "精选");

    // 第二次导入：幂等，行数不变；会话按内容去重，计数为 0
    let tables = [
        "catalog_books",
        "feedback",
        "tag_taste",
        "booklists",
        "search_cache",
        "bookshelf",
        "reading_progress",
        "reading_sessions",
        "book_sources",
    ];
    let before: Vec<i64> = tables.iter().map(|t| table_count(&target, t)).collect();
    let second = import_bundle(&target, &bundle).unwrap();
    assert_eq!(second.catalog, 2);
    assert_eq!(second.feedback, 2);
    assert_eq!(second.tag_taste, 1);
    assert_eq!(second.booklists, 2);
    assert_eq!(second.search_cache, 2);
    assert_eq!(second.bookshelf, 2);
    assert_eq!(second.progress, 2);
    assert_eq!(second.sources, 2);
    assert_eq!(second.reading_sessions, 0, "会话按内容去重");
    let after: Vec<i64> = tables.iter().map(|t| table_count(&target, t)).collect();
    assert_eq!(before, after, "重复导入不应产生重复行");

    // 评论 / 进度 / 会话数值保持一致
    assert_eq!(reading_stats(&target).unwrap().total_seconds, 900);
    assert_eq!(
        get_by_key(&target, "guimi").unwrap().unwrap().id,
        guimi.id
    );
}

#[test]
fn import_maps_existing_book_ids_by_book_key() {
    let source = in_memory().unwrap();
    seed_source(&source);
    let bundle = build_bundle(&source, &load_settings(&source).unwrap(), None).unwrap();

    // 目标库已有两本占位书 + 同 key 的「诡秘之主」（id 与源库不同）
    let target = in_memory().unwrap();
    for name in ["占位一", "占位二"] {
        add_book(
            &target,
            &NewBookshelfBook {
                book_key: name.into(),
                title: name.into(),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let local = add_book(
        &target,
        &NewBookshelfBook {
            book_key: "guimi".into(),
            title: "本地旧标题".into(),
            status: "dropped".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_ne!(local.id, 1, "本地 id 应与源库不同，才能验证映射");

    let counts = import_bundle(&target, &bundle).unwrap();
    assert_eq!(counts.bookshelf, 2);
    assert_eq!(table_count(&target, "bookshelf"), 4, "不重复插入同 key 书");
    let restored = get_by_key(&target, "guimi").unwrap().unwrap();
    assert_eq!(restored.id, local.id, "保留本地书架行 id");
    assert_eq!(restored.title, "诡秘之主");
    assert_eq!(restored.status, "reading");
    assert_eq!(restored.progress, 0.12);

    let gp = get_progress(&target, local.id).unwrap().unwrap();
    assert_eq!(gp.chapter_index, 12);
    assert_eq!(gp.percent, 0.12);
    // 会话也挂到了映射后的本地 id
    let sessions_for_local: i64 = target
        .query_row(
            "SELECT COUNT(*) FROM reading_sessions WHERE book_id = ?1",
            [local.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sessions_for_local, 2);
    assert_eq!(reading_stats(&target).unwrap().total_seconds, 900);
}

#[test]
fn import_minimal_v2_bundle_and_outer_wrapper() {
    let bundle = json!({
        "format": "daily-books-bundle-v1",
        "version": "2.0.1",
        "exported_at": "2026-12-25 10:00:00",
        "settings": {
            "book_count": 8,
            "theme": "warm",
            "llm_provider_id": "1",
            "admin_password_hash": "hash"
        },
        "catalog": [{
            "id": 1,
            "title": "诡秘之主",
            "author": "爱潜水的乌贼",
            "category": "男频网文",
            "year": "",
            "publisher": "",
            "language": "",
            "extension": "epub",
            "rating": 4.8,
            "filesize": "",
            "book_id": "",
            "origin": "library"
        }],
        "snapshot": {
            "zrecommend": [{"title": "三体"}],
            "zlib_hot_queries": {"玄幻": [{"title": "完美世界"}]}
        },
        "douban_pool": [{"title": "豆瓣候选"}],
        "feedback": [{
            "title_key": "剑来",
            "title": "剑来",
            "verdict": "like",
            "family": "webnovel",
            "created_at": 200.0
        }],
        "tag_taste": [{"tag_key": "genre:仙侠", "alpha": 2.0, "beta": 1.0}],
        "booklists": [{"day": "2026-12-25", "count": 1, "books": [{"title": "三体"}]}],
        "search_cache": [{
            "keyword": "玄幻",
            "cards": [{"title": "A"}],
            "created_at": now_secs()
        }]
    });

    // 包一层 {"ok": true, "bundle": {...}}
    let wrapped = json!({"ok": true, "bundle": bundle});
    let target = in_memory().unwrap();
    let counts = import_bundle(&target, &wrapped).unwrap();
    assert_eq!(
        counts,
        ImportCounts {
            settings: 1,
            catalog: 1,
            snapshot: 1,
            feedback: 1,
            tag_taste: 1,
            booklists: 1,
            search_cache: 1,
            bookshelf: 0,
            progress: 0,
            sources: 0,
            reading_sessions: 0,
            achievements: 0,
        }
    );

    let loaded = load_settings(&target).unwrap();
    assert_eq!(loaded["book_count"], 8);
    assert_eq!(loaded["theme"], "warm");
    assert_eq!(loaded.get("llm_provider_id").unwrap(), "", "未导出的键为默认值");
    assert!(loaded.get("admin_password_hash").is_none());

    assert_eq!(table_count(&target, "catalog_books"), 1);
    assert_eq!(table_count(&target, "feedback"), 1);
    assert_eq!(table_count(&target, "tag_taste"), 1);
    assert_eq!(table_count(&target, "booklists"), 1);
    assert_eq!(table_count(&target, "search_cache"), 1);
    assert_eq!(table_count(&target, "bookshelf"), 0);
    assert_eq!(table_count(&target, "book_sources"), 0);
    assert_eq!(
        get_state(&target, "catalog_snapshot").unwrap().unwrap()["zrecommend"][0]["title"],
        "三体"
    );

    // 再导一次：行数不变；非会话块的计数仍为对应条数
    let again = import_bundle(&target, &wrapped).unwrap();
    assert_eq!(again.catalog, 1);
    assert_eq!(again.bookshelf, 0);
    assert_eq!(again.sources, 0);
    assert_eq!(again.reading_sessions, 0);
    assert_eq!(table_count(&target, "catalog_books"), 1);
    assert_eq!(table_count(&target, "booklists"), 1);

    // 非法入参
    assert!(import_bundle(&target, &json!("not an object")).is_err());
    assert!(import_bundle(&target, &json!([])).is_err());
}

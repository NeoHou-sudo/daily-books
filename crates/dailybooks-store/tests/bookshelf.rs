//! 书架 / 进度 / 会话 / 批量 / 统计 的集成测试（只用公开 API）。

use dailybooks_store::*;
use serde_json::json;

fn book(title: &str) -> NewBookshelfBook {
    NewBookshelfBook {
        title: title.to_string(),
        ..Default::default()
    }
}

#[test]
fn add_book_defaults_upsert_and_progress_row() {
    let conn = in_memory().unwrap();
    let mut input = book("三体");
    input.author = "刘慈欣".into();
    input.category = "科幻".into();
    input.family = "scifi".into();
    input.format = "epub".into();
    input.file_path = "/tmp/三体.epub".into();
    input.tags = json!([" 科幻 ", "", "硬科幻"]);
    input.total_chapters = 30;

    let entry = add_book(&conn, &input).unwrap();
    assert!(entry.id > 0);
    assert_eq!(entry.book_key, "三体", "book_key 为空时用标题兜底");
    assert_eq!(entry.title, "三体");
    assert_eq!(entry.author, "刘慈欣");
    assert_eq!(entry.group_name, "默认");
    assert_eq!(entry.status, "want");
    assert!(!entry.starred);
    assert_eq!(entry.rating, 0.0);
    assert_eq!(entry.tags, r#"["科幻","硬科幻"]"#);
    assert_eq!(entry.total_chapters, 30);
    assert_eq!(entry.current_chapter, 0);
    assert_eq!(entry.progress, 0.0);
    assert_eq!(entry.finished_at, 0.0);
    assert!(entry.added_at > 0.0);
    assert!(entry.updated_at > 0.0);

    // 同时创建空的 reading_progress 行
    let p = get_progress(&conn, entry.id).unwrap().expect("应有空进度行");
    assert_eq!(p.chapter_index, 0);
    assert_eq!(p.percent, 0.0);
    assert_eq!(p.updated_at, 0.0);

    // 改一些用户状态，再重复读同一本书
    update_book(
        &conn,
        entry.id,
        &BookshelfPatch {
            group_name: Some("想读".into()),
            status: Some("reading".into()),
            ..Default::default()
        },
    )
    .unwrap();
    save_progress(
        &conn,
        entry.id,
        &ProgressInput {
            chapter_index: Some(7),
            percent: Some(0.25),
            ..Default::default()
        },
    )
    .unwrap();

    let mut again = book("三体");
    again.book_key = "自定义key".into();
    let e1 = add_book(&conn, &again).unwrap();
    assert_ne!(e1.id, entry.id, "不同 book_key 应是新条目");

    // 同 book_key 再次加入：补元数据，但不重置分组/状态/进度/标签
    let mut dup = book("三体（修订）");
    dup.book_key = "三体".into();
    dup.author = "刘慈欣".into();
    dup.cover = "https://img/cover.jpg".into();
    dup.tags = json!([]);
    dup.status = "want".into();
    let merged = add_book(&conn, &dup).unwrap();
    assert_eq!(merged.id, entry.id, "同 book_key 应复用原行");
    assert_eq!(merged.title, "三体（修订）");
    assert_eq!(merged.cover, "https://img/cover.jpg");
    assert_eq!(merged.group_name, "想读", "分组不被空值重置");
    assert_eq!(merged.status, "want", "显式 status 可覆盖");
    assert_eq!(merged.tags, r#"["科幻","硬科幻"]"#, "空 tags 不清掉原标签");
    assert_eq!(merged.current_chapter, 7, "进度不重置");
    assert_eq!(merged.progress, 0.25);
    assert_eq!(
        get_progress(&conn, entry.id).unwrap().unwrap().chapter_index,
        7
    );

    let all = list_bookshelf(&conn, &BookshelfFilter::default()).unwrap();
    assert_eq!(all.len(), 2);
}

#[test]
fn add_book_validation_and_explicit_fields() {
    let conn = in_memory().unwrap();
    assert!(add_book(&conn, &book("   ")).is_err());
    let mut bad = book("书");
    bad.status = "unknown".into();
    assert!(add_book(&conn, &bad).is_err());

    let mut ok = book("书");
    ok.book_key = "k1".into();
    ok.group_name = "想读".into();
    ok.status = "finished".into();
    ok.starred = true;
    ok.rating = 4.5;
    ok.format = "pdf".into();
    ok.file_path = "/tmp/a.pdf".into();
    ok.source_id = "src1".into();
    ok.source_url = "https://example.com/book/1".into();
    ok.total_chapters = 12;
    let entry = add_book(&conn, &ok).unwrap();
    assert_eq!(entry.book_key, "k1");
    assert_eq!(entry.group_name, "想读");
    assert_eq!(entry.status, "finished");
    assert!(entry.starred);
    assert_eq!(entry.rating, 4.5);
    assert_eq!(entry.format, "pdf");
    assert_eq!(entry.file_path, "/tmp/a.pdf");
    assert_eq!(entry.source_id, "src1");
    assert_eq!(entry.source_url, "https://example.com/book/1");
    assert!(entry.finished_at > 0.0, "直接以 finished 加入也要写 finished_at");
}

#[test]
fn list_filter_and_sort() {
    let conn = in_memory().unwrap();

    let mut a = book("Beta");
    a.author = "Zed".into();
    a.status = "reading".into();
    a.starred = true;
    a.rating = 4.0;
    let b1 = add_book(&conn, &a).unwrap();

    let mut b = book("Alpha");
    b.author = "Amy".into();
    b.group_name = "想读".into();
    let b2 = add_book(&conn, &b).unwrap();

    let mut c = book("Gamma");
    c.author = "Bob".into();
    c.group_name = "想读".into();
    c.status = "finished".into();
    c.starred = true;
    let b3 = add_book(&conn, &c).unwrap();

    // 先保存进度（会刷新 updated_at），再手工改时间戳，方便断言排序
    save_progress(
        &conn,
        b1.id,
        &ProgressInput {
            chapter_index: Some(3),
            percent: Some(0.4),
            ..Default::default()
        },
    )
    .unwrap();
    conn.execute(
        "UPDATE bookshelf SET added_at = 100, updated_at = 1000 WHERE id = ?1",
        [b1.id],
    )
    .unwrap();
    conn.execute(
        "UPDATE bookshelf SET added_at = 200, updated_at = 2000 WHERE id = ?1",
        [b2.id],
    )
    .unwrap();
    conn.execute(
        "UPDATE bookshelf SET added_at = 300, updated_at = 3000 WHERE id = ?1",
        [b3.id],
    )
    .unwrap();
    conn.execute(
        "UPDATE reading_progress SET updated_at = 500 WHERE book_id = ?1",
        [b1.id],
    )
    .unwrap();

    let titles = |filter: BookshelfFilter| -> Vec<String> {
        list_bookshelf(&conn, &filter)
            .unwrap()
            .into_iter()
            .map(|e| e.title)
            .collect()
    };

    // 默认：updated DESC
    assert_eq!(titles(BookshelfFilter::default()), vec!["Gamma", "Alpha", "Beta"]);

    // 过滤：分组 / 状态 / 星标 / 搜索
    assert_eq!(
        titles(BookshelfFilter {
            group: Some("想读".into()),
            ..Default::default()
        }),
        vec!["Gamma", "Alpha"]
    );
    assert_eq!(
        titles(BookshelfFilter {
            status: Some("reading".into()),
            ..Default::default()
        }),
        vec!["Beta"]
    );
    assert_eq!(
        titles(BookshelfFilter {
            status: Some("all".into()),
            ..Default::default()
        }),
        vec!["Gamma", "Alpha", "Beta"]
    );
    assert_eq!(
        titles(BookshelfFilter {
            starred: Some(true),
            ..Default::default()
        }),
        vec!["Gamma", "Beta"]
    );
    assert_eq!(
        titles(BookshelfFilter {
            starred: Some(false),
            ..Default::default()
        }),
        vec!["Alpha"]
    );
    assert_eq!(
        titles(BookshelfFilter {
            q: Some("alpha".into()),
            ..Default::default()
        }),
        vec!["Alpha"],
        "搜索标题不区分大小写"
    );
    assert_eq!(
        titles(BookshelfFilter {
            q: Some("amy".into()),
            ..Default::default()
        }),
        vec!["Alpha"],
        "搜索作者"
    );
    assert!(titles(BookshelfFilter {
        q: Some("不存在".into()),
        ..Default::default()
    })
    .is_empty());
    // LIKE 通配符按字面匹配
    assert!(titles(BookshelfFilter {
        q: Some("%".into()),
        ..Default::default()
    })
    .is_empty());

    // 排序
    let sort = |sort: &str, order: &str| -> Vec<String> {
        titles(BookshelfFilter {
            sort: Some(sort.into()),
            order: Some(order.into()),
            ..Default::default()
        })
    };
    assert_eq!(sort("updated", "asc"), vec!["Beta", "Alpha", "Gamma"]);
    assert_eq!(sort("added", "asc"), vec!["Beta", "Alpha", "Gamma"]);
    assert_eq!(sort("added", "desc"), vec!["Gamma", "Alpha", "Beta"]);
    assert_eq!(sort("title", "asc"), vec!["Alpha", "Beta", "Gamma"]);
    assert_eq!(sort("title", "desc"), vec!["Gamma", "Beta", "Alpha"]);
    assert_eq!(sort("author", "asc"), vec!["Alpha", "Gamma", "Beta"]);
    assert_eq!(sort("author", "desc"), vec!["Beta", "Gamma", "Alpha"]);
    assert_eq!(sort("progress", "desc")[0], "Beta");
    assert_eq!(sort("progress", "asc")[2], "Beta");
    assert_eq!(sort("last_read", "desc")[0], "Beta");
    // 未知 sort/order 回退默认
    assert_eq!(sort("bogus", "bogus"), vec!["Gamma", "Alpha", "Beta"]);

    // 组合过滤
    let combo = list_bookshelf(
        &conn,
        &BookshelfFilter {
            group: Some("想读".into()),
            starred: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(combo.len(), 1);
    assert_eq!(combo[0].title, "Gamma");

    // 分组数量：默认组排最前
    let gs = groups(&conn).unwrap();
    assert_eq!(
        gs,
        vec![
            GroupCount {
                name: "默认".into(),
                count: 1
            },
            GroupCount {
                name: "想读".into(),
                count: 2
            },
        ]
    );
}

#[test]
fn update_batch_and_remove() {
    let conn = in_memory().unwrap();
    let mut a = book("A");
    a.book_key = "ka".into();
    let e1 = add_book(&conn, &a).unwrap();
    let mut b = book("B");
    b.book_key = "kb".into();
    let e2 = add_book(&conn, &b).unwrap();

    // 全字段 patch
    let patched = update_book(
        &conn,
        e1.id,
        &BookshelfPatch {
            group_name: Some("归档".into()),
            status: Some("finished".into()),
            starred: Some(true),
            rating: Some(5.0),
            tags: Some(json!(["经典", "科幻"])),
            total_chapters: Some(99),
            title: Some("A2".into()),
            author: Some("作者".into()),
            cover: Some("cover".into()),
            file_path: Some("/tmp/a.epub".into()),
            format: Some("epub".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(patched.group_name, "归档");
    assert_eq!(patched.status, "finished");
    assert!(patched.starred);
    assert_eq!(patched.rating, 5.0);
    assert_eq!(patched.tags, r#"["经典","科幻"]"#);
    assert_eq!(patched.total_chapters, 99);
    assert_eq!(patched.title, "A2");
    assert_eq!(patched.author, "作者");
    assert_eq!(patched.cover, "cover");
    assert_eq!(patched.file_path, "/tmp/a.epub");
    assert_eq!(patched.format, "epub");
    assert!(patched.finished_at > 0.0);
    let finished_at = patched.finished_at;

    // 留在 finished 不刷新 finished_at
    let still = update_book(
        &conn,
        e1.id,
        &BookshelfPatch {
            rating: Some(4.0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(still.finished_at, finished_at);

    // 改回 reading 清空 finished_at
    let reading = update_book(
        &conn,
        e1.id,
        &BookshelfPatch {
            status: Some("reading".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(reading.finished_at, 0.0);

    // 空 patch 不改 updated_at
    let before = reading.updated_at;
    let unchanged = update_book(&conn, e1.id, &BookshelfPatch::default()).unwrap();
    assert_eq!(unchanged.updated_at, before);

    // 校验
    assert!(update_book(
        &conn,
        e1.id,
        &BookshelfPatch {
            status: Some("nope".into()),
            ..Default::default()
        }
    )
    .is_err());
    assert!(update_book(
        &conn,
        e1.id,
        &BookshelfPatch {
            title: Some("  ".into()),
            ..Default::default()
        }
    )
    .is_err());
    assert!(update_book(&conn, 99999, &BookshelfPatch::default()).is_err());

    // 批量更新：不存在的 id 跳过
    let affected = batch_update(
        &conn,
        &[e1.id, e2.id, 99999],
        &BookshelfPatch {
            group_name: Some("批量".into()),
            status: Some("dropped".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(affected, 2);
    assert_eq!(get_book(&conn, e1.id).unwrap().unwrap().group_name, "批量");
    assert_eq!(get_book(&conn, e2.id).unwrap().unwrap().status, "dropped");

    // 批量删除：不存在的 id 跳过；progress 级联删除
    assert!(get_progress(&conn, e2.id).unwrap().is_some());
    let deleted = batch_delete(&conn, &[e2.id, 99999]).unwrap();
    assert_eq!(deleted, 1);
    assert!(get_book(&conn, e2.id).unwrap().is_none());
    assert!(get_progress(&conn, e2.id).unwrap().is_none(), "进度行应一起删掉");

    assert!(remove_book(&conn, e1.id).unwrap());
    assert!(!remove_book(&conn, e1.id).unwrap());
    assert!(list_bookshelf(&conn, &BookshelfFilter::default())
        .unwrap()
        .is_empty());
}

#[test]
fn progress_upsert_partial_sync_and_auto_finish() {
    let conn = in_memory().unwrap();
    let entry = add_book(&conn, &book("进度书")).unwrap();

    // 全量保存
    let p = save_progress(
        &conn,
        entry.id,
        &ProgressInput {
            chapter_index: Some(4),
            chapter_title: Some("第四章 归零".into()),
            page_index: Some(2),
            total_pages: Some(20),
            percent: Some(0.2),
            locator: Some("epubcfi(/6/14!/4/2/2)".into()),
        },
    )
    .unwrap();
    assert_eq!(p.book_id, entry.id);
    assert_eq!(p.chapter_index, 4);
    assert_eq!(p.chapter_title, "第四章 归零");
    assert_eq!(p.page_index, 2);
    assert_eq!(p.total_pages, 20);
    assert_eq!(p.percent, 0.2);
    assert_eq!(p.locator, "epubcfi(/6/14!/4/2/2)");
    assert!(p.updated_at > 0.0);
    assert_eq!(get_progress(&conn, entry.id).unwrap().unwrap(), p);

    // 同步到书架行
    let shelf = get_book(&conn, entry.id).unwrap().unwrap();
    assert_eq!(shelf.current_chapter, 4);
    assert_eq!(shelf.progress, 0.2);
    assert_eq!(shelf.updated_at, p.updated_at);
    assert_eq!(shelf.status, "want", "未达标不自动改状态");

    // 部分保存：只传 page_index，其余沿用
    let p2 = save_progress(
        &conn,
        entry.id,
        &ProgressInput {
            page_index: Some(5),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p2.chapter_index, 4);
    assert_eq!(p2.chapter_title, "第四章 归零");
    assert_eq!(p2.page_index, 5);
    assert_eq!(p2.total_pages, 20);
    assert_eq!(p2.percent, 0.2);
    assert_eq!(p2.locator, "epubcfi(/6/14!/4/2/2)");

    // percent 超界会被夹到 0..1；NaN 不会写入
    let p3 = save_progress(
        &conn,
        entry.id,
        &ProgressInput {
            percent: Some(1.5),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p3.percent, 1.0);
    assert_eq!(get_book(&conn, entry.id).unwrap().unwrap().status, "finished");
    assert!(get_book(&conn, entry.id).unwrap().unwrap().finished_at > 0.0);

    // >= 0.995 也自动 finished（新建一本书）
    let e2 = add_book(&conn, &book("快读完")).unwrap();
    let p4 = save_progress(
        &conn,
        e2.id,
        &ProgressInput {
            chapter_index: Some(10),
            percent: Some(0.995),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p4.percent, 0.995);
    let e2_now = get_book(&conn, e2.id).unwrap().unwrap();
    assert_eq!(e2_now.status, "finished");
    assert!(e2_now.finished_at > 0.0);
    assert_eq!(e2_now.current_chapter, 10);

    // 主动标 finished 的 finished_at 不会被进度覆盖重写
    let e3 = add_book(
        &conn,
        &NewBookshelfBook {
            title: "已读完".into(),
            status: "finished".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let finished_at = e3.finished_at;
    save_progress(
        &conn,
        e3.id,
        &ProgressInput {
            percent: Some(1.0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        get_book(&conn, e3.id).unwrap().unwrap().finished_at,
        finished_at
    );

    // 只写 chapter_index 时不动 percent
    let p5 = save_progress(
        &conn,
        e2.id,
        &ProgressInput {
            chapter_index: Some(11),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p5.chapter_index, 11);
    assert_eq!(p5.percent, 0.995);

    // 不存在的书报错
    assert!(save_progress(&conn, 99999, &ProgressInput::default()).is_err());
    assert_eq!(get_progress(&conn, 99999).unwrap(), None);
}

#[test]
fn sessions_and_reading_stats() {
    let conn = in_memory().unwrap();
    let e1 = add_book(&conn, &book("书一")).unwrap();
    let mut e2_input = book("书二");
    e2_input.status = "finished".into();
    let _e2 = add_book(&conn, &e2_input).unwrap();

    assert!(start_session(&conn, 99999, 0).is_err());
    assert!(end_session(&conn, 99999, 0, 10).is_err());

    // 显式 seconds
    let sid = start_session(&conn, e1.id, 2).unwrap();
    assert!(sid > 0);
    end_session(&conn, sid, 5, 120).unwrap();

    let rs = reading_stats(&conn).unwrap();
    assert_eq!(rs.total_seconds, 120);
    assert_eq!(rs.today_seconds, 120);
    assert_eq!(rs.finished_books, 1);
    assert_eq!(rs.streak_days, 1);

    // seconds <= 0 时按 started_at 自动结算
    let sid2 = start_session(&conn, e1.id, 3).unwrap();
    conn.execute(
        "UPDATE reading_sessions SET started_at = started_at - 30 WHERE id = ?1",
        [sid2],
    )
    .unwrap();
    end_session(&conn, sid2, 0, 0).unwrap();
    let rs2 = reading_stats(&conn).unwrap();
    assert!(
        (rs2.total_seconds - 150).abs() <= 2,
        "应自动结算约 30 秒，实际 {}",
        rs2.total_seconds
    );
    // chapter=0 结束时应沿用 chapter_start=3
    let ch_end: i64 = conn
        .query_row(
            "SELECT chapter_end FROM reading_sessions WHERE id = ?1",
            [sid2],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ch_end, 3);

    // stats 汇总
    let st = stats(&conn).unwrap();
    assert_eq!(st.total, 2);
    assert_eq!(st.want, 1);
    assert_eq!(st.reading, 0);
    assert_eq!(st.finished, 1);
    assert_eq!(st.dropped, 0);
    assert_eq!(st.total_seconds, rs2.total_seconds);
    assert_eq!(st.today_seconds, rs2.today_seconds);
}

#[test]
fn reading_streak_days() {
    let conn = in_memory().unwrap();
    let e = add_book(&conn, &book("连续")).unwrap();
    let now = now_secs();
    let day = 86400.0;

    // 昨天 + 前天各一次（今天还没有）→ 连续 2 天
    for offset in [1.0, 2.0] {
        conn.execute(
            "INSERT INTO reading_sessions(book_id, started_at, ended_at, seconds, chapter_start, chapter_end) \
             VALUES(?1, ?2, ?2, 10, 0, 0)",
            (e.id, now - offset * day),
        )
        .unwrap();
    }
    let rs = reading_stats(&conn).unwrap();
    assert_eq!(rs.streak_days, 2);
    assert_eq!(rs.total_seconds, 20);
    assert_eq!(rs.today_seconds, 0);

    // 今天读一次 → 连续 3 天
    let sid = start_session(&conn, e.id, 1).unwrap();
    end_session(&conn, sid, 1, 5).unwrap();
    let rs = reading_stats(&conn).unwrap();
    assert_eq!(rs.streak_days, 3);
    assert_eq!(rs.today_seconds, 5);

    // 中间断一天（把前天的记录换成 4 天前）：昨天 + 今天 → 连续 2 天
    conn.execute(
        "UPDATE reading_sessions SET started_at = ?1, ended_at = ?1 WHERE started_at < ?2",
        (now - 4.0 * day, now - 1.5 * day),
    )
    .unwrap();
    let rs = reading_stats(&conn).unwrap();
    assert_eq!(rs.streak_days, 2);

    // 全部记录都很久以前 → 连续 0 天
    conn.execute(
        "UPDATE reading_sessions SET started_at = ?1, ended_at = ?1",
        [now - 10.0 * day],
    )
    .unwrap();
    assert_eq!(reading_stats(&conn).unwrap().streak_days, 0);
}

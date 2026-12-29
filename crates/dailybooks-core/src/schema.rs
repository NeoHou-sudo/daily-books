//! SQLite 表结构（v2 全部表 + v3 新增表）。`init()` 幂等，可在旧库上直接执行。

use rusqlite::Connection;

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS secrets (
    name       TEXT PRIMARY KEY,
    value_enc  BLOB NOT NULL,
    updated_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS llm_providers (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    kind       TEXT NOT NULL DEFAULT 'openai',
    base_url   TEXT NOT NULL,
    model      TEXT NOT NULL,
    key_enc    BLOB,
    enabled    INTEGER NOT NULL DEFAULT 1,
    created_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS mail_accounts (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    name         TEXT NOT NULL,
    email        TEXT NOT NULL,
    smtp_host    TEXT NOT NULL,
    smtp_port    INTEGER NOT NULL DEFAULT 465,
    imap_host    TEXT NOT NULL,
    imap_port    INTEGER NOT NULL DEFAULT 993,
    password_enc BLOB,
    use_ssl      INTEGER NOT NULL DEFAULT 1,
    created_at   REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS downloads (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id     TEXT NOT NULL DEFAULT '',
    title      TEXT NOT NULL,
    ok         INTEGER NOT NULL DEFAULT 0,
    file       TEXT NOT NULL DEFAULT '',
    ext        TEXT NOT NULL DEFAULT '',
    rating     REAL NOT NULL DEFAULT 0,
    size       INTEGER NOT NULL DEFAULT 0,
    error      TEXT NOT NULL DEFAULT '',
    created_at REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_downloads_created ON downloads(created_at DESC);

CREATE TABLE IF NOT EXISTS booklists (
    day         TEXT PRIMARY KEY,
    count       INTEGER NOT NULL,
    payload     TEXT NOT NULL,
    created_at  REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS door_state (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS catalog_books (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    title      TEXT NOT NULL,
    author     TEXT NOT NULL DEFAULT '',
    category   TEXT NOT NULL DEFAULT '其他',
    year       TEXT NOT NULL DEFAULT '',
    publisher  TEXT NOT NULL DEFAULT '',
    language   TEXT NOT NULL DEFAULT '',
    extension  TEXT NOT NULL DEFAULT '',
    rating     REAL NOT NULL DEFAULT 0,
    filesize   TEXT NOT NULL DEFAULT '',
    cover      TEXT NOT NULL DEFAULT '',
    book_id    TEXT NOT NULL DEFAULT '',
    origin     TEXT NOT NULL DEFAULT 'library',
    updated_at REAL NOT NULL DEFAULT 0,
    dedupe_key TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_catalog_category ON catalog_books(category);
CREATE INDEX IF NOT EXISTS idx_catalog_title ON catalog_books(title);
CREATE INDEX IF NOT EXISTS idx_catalog_dedupe ON catalog_books(dedupe_key);

CREATE TABLE IF NOT EXISTS feedback (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    title_key  TEXT NOT NULL,
    title      TEXT NOT NULL DEFAULT '',
    verdict    TEXT NOT NULL,
    family     TEXT NOT NULL DEFAULT '',
    created_at REAL NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_feedback_key ON feedback(title_key);

CREATE TABLE IF NOT EXISTS tag_taste (
    tag_key    TEXT PRIMARY KEY,
    alpha      REAL NOT NULL DEFAULT 1.0,
    beta       REAL NOT NULL DEFAULT 1.0,
    updated_at REAL NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS search_cache (
    keyword    TEXT NOT NULL,
    day        TEXT NOT NULL,
    payload    TEXT NOT NULL,
    created_at REAL NOT NULL,
    PRIMARY KEY (keyword, day)
);

CREATE TABLE IF NOT EXISTS rating_cache (
    cache_key  TEXT PRIMARY KEY,
    payload    TEXT NOT NULL,
    created_at REAL NOT NULL
);

-- ------------------------------------------------------------------ v3: 书架
CREATE TABLE IF NOT EXISTS bookshelf (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    book_key       TEXT NOT NULL UNIQUE,
    title          TEXT NOT NULL,
    author         TEXT NOT NULL DEFAULT '',
    cover          TEXT NOT NULL DEFAULT '',
    category       TEXT NOT NULL DEFAULT '',
    family         TEXT NOT NULL DEFAULT '',
    format         TEXT NOT NULL DEFAULT '',        -- epub | pdf | txt | online
    file_path      TEXT NOT NULL DEFAULT '',
    source_id      TEXT NOT NULL DEFAULT '',
    source_url     TEXT NOT NULL DEFAULT '',
    group_name     TEXT NOT NULL DEFAULT '默认',
    status         TEXT NOT NULL DEFAULT 'want',    -- want | reading | finished | dropped
    starred        INTEGER NOT NULL DEFAULT 0,
    rating         REAL NOT NULL DEFAULT 0,
    user_rating    REAL NOT NULL DEFAULT 0,        -- v3.10 AC5：用户自评分（0–5 星）
    rating_set     INTEGER NOT NULL DEFAULT 0,     -- 1 = 明确打过（含明确的 0 星）；0 = 从未打过
    tags           TEXT NOT NULL DEFAULT '[]',
    total_chapters INTEGER NOT NULL DEFAULT 0,
    current_chapter INTEGER NOT NULL DEFAULT 0,
    progress       REAL NOT NULL DEFAULT 0,
    added_at       REAL NOT NULL DEFAULT 0,
    updated_at     REAL NOT NULL DEFAULT 0,
    finished_at    REAL NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_bookshelf_group ON bookshelf(group_name);
CREATE INDEX IF NOT EXISTS idx_bookshelf_status ON bookshelf(status);
CREATE INDEX IF NOT EXISTS idx_bookshelf_updated ON bookshelf(updated_at DESC);

CREATE TABLE IF NOT EXISTS reading_progress (
    book_id       INTEGER PRIMARY KEY REFERENCES bookshelf(id) ON DELETE CASCADE,
    chapter_index INTEGER NOT NULL DEFAULT 0,
    chapter_title TEXT NOT NULL DEFAULT '',
    page_index    INTEGER NOT NULL DEFAULT 0,
    total_pages   INTEGER NOT NULL DEFAULT 0,
    percent       REAL NOT NULL DEFAULT 0,
    locator       TEXT NOT NULL DEFAULT '',         -- EPUB CFI / PDF 页码 / TXT 偏移
    updated_at    REAL NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS reading_sessions (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    book_id      INTEGER NOT NULL,
    started_at   REAL NOT NULL,
    ended_at     REAL NOT NULL DEFAULT 0,
    seconds      INTEGER NOT NULL DEFAULT 0,
    chapter_start INTEGER NOT NULL DEFAULT 0,
    chapter_end   INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_sessions_book ON reading_sessions(book_id);

-- v3.13：开源阅读（Legado）阅读时长的同步基线（book_key = 开源阅读书名 + 作者）。
CREATE TABLE IF NOT EXISTS legado_reading (
    book_key     TEXT PRIMARY KEY,
    baseline_ms  INTEGER NOT NULL DEFAULT 0,
    last_read_ms INTEGER NOT NULL DEFAULT 0,
    updated_at   REAL NOT NULL DEFAULT 0
);

-- ------------------------------------------------------------------ v3: 书源
CREATE TABLE IF NOT EXISTS book_sources (
    id         TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    group_name TEXT NOT NULL DEFAULT '',
    enabled    INTEGER NOT NULL DEFAULT 1,
    rule_json  TEXT NOT NULL,
    updated_at REAL NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS chapter_cache (
    source_id     TEXT NOT NULL,
    book_url      TEXT NOT NULL,
    chapter_index INTEGER NOT NULL,
    title         TEXT NOT NULL DEFAULT '',
    content       TEXT NOT NULL DEFAULT '',
    cached_at     REAL NOT NULL DEFAULT 0,
    PRIMARY KEY (source_id, book_url, chapter_index)
);

-- ------------------------------------------------------------------ v3: 备份
CREATE TABLE IF NOT EXISTS backups (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    kind       TEXT NOT NULL DEFAULT 'local',       -- local | webdav
    path       TEXT NOT NULL DEFAULT '',
    remote_path TEXT NOT NULL DEFAULT '',
    size       INTEGER NOT NULL DEFAULT 0,
    created_at REAL NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS schema_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- ------------------------------------------------------------------ v3.3: 搜索记录 / 豆瓣内容缓存
CREATE TABLE IF NOT EXISTS search_history (
    keyword TEXT PRIMARY KEY,
    ts      REAL NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS douban_content (
    title_key  TEXT PRIMARY KEY,
    url        TEXT NOT NULL DEFAULT '',
    summary    TEXT NOT NULL DEFAULT '',
    reviews    TEXT NOT NULL DEFAULT '[]',
    rating     REAL NOT NULL DEFAULT 0,
    votes      INTEGER NOT NULL DEFAULT 0,
    fetched_at REAL NOT NULL DEFAULT 0
);

-- v3.10 AC2: Z-Library 兜底内容（简介 / 评论 / book_id，按「书名|作者」键，30 天）
CREATE TABLE IF NOT EXISTS zlib_content (
    book_key    TEXT PRIMARY KEY,
    book_id      TEXT NOT NULL DEFAULT '',
    description  TEXT NOT NULL DEFAULT '',
    comments     TEXT NOT NULL DEFAULT '[]',
    fetched_at   REAL NOT NULL DEFAULT 0
);

-- v3.8 AC2 / AC3 / AC4: 推荐卡片补全缓存（封面 / 豆瓣评分，按「书名|作者」键）
CREATE TABLE IF NOT EXISTS card_cache (
    key        TEXT PRIMARY KEY,
    cover      TEXT NOT NULL DEFAULT '',
    rating     REAL NOT NULL DEFAULT 0,
    votes      INTEGER NOT NULL DEFAULT 0,
    url        TEXT NOT NULL DEFAULT '',
    author     TEXT NOT NULL DEFAULT '',
    fetched_at REAL NOT NULL DEFAULT 0
);

-- v3.11 AC3: 下载队列持久化（重启后排队中的任务自动继续）
CREATE TABLE IF NOT EXISTS download_queue (
    job_id      TEXT PRIMARY KEY,
    items       TEXT NOT NULL,          -- JSON: [{title, author, cover, format}]
    auto_shelve INTEGER NOT NULL DEFAULT 1,
    status      TEXT NOT NULL DEFAULT 'want',
    created_at  INTEGER NOT NULL
);
"#;

pub const SCHEMA_VERSION: &str = "3";

/// 幂等建表 + 旧库补列。调用方负责 `PRAGMA foreign_keys=ON`。
pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA)?;
    migrate(conn)?;
    let _ = conn.execute(
        "INSERT INTO schema_meta(key, value) VALUES('version', ?1) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [SCHEMA_VERSION],
    );
    Ok(())
}

/// 增量迁移：给旧库补上新增列 / 回填。不清库、不重灌。
pub fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    // v3.2「阅读生涯」：书架字数 / 书价，阅读会话字数与进度区间。
    ensure_column(
        conn,
        "bookshelf",
        "word_count",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "bookshelf", "price", "REAL NOT NULL DEFAULT 0")?;
    ensure_column(
        conn,
        "bookshelf",
        "price_source",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        conn,
        "reading_sessions",
        "words",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "reading_sessions",
        "percent_start",
        "REAL NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "reading_sessions",
        "percent_end",
        "REAL NOT NULL DEFAULT 0",
    )?;
    // 成就徽章（表不存在时建；已有则不动，幂等）。
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS achievements (
            id          TEXT PRIMARY KEY,
            unlocked_at REAL NOT NULL
        );
        CREATE TABLE IF NOT EXISTS search_history (
            keyword TEXT PRIMARY KEY,
            ts      REAL NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS douban_content (
            title_key  TEXT PRIMARY KEY,
            url        TEXT NOT NULL DEFAULT '',
            summary    TEXT NOT NULL DEFAULT '',
            reviews    TEXT NOT NULL DEFAULT '[]',
            rating     REAL NOT NULL DEFAULT 0,
            votes      INTEGER NOT NULL DEFAULT 0,
            fetched_at REAL NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS legado_reading (
            book_key     TEXT PRIMARY KEY,
            baseline_ms  INTEGER NOT NULL DEFAULT 0,
            last_read_ms INTEGER NOT NULL DEFAULT 0,
            updated_at   REAL NOT NULL DEFAULT 0
        );",
    )?;
    ensure_column(
        conn,
        "catalog_books",
        "dedupe_key",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    // v3.10 AC2：Z-Library 兜底内容缓存表（旧库补建，幂等）。
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS zlib_content (
            book_key    TEXT PRIMARY KEY,
            book_id      TEXT NOT NULL DEFAULT '',
            description  TEXT NOT NULL DEFAULT '',
            comments     TEXT NOT NULL DEFAULT '[]',
            fetched_at   REAL NOT NULL DEFAULT 0
        );",
    )?;
    // v3.4：目录封皮 + 豆瓣评分/评分人数（旧库增量补列，不清库）。
    ensure_column(conn, "catalog_books", "cover", "TEXT NOT NULL DEFAULT ''")?;
    // v3.6：下载记录带上作者与封皮（下载完成后进书架 / 推荐流都要用）。
    ensure_column(conn, "downloads", "author", "TEXT NOT NULL DEFAULT ''")?;
    // v3.10 AC5：用户自评分（0–5 星，0 星是明确的「我打了零分」，与「从未打过」区分）。
    ensure_column(conn, "bookshelf", "user_rating", "REAL NOT NULL DEFAULT 0")?;
    ensure_column(conn, "bookshelf", "rating_set", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "downloads", "cover", "TEXT NOT NULL DEFAULT ''")?;
    ensure_column(conn, "douban_content", "rating", "REAL NOT NULL DEFAULT 0")?;
    ensure_column(conn, "douban_content", "votes", "INTEGER NOT NULL DEFAULT 0")?;
    // v3.11 AC3：下载队列持久化表（旧库补建，幂等；重启后排队任务自动继续）。
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS download_queue (
            job_id      TEXT PRIMARY KEY,
            items       TEXT NOT NULL,
            auto_shelve INTEGER NOT NULL DEFAULT 1,
            status      TEXT NOT NULL DEFAULT 'want',
            created_at  INTEGER NOT NULL
        );",
    )?;
    let missing: i64 = conn.query_row(
        "SELECT COUNT(*) FROM catalog_books WHERE dedupe_key = ''",
        [],
        |r| r.get(0),
    )?;
    if missing > 0 {
        let rows: Vec<(i64, String)> = {
            let mut stmt =
                conn.prepare("SELECT id, title FROM catalog_books WHERE dedupe_key = ''")?;
            let mapped = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            mapped.filter_map(|r| r.ok()).collect()
        };
        for (id, title) in rows {
            let key = crate::taxonomy::core_key(&title);
            conn.execute(
                "UPDATE catalog_books SET dedupe_key = ?1 WHERE id = ?2",
                rusqlite::params![key, id],
            )?;
        }
    }
    Ok(())
}

/// 表里没有这一列就补上（兼容 v1/v2 的旧库）。
pub fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    decl: &str,
) -> rusqlite::Result<()> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql)?;
    let names: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .filter_map(|r| r.ok())
        .collect();
    if !names.iter().any(|n| n == column) {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl};"))?;
    }
    Ok(())
}

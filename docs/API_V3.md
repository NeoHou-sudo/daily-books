# v3 方法分发契约（桌面 Tauri / 安卓 FFI 共用）

统一入口：`dailybooks_service::dispatch(&AppService, method: &str, params: &Value) -> Value`
（Tauri 命令 `api(method, params)`、FFI `dailybooks_ffi_call(method, params_json)` 都调用它）。

- 成功：`{ "ok": true, ... }`
- 失败：`{ "ok": false, "error": "中文说明" }`
- `params` 缺省按 `{}` 处理；未知方法返回 `{ "ok": false, "error": "未知方法: ..." }`。

## 基础 / 设置

| method | params | 返回 |
|---|---|---|
| `app.info` | — | `{ok, name, version, data_home, db_path, platform}` |
| `settings.get` | — | `{ok, settings}`（不含机密键） |
| `settings.update` | 任意白名单字段 | `{ok, settings}`（合并后的完整设置） |
| `taste.list` | — | `{ok, items: [{tag_key, alpha, beta, bias}]}` |
| `taste.reset` | — | `{ok}` |

## 推荐书单（热路径纯本地）

| method | params | 返回 |
|---|---|---|
| `books.today` | `{count?}` | `{ok, day, count, books: [Book]}` |
| `books.refresh` | `{count?}` | 重新计算并落库，同上 |
| `books.reshuffle` | `{count?}` | 换一批，同上 |
| `books.refill` | `{only_remove?}` | 剔除已踩并补位，`{ok, day, count, books, refilled}` |
| `books.history` | `{limit?}` | `{ok, items: [{day, count, books}]}` |
| `books.fill_llm_why` | `{day?}` | 用已启用的大模型给当天书单补推荐语，`{ok, updated}`（不启用/失败时 `updated: 0`，不报错） |
| `books.detail` | `{title, url?}` | 豆瓣条目（简介 / 短评 / 出版信息 / 评分）+ 当当价格：`{ok, title, douban, dangdang, summary, reviews: [{author, rating, votes, date, url, text}], content_ready}`（v3.3 起 `summary` / `reviews` 有 30 天本地缓存） |
| `books.enrich_content` | `{day?}` | 给当天书单补齐豆瓣简介 / 短评（缓存 30 天），`{ok, enriched, failed, total}` |

## 推荐流（v3.1.1 起；v3.3 新增 `online` 阶段）

| method | params | 返回 |
|---|---|---|
| `feed.start` | `{count?}` | `{ok, session_id, count, books, has_more, phase}`；`phase` ∈ `online`（Z-Library 公开推荐） / `today`（为你推荐） / `catalog` / `downloads` / `done` |
| `feed.next` | `{session_id, count?}` | 同上（会话过期返回中文错误） |
| `feed.reset` | — | `{ok, cleared}` |

每本书字段：`title, author, category, rating, year, publisher, extension, language, zlib_url, source, source_label, why, cover`。
`source_label`：`Z-Library 推荐` / `Z-Library 热门` / 为你推荐（算法）/ `书库` / `下载记录`。
有今日算法书单时从 `today` 起步，否则从 `online` 起步；成人词表（`zlib_hide_adult`）与 CBZ（`zlib_hide_cbz`）在服务端过滤，已拥有的书不进 `online`。

## 口味反馈

| method | params | 返回 |
|---|---|---|
| `feedback.list` | — | `{ok, items: [FeedbackRow]}` |
| `feedback.set` | `{title, verdict: "like"\|"dislike", family?, title_key?}` | `{ok, title_key, verdict}` |
| `feedback.remove` | `{title_key}` | `{ok}` |
| `feedback.bias` | — | `{ok, family_bias: {family: 乘数}, disliked: N}` |

## 书库目录

| method | params | 返回 |
|---|---|---|
| `catalog.tags` | — | `{ok, tags: [{tag, count}]}`（含「全部」） |
| `catalog.formats` | — | `{ok, formats: [{ext, count}]}`（含 `ext:""` 全部） |
| `catalog.search` | `{tag?, q?, page?, page_size?, format?}` | `{ok, total, page, page_size, pages, books: [CatalogBook]}` |
| `catalog.import` | `{library: [...], downloads?: [...], snapshot?: {...}}` | `{ok, imported, skipped}` |
| `catalog.stats` | — | `{ok, total, by_category, last_import_at}` |
| `catalog.refresh_douban` | — | 抓豆瓣榜单并写缓存，`{ok, count}`（失败返回 ok:false） |

## 书架 / 阅读进度（v3 新增）

`BookshelfEntry`：`{id, book_key, title, author, cover, category, family, format, file_path, source_id, source_url, group_name, status, starred, rating, tags, total_chapters, current_chapter, progress, added_at, updated_at, finished_at, word_count, price, price_source}`（tags 为 JSON 字符串或数组；以 store 序列化为准）。

| method | params | 返回 |
|---|---|---|
| `bookshelf.list` | `{group?, status?, starred?, q?, sort?, order?}` | `{ok, items, total}` |
| `bookshelf.groups` | — | `{ok, items: [{name, count}]}` |
| `bookshelf.stats` | — | `{ok, total, want, reading, finished, dropped, total_seconds, today_seconds}` |
| `bookshelf.add` | `{title, author?, cover?, category?, family?, format?, file_path?, source_id?, source_url?, group_name?, status?, tags?, key?, total_chapters?, price?, price_source?, word_count?}` | `{ok, item}`（按 book_key upsert） |
| `bookshelf.get` | `{id}` | `{ok, item, progress}` |
| `bookshelf.update` | `{id, ...patch}` | `{ok, item}` |
| `bookshelf.remove` | `{id}` | `{ok}` |
| `bookshelf.batch` | `{ids: [], action: "update"\|"delete", patch?}` | `{ok, affected}` |
| `bookshelf.progress` | `{book_id, chapter_index?, chapter_title?, page_index?, total_pages?, percent?, locator?}` | `{ok, progress}` |
| `bookshelf.progress.get` | `{book_id}` | `{ok, progress}` |
| `bookshelf.session.start` | `{book_id, chapter_index?}` | `{ok, session_id}` |
| `bookshelf.session.end` | `{session_id, chapter_index?, seconds?}` | `{ok}` |
| `bookshelf.import_local` | `{path, title?, author?}` | 把本地 epub/pdf/txt 文件加入书架（format 由扩展名推断，字数按扩展名统计），`{ok, item}` |
| `bookshelf.fill_price` | `{id?, limit?}` | 给书架里缺价格的书按书名查当当补价，`{ok, updated, failed, skipped}` |
| `stats.lifetime` | — | 阅读生涯：`{ok, total_seconds, today_seconds, streak_days, books_total, books_finished, books_reading, words_read, money_saved, achievements}` |
| `reader.read_file` | `{path}` | `{ok, format, title, text?, base64?}`（txt 给 text，epub/pdf 给 base64） |

`BookshelfEntry` 在 v3.2 起多了三列：`word_count`（全书字数，PDF 记 0）、`price`（书价，元，0 表示取不到）、`price_source`（`douban` / `dangdang` / 空）。
`bookshelf.add` 可传 `price` / `price_source` / `word_count`；`price_source` 只在 `price > 0` 时保存，
`word_count` 不传且 `file_path` 非空时由服务端按扩展名自己算。

`stats.lifetime` 的 `achievements` 是 17 枚徽章（时长 / 读完本数 / 连续天数 / 节约金额 / 累计字数各若干），
每枚带 `id`、中文 `title` / `desc`、`unlocked_at`（未解锁为 0）、`progress`（0~1）、`current` 与 `target`。
调用时会自动评估并把新达成的徽章写进 `achievements` 表（幂等，不覆盖已有解锁时间）。

## Z-Library / 下载

| method | params | 返回 |
|---|---|---|
| `zlib.status` | — | `{ok, configured, email, address, address_source, quota}` |
| `zlib.login` | `{email, password}` | `{ok, email, address, quota}` |
| `zlib.logout` | — | `{ok, cleared: {catalog, search}}`（同时清 Z-Library 派生数据：目录行、公开推荐快照、搜索记录；书架 / 进度 / 已下载文件 / 下载记录不动） |
| `zlib.quota` | — | `{ok, used, limit, remaining, reset_text, checked_at}` |
| `zlib.address.refresh` | `{method?: "auto"\|"eapi"\|"mirror"}` | `{ok, address, source, candidates}` |
| `zlib.search` | `{keyword}` | `{ok, cards: [...], hidden, switched?}`（`hidden` = 按开关过滤掉的成人 / CBZ 条数） |
| `zlib.sync` | `{trigger?: "login"\|"manual"\|"feed", force?}` | 起后台线程立刻返回 `{ok, syncing: true, already}`；`trigger:"feed"` 且 6 小时内成功过 / 10 分钟内失败过时返回 `{ok, syncing:false, skipped:true}` |
| `zlib.sync_status` | — | `{ok, syncing, step, percent, counts: {library, downloads, zrecommend, popular}, failed: [中文], truncated, last_at, age_secs, attempt_age_secs, sync_done, quota}` |
| `zlib.search_history` | `{limit?}` | `{ok, items: [关键词]}`（最近搜索，新的在前） |
| `download.run` | `{titles: [...]}`（≤10） | 立即返回 `{ok, job_id, queued}`（额度读缓存，用完直接报错） |
| `download.status` | `{job_id}` | `{ok, job_id, state: "running"\|"done", done, total, results: [...], ok_count, error}` |
| `download.history` | `{limit?}` | `{ok, items: [...]}` |

## 隐私与授权（v3.3 新增）

| method | params | 返回 |
|---|---|---|
| `privacy.clear_history` | `{targets: ["downloads"\|"booklists"\|"search"\|"reading_sessions"]}` | `{ok, removed: {downloads, booklists, search, reading_sessions}}`（只删点名的表；不碰书架 / 进度 / 已下载文件） |

相关设置键（默认值）：`zlib_allow_library`(true)、`zlib_allow_downloads`(true)、`zlib_record_search`(false)、`zlib_hide_adult`(true)、`zlib_hide_cbz`(false)、`zlib_sync_done`(false)。
这些键不进备份导出（`BUNDLE_SAFE_SETTING_KEYS` 白名单只有旧键）。

## 大模型 / 邮箱

| method | params | 返回 |
|---|---|---|
| `llm.providers` | — | `{ok, providers: [{id, name, kind, base_url, model, enabled, has_key, key_mask}]}` |
| `llm.provider.save` | `{id?, name, kind, base_url, model, api_key?, enabled?}` | `{ok, id}` |
| `llm.provider.delete` | `{id}` | `{ok}` |
| `llm.provider.toggle` | `{id, enabled}` | `{ok, id, enabled}` |
| `llm.provider.test` | `{id}` | `{ok, model, reply, elapsed}` |
| `mail.accounts` | — | `{ok, accounts: [{id, name, email, smtp_host, smtp_port, imap_host, imap_port, has_password, use_ssl}]}` |
| `mail.account.save` | `{id?, name, email, smtp_host, smtp_port, imap_host, imap_port, password?, use_ssl?}` | `{ok, id}` |
| `mail.account.delete` | `{id}` | `{ok}` |
| `mail.test` | `{id}` | `{ok, smtp, imap, error}` |
| `mail.magic` | `{id, wait_seconds?}` | `{ok, address, elapsed, message}`（成功后写 door_state `mail_address`） |

## 书源（v3 新增）

| method | params | 返回 |
|---|---|---|
| `sources.list` | — | `{ok, items: [{id, name, group_name, enabled, updated_at}]}` |
| `sources.get` | `{id}` | `{ok, source}`（解析后的书源对象 + raw） |
| `sources.validate` | `{rule_json}` 或 `{source}` | `{ok, errors: [], source?}` |
| `sources.save` | `{rule_json}` 或 `{source}` | `{ok, id}` |
| `sources.delete` | `{id}` | `{ok}` |
| `sources.toggle` | `{id, enabled}` | `{ok}` |
| `sources.import` | `{rule_json: "数组或单个 JSON 字符串"}` 或 `{sources: [...]}` | `{ok, imported, skipped, errors}` |
| `sources.search` | `{source_id, keyword, page?}` | `{ok, items: [SearchResult]}` |
| `sources.book_info` | `{source_id, book_url}` | `{ok, book}` |
| `sources.toc` | `{source_id, book_url}` | `{ok, chapters}` |
| `sources.content` | `{source_id, book_url?, chapter_index?, chapter_url?, title?}` | `{ok, title, content, next_url, chapter_index, cached}` |
| `sources.clear_cache` | `{source_id?, book_url?}` | `{ok, removed}` |

`SearchResult`：`{title, author, cover, intro, kind, last_chapter, book_url, source_id}`；
`Chapter`：`{index, title, url, is_volume}`。

## TTS（v3 新增）

| method | params | 返回 |
|---|---|---|
| `tts.voices` | — | `{ok, voices: [{id, name, lang}]}` |
| `tts.play` | `{items: [{chapter_index, title, text}], voice?, rate?, auto_next?, source?: {source_id, book_url, total_chapters}}` | `{ok, state}`（后台线程朗读；带 source 时自动续下一章） |
| `tts.pause` / `tts.resume` / `tts.stop` | — | `{ok, state}` |
| `tts.status` | — | `{ok, state: {state: "idle"\|"speaking"\|"paused", book_id?, chapter_index?, chapter_title?, index?, total?}}` |
| `tts.settings` | `{enabled?, voice?, rate?, auto_next?}` | 写入 settings，`{ok, settings}` |

## 备份 / 同步（v3 新增）

| method | params | 返回 |
|---|---|---|
| `backup.local.create` | `{manual?}` | `{ok, file: {path, size, created_at, kind}}` |
| `backup.local.list` | — | `{ok, files: [...]}` |
| `backup.local.restore` | `{path}` | `{ok, restored: {...}}`（导入 data.json 到当前库；db 副本写到数据目录 `restored-daily-books.db`） |
| `backup.local.prune` | `{keep_days?}` | `{ok, removed}` |
| `backup.webdav.get` | — | `{ok, config: {url, username, has_password, dir, auto_sync, sync_mode}}` |
| `backup.webdav.set` | `{url?, username?, password?, dir?, auto_sync?, sync_mode?}` | `{ok}`（密码空串保留原值） |
| `backup.webdav.test` | — | `{ok, message}` |
| `backup.webdav.upload` | `{manual?: true}` | 先做本地备份再 PUT，`{ok, remote_path, file}` |
| `backup.webdav.download` | `{remote_name?}` | `{ok, file, restored}`（下载最近一份或指定文件并导入） |
| `backup.webdav.list` | — | `{ok, files: [{name, href, size, modified}]}` |

## 导入导出

| method | params | 返回 |
|---|---|---|
| `export.bundle` | — | 完整离线数据包（v2 `daily-books-bundle-v1` 兼容 + `bookshelf`/`sources`） |
| `import.bundle` | `{bundle}` | `{ok, counts}`（幂等导入） |

## Rust 门面契约（service / Tauri / FFI 之间）

```rust
// dailybooks-service
pub struct AppService { /* sqlite 连接工厂、配置、TTS 管理器等 */ }
impl AppService {
    /// data_home 为 None 时使用 core::config::data_home()；会创建目录并初始化数据库。
    pub fn new(data_home: Option<std::path::PathBuf>) -> Result<Self, String>;
    pub fn data_home(&self) -> std::path::PathBuf;
    /// 统一方法分发：成功返回含 ok:true 的 JSON，失败返回 {"ok":false,"error":"..."}。
    pub fn dispatch(&self, method: &str, params: &serde_json::Value) -> serde_json::Value;
}
```
（`dispatch` 绝不 panic；内部错误一律转 `{ok:false,error}`。）

## 时间字段

所有 `*_at` 字段为 Unix 秒（f64）；`day` 为 `YYYY-MM-DD`。

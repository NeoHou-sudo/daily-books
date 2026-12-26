# API 契约（v1）

所有接口挂在 `/api` 下，返回 JSON。除 `/api/auth/*` 外都要求会话 Cookie
`db_session`（登录后由服务端 `Set-Cookie`）。未登录返回 `401 {"ok": false, "error": "未登录"}`。

统一错误形状：`{"ok": false, "error": "<中文说明>"}`，HTTP 状态码见各接口。

---

## 认证

| 方法 | 路径 | 入参 | 返回 |
|---|---|---|---|
| GET | `/api/auth/status` | — | `{ok, initialised: bool, logged_in: bool}` |
| POST | `/api/auth/setup` | `{password}` | 首次设置管理密码；`409` 表示已初始化；仅接受本机（127.0.0.1/::1）请求，否则 `403` |
| POST | `/api/auth/login` | `{password}` | `{ok}`，成功时下发 Cookie；`401` 密码错 |
| POST | `/api/auth/logout` | — | `{ok}` |
| GET | `/api/auth/me` | — | `{ok, logged_in}` |

## 设置

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/settings` | 返回全部非机密设置 |
| PUT | `/api/settings` | 合并写入，白名单字段见 `config.DEFAULTS` |

关键字段：`book_count`（每日推荐本数，1–50）、`zlib_base`、`download_ext`、
`prefer_rating`、`catalog_page_size`、`llm_enabled`、`llm_provider_id`。

## Z-Library 账号与入口

| 方法 | 路径 | 入参 | 返回 |
|---|---|---|---|
| GET | `/api/zlib/status` | — | `{ok, configured, email, address, address_source, quota}` |
| POST | `/api/zlib/login` | `{email, password}` | 登录并验证；`{ok, email, address, quota}` |
| DELETE | `/api/zlib/login` | — | 清除已保存账号 `{ok}` |
| GET | `/api/zlib/quota` | — | `{ok, used, limit, remaining, reset_text, checked_at}` |
| POST | `/api/zlib/address/refresh` | `{method?: "auto"\|"eapi"\|"mirror"\|"mail"}` | `{ok, address, source, candidates: []}` |

`address_source` ∈ `config | eapi | mirror | seed | mail`。

## 邮箱（SMTP 发信 + IMAP 收信 → Magic Email 取入口）

| 方法 | 路径 | 入参 | 返回 |
|---|---|---|---|
| GET | `/api/mail/accounts` | — | **裸数组** `[{id, name, email, smtp_host, smtp_port, imap_host, imap_port, has_password, use_ssl}]` |
| POST | `/api/mail/accounts` | `{name, email, smtp_host, smtp_port, imap_host, imap_port, password, use_ssl}` | `{ok, id}`；`password` 空串表示保留原密码 |
| DELETE | `/api/mail/accounts/{id}` | — | `{ok}` |
| POST | `/api/mail/test` | `{id}` | `{ok, smtp: bool, imap: bool, error}` |
| POST | `/api/mail/magic` | `{id, wait_seconds?: 180}` | 发 Magic Email 给 `blackbox@z-library.so` 并轮询回信，返回 `{ok, address, elapsed, message}`；超时 `504` |

回信正文里的 Z-Library 个人入口用正则从邮件纯文本/HTML 中提取，并写入 door_state
（`set_door_state("mail_address", {...})`），随后 `/api/zlib/address/refresh` 会优先使用它。

## 大模型

| 方法 | 路径 | 入参 | 返回 |
|---|---|---|---|
| GET | `/api/llm/providers` | — | `{ok, providers: [{id, name, kind, base_url, model, enabled, has_key, key_mask}]}` |
| POST | `/api/llm/providers` | `{name, kind, base_url, model, api_key, enabled}` | `{ok, id}`；`api_key` 空串保留原值 |
| PUT | `/api/llm/providers/{id}` | 同 POST | `{ok, id}`；`api_key` 空串保留原密钥，也可用于启用/停用 |
| POST | `/api/llm/providers/{id}/enabled` | `?enabled=true\|false` | `{ok, id, enabled}` |
| DELETE | `/api/llm/providers/{id}` | — | `{ok}` |
| POST | `/api/llm/providers/{id}/test` | — | `{ok, model, reply, elapsed}`；失败 `400` 带 `error` |

`kind` ∈ `openai`（OpenAI 兼容：DeepSeek / Kimi / 通义 / 本地 Ollama 均可）| `anthropic`。

## 书单

| 方法 | 路径 | 入参 | 返回 |
|---|---|---|---|
| GET | `/api/books/today` | `?count=` 覆盖默认本数 | `{ok, day, count, books: [Book]}` |
| POST | `/api/books/refresh` | `{count?}` | 重新计算并落库 `{ok, day, count, books: [Book]}`；**纯本地毫秒级**，不发网络、不等大模型 |
| GET | `/api/books/history` | `?limit=14` | `[{day, count, books}]` |

`Book` 结构：
```json
{
  "title": "明亮的夜晚",
  "author": "崔恩荣",
  "source": "douban",
  "source_label": "豆瓣热榜",
  "category": "经典文学",
  "rating": 9.0,
  "votes": 84303,
  "note": "豆瓣标签·小说；★9.0（84303人评价）",
  "why": "LLM 生成的一句话推荐理由（未启用 LLM 时为空串）",
  "zlib_url": "https://z-lib.by/s/...?",
  "buy_links": [{"name": "豆瓣", "url": "..."}],
  "meta": "崔恩荣 / 叶蕾 / 台海出版社 / 2023-8"
}
```

## 口味反馈（喜欢 / 不感兴趣）

推荐算法会读取反馈来调整各方向的权重，并把「不感兴趣」的书永久剔除。

| 方法 | 路径 | 入参 | 返回 |
|---|---|---|---|
| GET | `/api/feedback` | — | `{ok, items: [{title_key, title, verdict, family, created_at}]}` |
| POST | `/api/feedback` | `{title, verdict: "like"\|"dislike", family?, title_key?}` | `{ok, title_key, verdict}`；同一本书重复提交会覆盖 |
| DELETE | `/api/feedback/{title_key}` | — | `{ok}` |
| GET | `/api/feedback/bias` | — | `{ok, family_bias: {family: 乘数}, disliked: N}` |

`family_bias` 是乘数（范围 0.5–1.8），推荐模块把它乘到 `INTEREST_WEIGHTS` 上再分配配额。

## 线上书库目录（前台点标签浏览）

| 方法 | 路径 | 入参 | 返回 |
|---|---|---|---|
| GET | `/api/catalog/tags` | — | **裸数组** `[{tag, count}]`，按数量降序，含「全部」 |
| GET | `/api/catalog` | `?tag=&q=&page=1&page_size=24` | `{ok, total, page, page_size, pages, books: [CatalogBook]}` |
| POST | `/api/catalog/import` | `{library: [...], downloads?: [...]}` | 导入 Z-Library 线上书库快照 `{ok, imported, skipped}` |
| POST | `/api/catalog/import/upload` | `multipart/form-data`，字段 `file`（JSON 快照） | `{ok, imported, skipped}` |
| GET | `/api/catalog/stats` | — | `{ok, total, by_category: {}, last_import_at}` |

`CatalogBook`：`{title, author, category, year, publisher, language, extension, rating, filesize, book_id, zlib_url}`。

数据来源：后台导入的 Z-Library 线上书库元数据（`catalog_books` 表，`origin=library`）。
按 `category`（沿用 `RULES` 分类规则）聚合出标签。

## 下载

| 方法 | 路径 | 入参 | 返回 |
|---|---|---|---|
| POST | `/api/download` | `{titles: ["书名", ...]}`，**最多 10 本** | `{ok, job_id, total, remaining}`；额度不足 `409`；已有任务 `409` |
| GET | `/api/download/{job_id}` | — | `{ok, job_id, state, total, finished, results: [DownloadResult]}` |
| GET | `/api/download/history` | `?limit=50` | `{ok, items: [{title, ok, file, ext, rating, size, error, created_at}]}` |

`state` ∈ `running | done | failed`。
`DownloadResult`：`{ok, title, file, ext, rating, size, error, seconds}`。

---

## 前端页面路由（服务端直出，非 JSON）

| 路径 | 说明 |
|---|---|
| `/` | 今日书单（前台，可勾选下载、点标签看目录） |
| `/catalog` | 线上书库目录页 |
| `/admin` | 后台（单页，Hash 路由：#zlib / #mail / #llm / #settings） |
| `/healthz` | `{ok: true}` 供启动探活 |

## 离线导出（v2.0.0）

安卓端 v2 是完全本地的离线引擎，用这个接口把桌面端数据同步到手机：

| 方法 | 路径 | 请求 | 返回 |
|---|---|---|---|
| GET | `/api/export/bundle` | — | `{ok, format: "daily-books-bundle-v1", version, exported_at, settings, catalog, snapshot, douban_pool, feedback, tag_taste, booklists, search_cache}` |

- 需要登录会话（同其他管理接口）。
- 只包含推荐/目录数据：书库元数据、候选快照、豆瓣候选池、反馈、口味分布、历史书单、搜索缓存与安全设置。
- **绝不包含** Z-Library 账号密码、大模型 Key、会话密钥、下载目录等敏感信息。
- 纯本地读取，不发网络请求；实测 127 本书 + 136 个豆瓣候选约 11 ms。

## 热路径语义（v2.0.0）

- `POST /api/books/refresh`、`GET /api/books/today`、`POST /api/books/reshuffle`、
  反馈接口都**不再**发起任何外部网络请求或同步大模型调用。
- 启用大模型时，推荐理由由后台线程生成并写回当天书单（`why_source` 从 `template` 变为 `llm`）；
  失败静默保留模板文案。
- 搜索/豆瓣抓取改为显式刷新：`daily-books warm [--douban]`（CLI）。搜索缓存跨天有效 7 天。

## 书单内容字段（v2.1.0）

`GET /api/books/today`、`POST /api/books/refresh`、`POST /api/books/reshuffle` 的
`Book` 额外带：

| 字段 | 说明 |
|---|---|
| `douban_url` | 豆瓣条目页（有则给出，无则为空） |
| `summary` | 豆瓣完整简介（最多 1500 字，保留段落换行） |
| `summary_source` | `豆瓣简介` 或空 |
| `reviews` | 豆瓣高赞短评，最多 3 条、按 `votes` 降序：`[{author, rating, content, votes, date, url}]` |
| `content_ready` | 是否已有简介或短评 |

- 热路径只读 `book_content` 缓存（毫秒级）；缓存 30 天。
- `POST /api/books/refresh` 生成后后台线程自动补齐缺内容的书
  （`settings.content_auto_enrich`，默认 true；失败不影响书单）。
- 显式补齐/强制刷新：`POST /api/books/content/refresh?force=1` 或
  CLI `daily-books enrich-content [--day YYYY-MM-DD] [--force]`。
- 豆瓣无条目的书（如部分网文/合集）：保持空简介，前端继续显示兜底推荐语；
  不编造内容。

## 启动自动同步（v2.1.1）

- 设置项 `startup_sync`（默认 `true`）：每次启动服务时后台重算今日书单，并尝试登录
  Z-Library 抓取最新线上书库 / 下载历史（`library_sync` 线程，不阻塞启动）。
- 已下载成功的书（`downloads.ok = 1`）一律视为已拥有并从推荐剔除。
- 最近一次同步状态在 `door_state["library_sync"]`：
  `{ok, started_at, finished_at, library, downloads, count, skipped, error}`。
- 测试环境可用 `DAILY_BOOKS_NO_AUTO_SYNC=1` 关闭启动同步。

## 推荐偏好与刷新（v2.1.3）

- 设置项 `preferred_families`（字符串数组，默认 `[]`）：明确偏好的家族键，
  可选 `webnovel`（男频网文）/`suspense`/`psychology`/`history`/`literature`/
  `scifi`/`business`/`learning`。偏好的家族权重 ×2.2 且不会被历史 dislike 压到 1.0 以下；
  搜索词优先该方向。本机设为 `["webnovel"]`。
- `POST /api/books/refresh` 与 `POST /api/books/reshuffle`：重新选一批并避开当前书单
  所有 key（刷新按钮 / 换一批）；返回 `{ok, day, count, books}`。
- 下载任务 `POST /api/download` 返回的每条 result 增加 `requested_title`（用户请求的
  书名），`title` 仍是 Z-Library 实际书名；结果成功后会先重算今日书单再标记 done。

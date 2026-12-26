# v3.3 批次 A 技术方案：登录后自动抓取 Z-Library → 推荐页有书 → 授权与过滤

> 对应故事：`docs/ship/2026-12-26-zlib-feed-story.md`（AC1–AC9，检查点 1 已确认）
> 行号基于 `main` 的 `0dbdbb9`（v3.2.1）。
> 本批**只做批次 A**。批次 B（阅读/听书 7 项）和批次 C（对齐 2.1.x 的「豆瓣简介 + 高赞短评」「下载后台化」）单列在 §17，等本批发版后再排。

---

## 0. 一句话

推荐页之所以是空白，是因为**手机端没有任何东西往推荐页的数据源里写书**。本批加一个「同步」：登录后自动把 Z-Library 的公开推荐、个人书库、下载历史抓下来落到本地，再用本地算法生成今日书单；推荐页按「公开推荐 → 为你推荐 → 书库 → 下载记录」的顺序往下排，每一段都有来源标识。

---

## 1. 现状（为什么是空白，已核对代码）

| 推荐页（`feed.rs`）读什么 | 手机端谁在写 |
|---|---|
| ① 今日书单 `booklists`（`feed.rs:105-116`） | 只有 `books.refresh` / `books.today`（`handlers_core.rs:271-290`），**手机端从来不调** |
| ② 书库目录 `catalog_books`（`feed.rs:173-206`） | 只有 `catalog.import`（`handlers_core.rs:643-693`），**手机端从来不调** |
| ③ 下载记录 `downloads`（`feed.rs:207-214`） | 只有 `download.run` 成功后写（`handlers_net.rs:733-747`） |

- `feed_screen.dart:152-175` 的 `_ensureCatalog` 在书库为空时调 `catalog.seed_douban`，它只写 `douban_pool.json`，**不写 `catalog_books`**，而推荐流又不读豆瓣池 → 每次进推荐页都重试一次、永远为空，最后显示「今天没有可推荐的书，下拉刷新再试。」（`feed_screen.dart:401-408`）。
- Z-Library 侧的数据源（已实测，匿名可用）：
  - 首页 `/` 内嵌 `href="/users/zrecommended#<40 个 id>"`；
  - `POST /papi/book/recommended/mosaic/30`（第 2 页起 `/30/{页号}`），body `{"bookIds":[...]}`，返回 30 本 `{id,isbn,url,title,author,cover}`（第 1–4 页实测互不重复）；
  - `/popular` 一页 100 本 `<z-cover id isbn author title>` + 封面 `<img src>`；
  - 个人书库 `/profile/<id>/mylibrary?page=n`、下载历史 `/users/downloads?page=n` 需登录（**页面结构未实测**，见 §15）。

---

## 2. 端到端流程

```
【未登录，第一次打开推荐页】
 推荐页 → zlib.sync_status（没同步过）→ zlib.sync{trigger:"feed"} → 立刻返回「同步中」
        → 页面显示「正在抓取 Z-Library 推荐…」→ 每 1 秒问一次 sync_status
        → 完成 → 重拉 feed.start → 显示「Z-Library 首页推荐」（Z-Recommend 90 本 + 热门 100 本，中文优先）

【登录成功（第一次）】
 登录成功 → 设置里 zlib_sync_done 不是 true → 弹「Z-Library 网址获取中，请稍后」（不能点外面关掉）
        → zlib.sync{trigger:"login", force:true} → 弹窗里逐行显示进度
        → 完成 → 关弹窗 → 写 zlib_sync_done=true → 通知推荐页刷新
        → 推荐页 feed.start：今天已有算法书单 → 显示「为你推荐」

【之后打开推荐页】
 同步过且 6 小时内 → 不联网，直接用上次结果
 超过 6 小时 → 静默同步（后台线程），先显示旧数据，完成后自动刷新

【下拉刷新】
 feed.reset + feed.start（同一次浏览内按书名去重，不重复抓取）
```

---

## 3. 数据落在哪里

| 数据 | 存在哪 | 谁写 | 谁读 |
|---|---|---|---|
| 公开推荐（Z-Recommend 90 + 热门 100，含封面） | `door_state` 键 `catalog_snapshot` 里的 `zrecommend`、`zlib_hot_queries["popular"]`（**已有结构**，`catalog.rs:26`、`model.rs:179-190`） | 同步线程 | 推荐页 `online` 阶段；推荐算法 `build_with_pool` |
| 个人书库 / 下载历史 | `catalog_books`（`origin` = `library` / `downloads`，**已有列**） | 同步线程 → `catalog::import_snapshot`（`catalog.rs:472`） | 推荐算法；推荐页 `catalog` 阶段 |
| 今日算法书单 | `booklists`（`day` = 今天） | 同步线程 → `recommender::generate`（`recommender.rs:2128`） | 推荐页 `today` 阶段 |
| 同步状态（上次成功时间、失败步骤、条数） | `door_state` 键 `zlib_sync`（新键，JSON） | 同步线程 | `zlib.sync_status` |
| 搜索关键词（仅开关打开时） | 新表 `search_history(keyword TEXT PRIMARY KEY, ts REAL NOT NULL)` | `zlib.search` | 授权与隐私页的「最近搜索」 |
| 6 个设置开关 | 设置 JSON 行 `key='app'` | 设置页 `settings.update`；同步线程写 `zlib_sync_done` | 同步 / 过滤 / 推荐 |

**明确不加的东西**（评审后砍掉）：
- 不给 `catalog_books` 加 `cover` / `fetched_at` 列（公开推荐带封面只进快照；清理用 `origin` + 快照键就够）。
- 不加 `zlib_sync_ttl_secs` 设置（固定复用 `door::CACHE_TTL` = 6 小时，`door.rs:30`）。
- 不加用户自定义词表 `adult_keywords`。
- 不加 `booklists.source` 列（「今天有没有算法书单」看 `day` 是不是今天即可）。
- `feed.*` 出参不加顶层 `source`（和 `phase` 重复）。

---

## 4. 设置键（必须两处同改：`config.rs:134-175` 默认值 + `config.rs:178-211` 白名单）

| 键 | 默认 | 作用 | 关掉后 |
|---|---|---|---|
| `zlib_allow_library` | `true` | 允许读取我的 Z-Library 书库 | 同步跳过书库步骤，不删已有数据 |
| `zlib_allow_downloads` | `true` | 允许读取下载历史 | 同步跳过下载历史步骤，不删已有数据 |
| `zlib_record_search` | `false` | 记录我在 App 里搜过的关键词（最多 100 条，去重） | 不写 `search_history` |
| `zlib_hide_adult` | `true` | 隐藏 18+ / NSFW（推荐页 + Z-Library 搜索） | 不过滤（推荐算法也不再过滤，见 §9） |
| `zlib_hide_cbz` | `false` | 隐藏 CBZ 漫画（只在有格式信息的来源生效：搜索、书库、下载记录） | 不过滤 |
| `zlib_sync_done` | `false` | 「首次登录弹窗」是否已弹过；**同步成功后才写 true**，失败/取消不写 | — |

- 默认值的理由：三个授权开关默认开，登录后才会自动抓书库/历史（否则 AC3「登录后换成算法推荐」默认配置下不成立）；`hide_adult` 默认开与现状（`recommender.rs:312/379/640` 一直过滤）一致；`hide_cbz` 默认关（CBZ 不等于成人）。
- **备份导出**：`BUNDLE_SAFE_SETTING_KEYS`（`bundle.rs:25-33`）只有 8 个旧键，新键不会随备份导出，换机后回到默认值——这是有意的（隐私开关不随备份走）。测试断言「新键不出现在导出里」，**不是**断言导出。
- 读法统一：`store::load_settings(&conn)` 后取布尔，缺失时用上表默认值（老库没有这些键）。

---

## 5. 接口

### 5.1 `zlib.sync`（新）
- 入参：`{ "trigger": "login" | "manual" | "feed", "force": bool }`
- 出参（立刻返回）：`{ "ok": true, "syncing": true, "already": false }`；已在同步中则 `{ "ok": true, "syncing": true, "already": true }`。
- 行为：见 §7。**不同步阻塞调用方**。

### 5.2 `zlib.sync_status`（新）
出参：
```json
{
  "ok": true,
  "syncing": false,
  "step": "",                    // 正在做什么，中文短句，可直接显示
  "percent": 0,                  // 0~100，粗粒度
  "last_at": 0,                  // 上次成功同步的 unix 秒；没同步过为 0
  "age_secs": null,              // 距上次成功的秒数；没同步过为 null
  "attempt_age_secs": null,      // 距上次尝试的秒数（失败也算），用于避免失败后死循环重试
  "counts": { "library": 0, "downloads": 0, "zrecommend": 0, "popular": 0 },
  "failed": [],                  // 失败/被截断的步骤，中文
  "truncated": false,            // 是否因时间预算没抓完
  "sync_done": false,            // = 设置 zlib_sync_done
  "quota": { "used": 0, "limit": 10, "remaining": 10, "reset_text": "" }   // 未登录为 null
}
```

### 5.3 `privacy.clear_history`（新）
- 入参：`{ "targets": ["downloads", "booklists", "search", "reading_sessions"] }`（至少一项）
- 出参：`{ "ok": true, "removed": { "downloads": 0, "booklists": 0, "search": 0, "reading_sessions": 0 } }`
- 删除范围（**精确到表**）：
  - `downloads`：`downloads` 表全部行（只删记录，**不删已下载的文件**）
  - `booklists`：`booklists` 表全部行
  - `search`：`search_history` 表全部行
  - `reading_sessions`：`reading_sessions` 表全部行（**会让阅读生涯的时长/字数/连续天数归零，成就解锁记录保留**；UI 里这一项默认不勾，单独提示）
- **不清**：`bookshelf`、`reading_progress`、`chapter_cache`、`feedback`、已下载文件、`catalog_books`（由退出登录清，见 5.4）。

### 5.4 `zlib.logout`（改）
- 行为：现有逻辑（删凭据、清会话、清额度缓存）之后，再清 Z-Library 派生数据：
  - `door_state` 删 `catalog_snapshot`（公开推荐快照）和 `zlib_sync`；
  - `catalog_books` 删 `origin IN ('library','downloads')` 的行；
  - `search_history` 全部删；
  - 设置 `zlib_sync_done` 不重置（不因退出再弹一次）。
- **不清**：书架、阅读进度、已下载文件、下载记录。
- 返回体加 `"cleared": { "catalog": n, "search": m }`。
- 确认弹窗文案同步改：「退出后会清除 Z-Library 推荐数据（书库快照、下载历史快照、搜索记录）；书架、阅读进度和已下载文件不受影响。」

### 5.5 `zlib.search`（改）
- 结果按 `zlib_hide_adult` / `zlib_hide_cbz` 过滤（规则见 §9），返回 `{ ok, cards, hidden: n }`。
- `zlib_record_search` 打开且搜索成功时写 `search_history`（按关键词去重，最多 100 条，超出删最旧）。

### 5.6 `feed.*`（改，向后兼容）
- `phase` 新增取值 `"online"`（`feed.rs:42-51` 的 `Phase::as_str`）。
- 出参只加字段不删：`catalog_item` 补 `language`；`download_item` 补 `language`（空串）；`online` 条目带 `language`、`source_label`、`cover`、`zlib_url`。
- 条目 `source_label` 文案：`"Z-Library 推荐"`（zrec）/ `"Z-Library 热门"`（popular）；算法书单沿用 `recommender.rs:71-80` 的 `source_label()`；书库 = `"书库"`；下载记录 = `"下载记录"`。
- 不加顶层 `source` 字段（前端按 `phase` 显示段落标题）。

### 5.7 `books.refresh` 不变
同步线程内部直接调 `recommender::generate(&conn, &opts)`，不经过 handler；`opts` 与 `handlers_core.rs:235-256` 的 `build_options` 同口径（`allow_network:false`、`douban_pool` 从 `data_home/douban_pool.json` 读、`hide_adult` 取设置）。

---

## 6. 抓取层（`crates/dailybooks-net/src/zlib.rs`）

### 6.1 请求通道
- `send_request`（约 `zlib.rs:1643`）增加可选 JSON 请求体：内部包一层 `send_request_json(method, url, body: Option<&str>, ...)`，**不逐个改现有调用方**；POST 带 JSON 时设置 `Content-Type: application/json`、`Accept: application/json`。
- 重定向时若 POST 降为 GET，**同时清掉 body**（与现有 `form_data = None` 同理），并加测试。
- 503 浏览器检查自动解题已在 `send_request` 里（v3.2.1），新函数都走它，不另写。

### 6.2 新函数（都在 `impl ZlibClient`，解析复用 `parse_attrs` / `build_card` / `parse_search_cards` / `absolute_url` / `html_has_login_form`）

| 函数 | 请求 | 解析 | 说明 |
|---|---|---|---|
| `fetch_zrecommend(seed_ids: &[String], page: usize)` | `POST {base}/papi/book/recommended/mosaic/30`（第 2 页起 `/30/{page}`），body `{"bookIds":[...]}` | JSON `books[]` → `{title, author, cover, url, isbn, book_id}`；封面用 `absolute_url` 补全 | 种子 id 由 `fetch_zrecommend_seed_ids()` 从首页 `/` 的 `/users/zrecommended#...` 取（40 个）；返回 HTML 而不是 JSON → `Blocked` |
| `fetch_popular()` | `GET {base}/popular` | 新写 `parse_cover_cards(html)`：`<z-cover>` 的 `id/isbn/author/title` + 内部封面图（只认 `cdn-zlib` 前缀，**过滤 `img/y.svg` 装饰图**） | 只取第 1 页（实测 100 本）；返回 0 本不算错 |
| `fetch_mylibrary(page)` | `GET {profile_url}/mylibrary?page={n}` | 复用 `parse_search_cards`，`book_id` **从 `href` 里的 `/book/<id>` 正则取**（`build_card` 不返回 `id`，不要指望属性 `id`） | 未登录（页面有登录表单 **或** 解析出 0 本）→ `NotLoggedIn` |
| `fetch_download_history(page)` | `GET {base}/users/downloads?page={n}` | 新写 `parse_history_rows(html)`：`tr.dstats-row` 的标题 + 日期 | 未登录判定同上；解析出 0 本也按未登录处理，不当成失败 |
| `profile_url()` | — | `login_session` 成功后记下最终跳转到的 `/profile/<id>` 页面地址（现在只返回 base） | 供 `fetch_mylibrary` 用；未登录时为空 |

### 6.3 上限、节流、预算
| 步骤 | 上限 | 停止条件 | 节流 |
|---|---|---|---|
| 首页取种子 id | 1 次 | — | — |
| Z-Recommend | 3 页（90 本） | 空页 / 全重复 | 0.3 秒 |
| 热门 | 1 页（100 本） | — | — |
| 个人书库 | 30 页（≈1500 本） | 空页 / 本页全是已见过的书 | 每页 1 秒 |
| 下载历史 | 30 页 | 空页 / 全重复 | 每页 1 秒 |
- 总预算 **180 秒**：每页请求前检查 `Instant::elapsed()`，超了就把剩余步骤记为 `truncated`，**已抓到的照常入库**。
- 去重键用 `taxonomy::core_key(title)`（与 `catalog.rs` 同口径），公开池与热门池合并时按 `id` 去重。

---

## 7. 同步线程（`crates/dailybooks-service/src/zlib_sync.rs`，新文件）

### 7.1 为什么必须起线程（评审核对后的结论）
- 安卓侧所有 Rust 调用走**同一个后台 isolate 串行执行**（`mobile/lib/rust/native_bridge.dart:387-449`，`callFn!` 同步阻塞）；Rust 侧 `dispatch` 也是同步调用（`dailybooks-service/src/lib.rs`）。所以「同步在后台 isolate 里跑、前端轮询进度」不成立——同步期间轮询请求会排在它后面。
- 结论：`zlib.sync` 在 Rust 里 `std::thread::spawn` 起线程，handler 立刻返回；`zlib.sync_status` 只读内存里的 `Arc<SyncState>`，不碰数据库、不碰 `svc.zlib` 锁。
- 这是本批**唯一的新基础设施**（现在 service 层没有任何 handler 起线程；`src-tauri` 有先例）。

### 7.2 结构
```rust
pub(crate) struct SyncState {
    running: AtomicBool,
    step: Mutex<String>,
    percent: AtomicU8,
    counts: Mutex<Counts>,       // library/downloads/zrecommend/popular
    failed: Mutex<Vec<String>>,
    truncated: AtomicBool,
    last_at: AtomicU64,
    attempt_at: AtomicU64,
}
```
- `AppService` 加字段 `zlib_sync: Arc<SyncState>`（`lib.rs:177-181` 附近）。
- `zlib.sync` handler：
  1. `running.compare_exchange(false, true)` 失败 → 返回 `already:true`。
  2. 读设置；`get_client(svc, &conn, &settings, false)` 拿 `Arc<ZlibClient>`（未登录也能拿到匿名客户端）；`logged_in = configured`。
  3. 组装 `SyncJob { db_path, data_home, client, settings, logged_in, state }`，`thread::spawn(run_sync(job))`，返回 `syncing:true`。
- `run_sync`（普通函数，测试里直接调用，不起线程）：
  1. `store::open(db_path)` 开自己的连接（WAL，读不阻塞写）。
  2. **网址**：`last_good_is_fresh` 为真就用缓存地址；否则 `door::discover("auto", door::PROBE_TIMEOUT)`，成功就 `record_last_good`（写 `address/candidates/domains/checked_ts`）；探测失败用缓存地址，再没有用 `zlib_base` 设置，最后 `DEFAULT_BASE`。客户端地址不一致时用新地址重建 `ZlibClient`（保留账号）。
  3. 公开部分：Z-Recommend 3 页 + 热门 1 页 → `zrecommend`、`popular`。
  4. 仅当 `logged_in`：`zlib_allow_library` 开 → 书库；`zlib_allow_downloads` 开 → 下载历史。返回 `NotLoggedIn` 不报错，只记为「登录已失效」。
  5. 入库：`catalog::import_snapshot(&conn, &library, &downloads, Some(&Snapshot{ zrecommend, zlib_hot_queries: {"popular": [...]}, .. }))`。空的部分 `save_snapshot_meta` 会保留旧值（`catalog.rs:606-609`）。
  6. 仅当 `logged_in`：`recommender::generate(&conn, &opts)` 写今日书单（失败不影响入库，记进 `failed`）。
  7. 收尾：写 `door_state.zlib_sync = {at, attempt_at, counts, failed, truncated}`；成功（没有 failed 且没 truncated）→ 写设置 `zlib_sync_done = true`；`running=false`。
- 失败策略：任何一步失败都**不删旧数据**，只记 `failed`；已入库的部分保留。

### 7.3 前端怎么知道「该不该同步」
`zlib.sync_status` 的 `age_secs` 为空或 > 21600，且 `attempt_age_secs` 为空或 > 600（失败后 10 分钟内不自动重试），且 `syncing=false` → 推荐页自动调 `zlib.sync{trigger:"feed"}`。

---

## 8. 推荐流（`crates/dailybooks-service/src/feed.rs`）

### 8.1 阶段
`Online（新）→ Today → Catalog → Downloads → Done`。

- `feed_start` 起点：`latest_booklist` 存在且 `day` 是本地今天 → 从 `Today` 开始（算法书单）；否则从 `Online` 开始。
- `Online` 读 `catalog::snapshot(conn)`：
  - 池 = `zrecommend`（90）+ `zlib_hot_queries["popular"]`（100），按书名去重；
  - 映射为推荐卡片：`title/author/category:""/rating:0/cover/zlib_url/source("zrec"|"zhot")/source_label("Z-Library 推荐"|"Z-Library 热门")/why`（固定文案：「Z-Library 首页推荐给你」/「Z-Library 热门榜单」）；
  - **中文优先**：整个 online 池一次性稳定排序——中文（`language` 为空时按书名是否含中文判断）→ 英文 → 其他。只在 online 池排，不动书库/下载记录的排序（它们分页取，批内排序会割裂）。
- `Today`：`booklist.pool`（没有就用 `books`）——就是登录后 `generate` 写出来的「为你推荐」。
- 过滤放在 `take()`（`feed.rs:227-248`）的取书循环里：被过滤的条目直接跳过并继续取下一本（`refill` 会自然翻到下一阶段），所以「整页全是成人书」不会返回空批。
  - `zlib_hide_adult` 开 → 标题命中成人词表则跳过；
  - `zlib_hide_cbz` 开 → `extension == "cbz"` 则跳过（online 没有格式字段，不受影响）；
  - **剔除已拥有**：`bookshelf` 里已有的书名 + `downloads` 成功记录里的书名（沿用 `recommender::owned_keys` 的口径）在 online 阶段跳过（2.1.1 的教训：已下载的书不该再推）。
- `batch_value` 的 `phase` 照旧；前端按 `phase` 显示段落标题：「为你推荐」/「Z-Library 首页推荐」/「书库」/「下载记录」。

---

## 9. 成人过滤（`crates/dailybooks-core/src/taxonomy.rs`）

- 现有：`ADULT_WORDS`（`taxonomy.rs:61-64`，中文正则，大小写敏感）+ `is_explicit_adult(title)`（`:425-427`），在 `recommender.rs:312/379/640` 一直生效。
- 新增：
  - `ADULT_WORDS_EN`：英文整词、忽略大小写，保守词表：`erotica | erotic | nsfw | porn | pornographic | hentai | bdsm | xxx | smut | sexual`（正则 `(?i)\b(...)\b`）。
  - `pub fn is_adult_title(title: &str) -> bool { is_explicit_adult(title) || ADULT_WORDS_EN.is_match(title) }`
  - **只匹配书名**，不匹配作者（作者名里的英文词误伤太多）。
  - CBZ：`extension.eq_ignore_ascii_case("cbz")` 且 `zlib_hide_cbz` 开。
- 生效点：
  - `feed.rs` `take()`（推荐页全部阶段）；
  - `zlib_search` 返回前（搜索结果，带 `hidden` 计数）；
  - `recommender.rs:312/379/640` 三处改为受 `BuildOptions.hide_adult` 控制（新增字段，默认 `true`；需同步改 `Default`/`Clone`/`Debug` 与 3 处构造：`recommender.rs:2092`、`recommender.rs:3882`、`handlers_core.rs:247`）。
- 授权与隐私页显示只读词表（中文词 + 英文词），并写明「CBZ 开关只对有格式信息的来源生效（Z-Library 公开推荐没有格式信息）」。

---

## 10. 前端改动

### 10.1 `feed_screen.dart`
- **删掉** `_ensureCatalog`（`feed_screen.dart:152-175`，豆瓣死循环）和 `_seedText`。
- 新增 `_ensureSynced(seq)`：按 §7.3 判断要不要同步；要就调 `zlib.sync{trigger:"feed"}`，每 1 秒 `zlib.sync_status`，`step` 显示在加载圈下面；同步完成后自动 `_resetAndStart()`。`dispose` / `seq` 变了就停轮询。
- 暴露 `Future<void> refresh()`（`_FeedScreenState` 里加公开方法，内部调 `_refresh()`）供 `home_shell` 用。
- 额度条：`_resetAndStart` 时调 `zlib.status`，拿到 `quota` 就在列表顶部显示一行「今天还剩 X 本下载额度」（`remaining <= 2` 用警告色 `kWarning`（新增到 `app_theme.dart`）并附「额度快用完了，挑最想看的」；`remaining == 0` 用 `kDanger`；未登录不显示）。
- 段落标题：每批回来按 `res['phase']` 显示一次小标题（「为你推荐」「Z-Library 首页推荐」「书库」「下载记录」），换段落时出现一次。
- 空状态改用 `EmptyState` 的 `title` / `message` / `actions`（`empty_state.dart:30-46` 已支持），**不新增 kind**：

| 情况 | 文案 | 按钮 |
|---|---|---|
| 引擎不可用 | 现状 | 重试（`_retryBridge`） |
| 同步中 | 加载圈 + `step`（「正在获取 Z-Library 网址，请稍后」等） | 无 |
| 请求失败、没卡片 | 错误原因 | 重试 |
| 没卡片、没同步过、没登录 | 「还没有推荐内容。先去登录 Z-Library，或下拉刷新获取公开推荐。」 | 「去登录」（`Navigator.push` 到 `ZlibraryScreen`，回来自动刷新）+ 重试 |
| 全部被过滤 | 「当前筛选下没有可显示的书，可以在 Z-Library 页关闭「隐藏 18+」或「隐藏 CBZ」。」 | 重试 |

### 10.2 `home_shell.dart`
- 加 `_feedKey = GlobalKey<FeedScreenState>()`（照 `_shelfKey`，`home_shell.dart:32-33`）。
- `_buildPage(1)` 返回 `FeedScreen(key: _feedKey, bridge: ...)`。
- `SettingsScreen` 传 `onLoggedIn: () => _feedKey.currentState?.refresh()`（第 1 页是懒建的，`currentState` 可能为 null，用 `?.`；未建过说明用户还没进过推荐页，进去时自然会拉最新数据）。

### 10.3 `settings_screen.dart`
- `SettingsScreen` 加 `onLoggedIn` 参数并透传给 `ZlibraryScreen`；入口文案改为「Z-Library 与隐私」（原「Z-Library」）。

### 10.4 `zlib_screen.dart`
- **首次登录弹窗**（`_login` 成功后，`zlib_screen.dart:136-176`）：读 `settings` 的 `zlib_sync_done`，不是 `true` 时：
  - `showDialog(barrierDismissible: false)`，标题「Z-Library 网址获取中，请稍后」，内容：进度圈 + `step`；
  - 同时调 `zlib.sync{trigger:"login", force:true}` 并每 0.8 秒轮询 `zlib.sync_status`；
  - 完成 → 关弹窗 → 提示「已同步：书库 N 本 · 下载记录 M 条 · 推荐 X 本」→ `widget.onLoggedIn?.call()`；
  - 失败 → 弹窗里显示中文原因 + 「重试」「稍后」两个按钮（「稍后」只关弹窗，不写 `zlib_sync_done`，下次登录再弹）。
- **「授权与隐私」卡片**（登录卡片下方）：
  - 五个开关（`SwitchListTile`，改完调 `settings.update`）：读取我的书库 / 读取下载历史 / 记录搜索关键词 / 隐藏 18+ 内容 / 隐藏 CBZ 漫画；
  - 一行小字说明判定口径 + 「查看词表」展开显示只读词表；
  - 「清除已保存的历史」按钮 → 二次确认弹窗：三个勾选框（下载记录、每日书单、搜索记录，默认全勾）+ 一个不勾的「同时清空阅读生涯统计（时长、字数、连续天数会归零，不可恢复）」→ 调 `privacy.clear_history` → 提示删了多少条；
  - 开关「记录搜索关键词」打开且 `search_history` 非空时，显示「最近搜索」一排可点的词（点了填进搜索框）。
- **搜索结果**：显示「已隐藏 N 本（18+ 关键词）」小字（`hidden > 0` 时）。
- **退出登录**确认文案按 §5.4 改。
- **额度**：现有 `_refreshQuota` 不变；推荐页的额度条读的是同一份 `zlib.status` 缓存。

### 10.5 `feed_card.dart`
- `FeedItem` 加 `sourceLabel`（从 `json['source_label']` 取，`feed_card.dart:360-378`、`feedItemFromJson` `:392-414`）。
- `FeedCard` 加可选参数 `sourceLabel`，在作者行下面显示一行 11 号灰字；没有就照旧（不显示）。

---

## 11. 测试清单

### Rust（`cargo test`）
抓取层（`zlib.rs`，夹具用**仓库内**精简 HTML/JSON 片段，不引用 `/tmp`）：
1. `zrecommend_seed_ids_from_home`：首页片段 → 40 个 id。
2. `zrecommend_parses_mosaic_json`：JSON → 6 个字段 + 封面补全；第 2 页 URL 是 `/30/2`。
3. `zrecommend_html_instead_of_json_is_blocked`：返回 HTML → `Blocked`。
4. `popular_parses_100_covers` + `popular_ignores_decorative_img`（`img/y.svg` 不当封面）。
5. `mylibrary_book_id_from_href`：卡片没有 `id` 属性，从 `/book/<id>` 取。
6. `mylibrary_login_form_is_not_logged_in` + `mylibrary_zero_rows_is_not_logged_in`。
7. `download_history_parses_rows` + 空页。
8. `json_post_sets_headers_and_redirect_clears_body`：mock 服务器断言 `Content-Type`，303 后方法变 GET 且无 body。
9. `browser_check_is_solved_on_post_json`：503 挑战 → 200 JSON（走 v3.2.1 解题路径）。

同步（`zlib_sync.rs`，mock `tiny_http` 服务器 + 临时目录）：
10. 未登录：只抓公开部分，不调书库/历史，不生成书单。
11. 登录：抓书库+历史，入库后 `booklists` 有今天的行。
12. 开关闸门：`zlib_allow_library=false` → 不请求 mylibrary，已有 `origin=library` 行仍在。
13. 失败保留：书库步骤 500 → `failed` 含「书库」，旧快照不变。
14. 预算截断：注入慢响应 → 到 180 秒前停，`truncated=true`，已抓到的入库。

推荐流（`feed.rs`）：
15. 没有今天书单 → 起点 `online`；有今天书单 → 起点 `today`。
16. `online` 池中文排前、英文排后，档内保序。
17. 成人标题被跳过且自动补下一本（整页被过滤也不返回空批）。
18. 已拥有（书架/下载记录）的书在 `online` 不出现。
19. 现有三条测试继续绿。

设置/隐私（`handlers_core.rs` / store）：
20. 新 6 键能写、能读；导出备份里**没有**它们。
21. `privacy.clear_history` 只删指定表；`reading_sessions` 不勾时不删。
22. `zlib.logout` 清 `catalog_books`(library/downloads) + 快照 + `search_history`；书架/进度/下载记录不动。
23. `zlib_search` 过滤 + `hidden` 计数；`zlib_record_search` 关时不写 `search_history`，开时写且去重。

### Flutter（`flutter test`）
24. 推荐页自动刷新：调 `feedKey.currentState!.refresh()` 会重新 `feed.start`。
25. 卡片显示来源标识（`source_label`）。
26. 额度条：remaining=2 显示提醒，0 显示红色。
27. 空状态矩阵逐条断言文案与按钮（含「有重试按钮」）。
28. Z-Library 页五个开关写 `settings.update` 的键名与默认值；清除历史弹窗勾选后传的 `targets` 正确。

### 实机（模拟器 + 真机）
29. 未登录清空数据 → 打开推荐页 → 出现 Z-Library 公开推荐（截图）。
30. 用真实账号登录 → 首次弹窗 → 完成后推荐页变「为你推荐」（截图）。
31. 关「读取我的书库」→ 再同步 → 不再请求书库。
32. 打开「隐藏 18+」→ 搜索结果里被过滤的数量对得上。
33. 清除历史 → 提示条数，书架和进度还在。
34. 退出登录 → 推荐页回到公开推荐。

---

## 12. AC 覆盖表

| AC | 关闭它的章节 | 怎么验 |
|---|---|---|
| AC1 登录后自动获取网址、首次弹窗、不卡不重、失败可重试 | §4（`zlib_sync_done`）、§7、§10.4 | 实机 30；测试 10/14 |
| AC2 未登录也有书、字段齐全、滑到底自动加载 | §6.2、§8.1 | 实机 29；测试 1–4/15/16 |
| AC3 登录后自动刷新成算法推荐、来源标识 | §7.2 步骤 6、§8.1、§10.1/10.2 | 实机 30；测试 11/24/25 |
| AC4 缓存时长、失败留旧、不碰书架/进度/文件 | §7.2、§3 | 测试 13/14/22 |
| AC5 可下载、额度可见、剩 2 本提醒 | §10.1、§10.4 | 实机 30；测试 26 |
| AC6 三个开关 + 清除历史、关掉即不抓 | §4、§5.3、§10.4 | 实机 31/33；测试 12/21/28 |
| AC7 隐藏 18+，推荐与搜索都生效，写明口径 | §9、§5.5、§8.1 | 实机 32；测试 17/23 |
| AC8 空状态说人话 | §10.1 表 | 测试 27 |
| AC9 全在本机、退出可清除 | §5.4、§3 | 测试 22；实机 34 |

---

## 13. 会改动的文件

| 文件 | 改动 |
|---|---|
| `crates/dailybooks-net/src/zlib.rs` | JSON 请求通道；`fetch_zrecommend*` / `fetch_popular` / `fetch_mylibrary` / `fetch_download_history` / `profile_url`；`parse_cover_cards` / `parse_history_rows`；测试 |
| `crates/dailybooks-core/src/taxonomy.rs` | `ADULT_WORDS_EN`、`is_adult_title`；测试 |
| `crates/dailybooks-core/src/recommender.rs` | `BuildOptions.hide_adult`（3 处过滤点改为受它控制）；构造点同步 |
| `crates/dailybooks-core/src/config.rs` | 6 个新键（默认值 + 白名单）；测试 |
| `crates/dailybooks-core/src/schema.rs` | `search_history` 表（`SCHEMA` + `migrate()` 里的 `CREATE TABLE IF NOT EXISTS`） |
| `crates/dailybooks-core/src/catalog.rs` | `clear_snapshot` 小函数（删 `catalog_snapshot`）；`delete_catalog_by_origins` 小函数 |
| `crates/dailybooks-store/src/search_history.rs`（新） | `add/list/clear`；测试 |
| `crates/dailybooks-store/src/bundle.rs` | 不动；测试断言新键不导出 |
| `crates/dailybooks-service/src/zlib_sync.rs`（新） | `SyncState`、`run_sync`；测试 |
| `crates/dailybooks-service/src/lib.rs` | `AppService.zlib_sync`；模块注册与分发 `zlib.sync` / `zlib.sync_status` / `privacy.clear_history` |
| `crates/dailybooks-service/src/handlers_net.rs` | `zlib.sync` / `zlib.sync_status` handler；`zlib.logout` 清除；`zlib.search` 过滤 + 记搜索词 |
| `crates/dailybooks-service/src/handlers_core.rs` | `privacy.clear_history`；`build_options` 带 `hide_adult` |
| `crates/dailybooks-service/src/feed.rs` | `Phase::Online`、起点规则、online 池、中文优先、过滤、剔除已拥有、`language` 字段；测试 |
| `mobile/lib/screens/feed_screen.dart` | 删豆瓣循环；自动同步 + 轮询；`refresh()`；额度条；段落标题；空状态 |
| `mobile/lib/screens/home_shell.dart` | `_feedKey`、`onLoggedIn` |
| `mobile/lib/screens/settings_screen.dart` | 透传 `onLoggedIn`；入口文案 |
| `mobile/lib/screens/zlib_screen.dart` | 首次弹窗；授权与隐私卡片；清除历史；退出文案；隐藏计数；最近搜索 |
| `mobile/lib/widgets/feed_card.dart` | `sourceLabel` |
| `mobile/lib/theme/app_theme.dart` | `kWarning` |
| `mobile/test/feed_sync_test.dart`（新）等 | 测试 24–28 |
| `docs/API_V3.md` | 新接口说明 |

---

## 14. 风险与未验证项（不藏着）

1. **个人书库 / 下载历史的页面结构没实测**（需要真实账号）。实现时先按旧脚本 `legacy/reading/refresh_zlib.py` 的选择器写解析，再在真机上核对；如果结构对不上，只影响这两步，公开推荐和推荐页不受影响。
2. **Z-Recommend 与首页 40 个 id 的关系**：实测第 1–4 页返回的书互不重复，但种子 id 是首页给的固定 40 个；3 页封顶是保守选择。
3. **Z-Library 可能限速**：所以有每页 1 秒节流 + 180 秒预算；被限速时保留旧数据。
4. **成人词表只能按书名关键词判断**，Z-Library 卡片上没有成人标记，会有漏网和误伤；词表可维护（你说要加词我就加）。
5. **中文优先只对公开推荐池生效**；公开池里中文书可能不多（全球榜单）。
6. **`catalog_books` 是书库和推荐共用的表**：往里面写抓到的书，会同时改变「书库」段落的内容——这正是我们要的（书库有书了），但「不覆盖书架」指的是 `bookshelf` 表不动。
7. **同步线程**是本项目第一次在 service 层起线程：需要注意线程结束一定要把 `running` 置回 false（用 RAII 守卫），否则会永远显示「同步中」。

---

## 15. 已拍板（2026-12-26，检查点 2）

1. 三个授权开关**默认开**。
2. 「记录搜索关键词」**真记录**（`search_history` 表，默认关，可一键清除）。
3. 书库 / 下载历史**最多 30 页、总预算 180 秒**。
4. 「隐藏 CBZ 漫画」**默认关**。
5. **豆瓣简介 + 高赞短评提到本批一起做**（原批次 C1，见 §17.1）。

### 15.1 本批追加：豆瓣完整简介 + 高赞短评（来自 2.1.0）
- 解析：`crates/dailybooks-net/src/book_detail.rs` 的 `parse_douban_subject` 扩展为同时返回 `summary`（≤1500 字，去标签压空白）和 `reviews`（最多 3 条：作者 / 评分 / 有用数 / 日期 / 原文链接）。
- 缓存：新表 `douban_content(title_key TEXT PRIMARY KEY, url TEXT, summary TEXT, reviews TEXT, fetched_at REAL)`，30 天内不再联网。
- 接口：`books.detail` 增加 `summary` / `reviews` / `content_ready`；新增 `books.enrich_content {day?}` 手动补齐（同步线程在生成今日书单后自动调用一次，失败不影响书单）。
- 展示：`book_detail_screen.dart` 在「简介」块下加「豆瓣短评」块（作者 / 星级 / 有用数 / 短评原文）；推荐卡片不显示短评（保持瀑布流简洁）。
- 有真实简介时，详情页不再显示「模板推荐语」，大模型写的推荐语保留。
- 测试：豆瓣条目页夹具（仓库内）解析 3 条短评 + 简介去标签；缓存命中不联网；无豆瓣条目时 `content_ready=false` 不报错。

---

## 16. 明确不做（本批）
- 阅读器 / 听书（批次 B）。
- 下载后台化（批次 C）。
- 云同步、书源换源、书内全文搜索。
- 桌面端页面。
- 改 Z-Library 搜索页的筛选参数（搜索页没有成人标记，只能按词表过滤）。

---

## 17. 批次 B 与批次 C（本批之后，按你确认的顺序排）

### 批次 B：阅读与听书对齐多看 / 开源阅读（你 Q6 确认的 7 项，3 小批）
| 小批 | 内容 | 关键点 |
|---|---|---|
| B1 听书底座 | 音色 / 朗读引擎选择、定时关闭、锁屏与通知栏控制 | 音色走 `flutter_tts.getVoices` 并只列中文；定时和锁屏控制在 Android 前台服务（`TtsForegroundService.kt`）里做，需新增 Kotlin→Dart 反向通道；进程被杀后失效要如实提示 |
| B2 格式扩展 | EPUB / PDF 听书 | 给 WebView 里的阅读器加「取当前页文字」方法（EPUB 与 PDF 是两套，分开加）；在线章节由 Dart 自绘，可直接读当前章 |
| B3 阅读增强 | 书内全文搜索、换源、自定义字体 | 全文搜索范围写明「只搜已加载内容」（TXT 整本、EPUB 当前节、在线当前章）；换源需前端遍历已启用书源并给书架条目换 `source_id`（现在没有更新接口，要新增）；字体只作用于 TXT 和在线章节 |

### 批次 C：对齐 2.1.x 的成熟特性（你在另一个分支提交的；C1 已提到批次 A，见 §15.1）
| 编号 | 内容 | 来源 | 做法 |
|---|---|---|---|
| C2 | 下载提交立即返回（不再卡在「正在提交」），后台线程下载，额度读缓存、成功后本地扣减 | v2.1.2（`0864227`） | 复用批次 A 的线程设施；`download.run` 返回 `job_id`，新增 `download.status` 轮询 |
| C3 | 启动自动刷新书库、剔除已下载书 | v2.1.1（`54e46b1`） | 已在批次 A 落地（启动自动同步 + `online` 阶段剔除已拥有），这里只补验收 |

---

## 18. 实现记录（v3.3.0，2026-12-26）

- 批次 A、C 与批 B（阅读 / 听书 7 项）同批完成，随 v3.3.0 一起发版。
- 落地时与方案的差异：
  - 同步线程冷启动（内存里没有会话）时先调用 `ZlibClient::ensure_login()` 再读书库 / 下载历史，
    否则书库与下载历史必然返回「登录已失效」（Flutter 审查第 1 条）。
  - `parse_cover_cards` 显式排除 `.svg` 装饰图（审查第 2 条）。
  - 下载加固：`download_title` 对详情页 / `/dl/` 跳转到非 Z-Library 域名（如 `zh.fuckanthropic.ru`）直接报中文错误；
    下载 Cookie 只发给 z-lib / 1lib / z-library / ncdn 系域名；单本超时 180 秒 → 600 秒，整批限时 20 分钟；
    入口类失败用 `last_good.domains` 换入口重试一次。
  - 额度缓存加「检查时间」戳：退出登录或换账号后，旧下载任务完成时不再把旧额度写回缓存。
  - 书籍详情页对「中文名 = 英文名」的 Z-Library 书名会去掉等号 / 冒号后面的部分再查豆瓣。
  - 书内搜索面板在键盘弹出时整体上移（验收时发现被键盘挡住）。
- 验证记录：`docs/ship/2026-12-26-zlib-feed-evidence/README.md`。
- 未在实机验证：需要真实 Z-Library 账号的路径、听书实际播放、锁屏控制、EPUB / PDF 听书、换源。

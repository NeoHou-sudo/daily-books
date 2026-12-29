# v3.11 技术方案：书架缺文件的找书出口 + 下载队列 + 下拉刷新额度 + 注册链接

基线：`main` @ `3a3d5b5`（v3.10.0）。对应故事：`2026-12-29-v311-download-queue-story.md`。

## 0. 现状（调研结论，带行号）

| 事实 | 位置 |
|---|---|
| 点开书架书：`file_path` 与 `source_id/source_url` 都空 → snack「这本书没有可打开的本地文件或书源」 | `mobile/lib/screens/bookshelf_screen.dart:552-600`（文案 597） |
| `bookshelf.add` 带 `download:true`：先入架，再 `queue_download`；排队失败只打日志，**不回传原因**，`ok` 仍为 true、没有 `job_id` | `crates/dailybooks-service/src/handlers_bookshelf.rs:139-195`（179-183） |
| 推荐卡片：`jobId` 为空只提示「已加入书架：X」；详情页提示「已加入书架，但没有开始下载（今日额度可能已用尽）」 | `mobile/lib/widgets/feed_card.dart:147-183`；`mobile/lib/screens/book_detail_screen.dart:445-465` |
| 下载：每个任务一个线程（`zlib-download`），**没有并发上限、没有队列、没有取消**；任务表只在内存（重启丢失） | `crates/dailybooks-service/src/download_jobs.rs:36-43, 167-171`；`lib.rs:190` |
| `download.status` 三态 `running/done/failed`，字段 `progress/current/done/total/results/ok_count/quota_remaining/error/note` | `download_jobs.rs:82-127`；`handlers_net.rs:1249-1253` |
| 队列里的 `door_state.download_progress` 只写不读 | `download_jobs.rs:494-505` |
| 推荐页 `_resetAndStart` 里 `unawaited(_loadQuota())`：额度刷新**不等待**；「刷新本栏」不刷新额度 | `mobile/lib/screens/feed_screen.dart:309-333`（325）、`518-576`、`786-809` |
| `_loadQuota` = 并行 `zlib.status`（缓存）+ `zlib.quota`（联网） | `feed_screen.dart:358-382` |
| 额度显示：推荐页悬浮条「还剩 N 本」、详情页「今天还剩 N 本」、Z-Library 页账号卡 | `feed_screen.dart:1272-1325`；`book_detail_screen.dart:783`；`zlib_screen.dart:869-954` |
| 登录表单：`_accountCard()` 邮箱 / 密码 / 登录按钮；无注册入口；`url_launcher` 已在用 | `zlib_screen.dart:969-1004`；`pubspec.yaml:19` |
| Z-Library 当前地址：`zlib.status` 的 `address`（默认 `https://z-lib.by`） | `zlib_screen.dart:112-124`；`handlers_net.rs:259-295`；`zlib.rs:33` |
| 关于页写死「每日书单 App 3.0.0」「本 App 采用 MIT 许可」；设置页用的是 `bridge.info['version']` | `about_screen.dart:26, 67-68`；`settings_screen.dart:55` |
| HomeShell：三栏 `IndexedStack`，推荐页懒建；`_select(1)` 会调 `refreshQuota()` | `home_shell.dart:28-100` |
| 书架有 `RefreshIndicator(onRefresh: _refresh)` | `bookshelf_screen.dart:1254-1255` |

## 1. 数据结构改动

### 1.1 新表 `download_queue`（持久化队列）

`crates/dailybooks-core/src/schema.rs` 建表（`CREATE TABLE IF NOT EXISTS`，老库自动补）：

```sql
CREATE TABLE IF NOT EXISTS download_queue (
  job_id      TEXT PRIMARY KEY,
  items       TEXT NOT NULL,          -- JSON: [{title, author, cover, format}]
  auto_shelve INTEGER NOT NULL DEFAULT 1,
  status      TEXT NOT NULL DEFAULT 'want',
  created_at  INTEGER NOT NULL
);
```

- 入队时写入；任务结束（成功 / 失败 / 取消）时删除该行。`job_id` 保留到重启后，客户端手里旧的 `job_id` 轮询仍能对上。
- 启动时把表里剩下的行按 `created_at` 顺序重新入队（状态 `queued`），后台工作线程自动跑。
- 正在下载的那本重启后从头重下（不做断点续传）。

### 1.2 内存任务状态 `JobState` 扩展（`download_jobs.rs:17-31`）

加三个字段：`queued: bool`（是否还在排队）、`cancelled: bool`（被要求取消）、`created_seq: u64`（入队序号）。
`snapshot()` 的 `state` 取值改为：`queued` / `running` / `done` / `failed`；新增 `position`（排队中为第几位，从 1 起；否则 0）。

## 2. 接口改动（Rust 服务）

| 方法 | 入参 | 返回 | 说明 |
|---|---|---|---|
| `bookshelf.add`（改） | 不变（`download:true` 等） | 成功时多一个 `download_error` 字段：排队失败时的中文原因（如「今日下载额度已用完，明天再试…」）；排队成功则无此字段、带 `job_id` | `handlers_bookshelf.rs:160-194`：把 `queue_download` 的 `Err(msg)` 放进返回体；`ok` 仍为 true（书已入架） |
| `download.run`（改） | 不变 | 不变 | 走同一个队列；入队时按「书名 + 作者」去重，已存在的直接返回同一个 `job_id` |
| `download.status`（改） | `job_id` | 多 `state: "queued"`、`position`；`current` 改为真正的「正在下的这本」 | `handlers_net.rs:1249`；`download_jobs.rs:82-127` |
| `download.queue`（新） | 无 | `{ok:true, running:[…], queued:[…], recent:[…]}`；每项 `{job_id, titles:[…], state, position, done, total, ok_count, progress, error, created_at}` | 正在下的在前、排队的按顺序、最近结束的最多 10 条 |
| `download.cancel`（新） | `job_id` | `{ok:true, state}`；排队中 → 移出队列、任务标 `failed`、`error:"已取消"`；下载中 → 置 `cancelled`，当前这本下完就停；找不到 → `{ok:false, error:"下载任务不存在或已过期"}` | 新 handler，注册在 `handlers_net.rs` 的 `download.*` 分发处（28-30 行） |

### 2.1 队列实现（`download_jobs.rs`，不新建模块）

- `DownloadQueue { inner: Mutex<QueueInner>, cond: Condvar }`，`QueueInner { pending: VecDeque<String> /*job_id*/, running: Option<String>, jobs: HashMap<String, QueuedJob> }`。
- `AppService` 加字段 `download_queue: Arc<DownloadQueue>`（`lib.rs:190` 附近）；`AppService::new` 里 `load_pending(&conn)` 后调用 `ensure_worker()` 起一个常驻线程 `zlib-download-queue`。
- `download_jobs::start(job)` 改为 `queue.enqueue(job)`：标记 `queued=true`、写 `download_queue` 表、`cond.notify`。工作线程循环：取队头 → 置 `running` → 调 `run_job`（现有逻辑原样）→ 收尾后置 `running=None`、`queued=false` → 唤醒。
- 取消：`run_job` 在每本开始前检查 `cancelled`；取消后剩余本不下载，结果写「已取消」。单本下载（`zlib.rs:2668-2861`）不做中途打断。
- 额度：工作线程取到任务后若本地缓存额度 `remaining <= 0`，直接标 `failed`、`error` = 现有额度文案，跳过下载（后面的排队任务同理，依次失败，队列不会卡住）。
- 并发 = 1。

## 3. 前端改动

### 3.1 书架（AC1、AC2、AC3）

- `BookshelfScreen` 加构造参数 `onFindBook: void Function(String title)?`；`HomeShell._buildPage(0)` 传
  `onFindBook: (t) { _select(1); WidgetsBinding.instance.addPostFrameCallback((_) => _feedKey.currentState?.startSearch(t)); }`。
- `FeedScreenState` 加公开方法 `startSearch(String query)`：`_searchCtrl.text = query; await _doSearch();`（`feed_screen.dart:1192-1203, 1327`）。
- `_openBook` 的 else 分支改为 `_showNotDownloadedDialog(entry)`：
  - 书架刷新时调一次 `download.queue`，按「书名 + 作者」记下 `Map<String, QueueItem> _queueByKey`。
  - 命中排队 / 下载中 → snack「《X》正在下载中（排队第 N 位），下载好就能打开」。
  - 未命中 → `AlertDialog`：标题「《X》还没下载到本地」，正文「它加入了书架，但当时没下载（可能是当日下载额度用完了）。可以去详情页重新下载，或者搜一下这本书。」
    按钮：「去搜书」（关对话框 → `onFindBook(title)`）、「去详情页下载」（关对话框 → `Navigator.push(BookDetailScreen(item: feedItemFromJson(entry), bridge: _bridge))`，
    `await` 返回后 `_loadAll()`）。
- 书架卡片 / 仿真书架格：没文件没书源的书显示状态 pill：「下载中 xx%」/「排队第 N」/「待下载」（来自 `_queueByKey`，没有任务时为「待下载」）。
- 书架 `_refresh` 里并行拉 `download.queue`。

### 3.2 推荐卡片 / 详情页提示（AC2）

- `feed_card.dart:_onShelf`（167-178）：`jobId` 为空且有 `download_error` → snack「已加入书架，但没开始下载：<原因>」；都没有 → 保持原文案。
- `book_detail_screen.dart:_downloadFromZlib`（458-465）：无 `job_id` 时用 `download_error` 作 `_downloadMsg` 与 snack（没有则保持原文案）。

### 3.3 下载队列面板（AC3）

- 新文件 `mobile/lib/widgets/download_queue_sheet.dart`：`showDownloadQueueSheet(context, bridge)`，每 1 秒调 `download.queue` 刷新；
  列表项显示书名、状态（下载中 xx% / 排队第 N / 已完成 / 失败原因 / 已取消）、排队中或下载中的「取消」按钮（调 `download.cancel`）。
- `download_wait.dart`：`DownloadJobStatus` 加 `queued`、`position`；`progressText` 在 `queued` 时显示「排队中（第 N 位）」；通知栏文本同步。
- `zlib_screen.dart`：账号卡下方、「下载记录」上方加一行卡片「下载队列」（`下载中 1 · 排队 2` / `队列为空`），点开上面的面板。
- `waitDownloadJob` 超时（10 分钟）在排队时不再算超时失败：排队中只是没轮到，继续轮询到 30 分钟。

### 3.4 下拉刷新额度（AC4）

- `feed_screen.dart:_resetAndStart`（309-333）：`final quota = _loadQuota();` 与 `_fetchStart` 一起 `Future.wait`，两者都完成才算刷新结束；
  `_loadColumn`（518-576，栏头「刷新本栏」）里加 `unawaited(_loadQuota())`。
- `_loadQuota` 逻辑不变（`zlib.status` + 联网 `zlib.quota`，失败保留旧值）。

### 3.5 注册链接（AC5）

- `zlib_screen.dart` 加 `import 'package:url_launcher/url_launcher.dart'`；`_accountCard()`（969-1004）登录按钮后加 `TextButton`「没有账号？去 Z-Library 注册」：
  `final base = _address.trim().isEmpty ? 'https://z-lib.by' : _address.trim();` → `launchUrl(Uri.parse('$base/registration'), mode: LaunchMode.externalApplication)`；
  返回 false → snack「没有可用的浏览器」。
- 已登录（有退出按钮）时也显示，文案「注册新账号」。

### 3.6 关于页（AC6）

- `about_screen.dart:26` 改为读 `NativeBridge.instance?.info['version']`（与 `settings_screen.dart:55` 同源），拿不到时显示「3.11.0」；
  `67-68` 改为「本 App 采用 GPL-3.0 许可；本地书阅读器内嵌开源阅读（LegadoTeam/legado，GPL-3.0，详见 NOTICE）」。

## 4. 测试

### Rust（`cargo test`）

- `download_jobs.rs`：
  - `queue_runs_jobs_one_at_a_time`：两个任务入队，用测试替身（runner 回调 + 通道）断言 B 在 A 结束前不开始；
  - `cancel_queued_job_marks_failed_and_skips`；`cancel_running_job_stops_after_current_book`；
  - `queue_persists_and_resumes_after_restart`：入队后重建 `AppService`（同一临时库），断言任务重新出现且状态 `queued`；
  - `queue_skips_job_when_quota_used_up`；`download_queue_dedupes_same_title_author`。
- `handlers_bookshelf.rs`：`bookshelf_add_with_download_returns_download_error_when_quota_used_up`（`download_error` 含「额度已用完」，`ok` 仍 true）。
- `handlers_net.rs`：`download_queue_lists_running_queued_recent`、`download_cancel_rejects_unknown_job_in_chinese`、`download_status_reports_queued_and_position`。

### Flutter（`flutter test`）

- `bookshelf_screen`（新测试文件 `v311_shelf_not_downloaded_test.dart`）：无文件无书源点开 → 出现对话框；点「去搜书」→ `onFindBook` 收到书名；点「去详情页下载」→ 进入 `BookDetailScreen` 且标题正确；排队中点开 → snack 带「排队第」。
- `v311_download_queue_test.dart`：`DownloadJobStatus` 解析 `queued` / `position`；进度文案「排队中（第 2 位）」；面板显示队列并点取消调用 `download.cancel`。
- `v311_quota_refresh_test.dart`：下拉刷新会调 `zlib.quota` 且刷新结束时额度条为新数字；「刷新本栏」也调 `zlib.quota`；失败时保留旧数字。
- `v36_download_test.dart` 补：卡片 / 详情页在 `download_error` 时提示含原因。
- `v311_register_link_test.dart`：账号卡有「去 Z-Library 注册」，点击用外部浏览器打开 `<address>/registration`（mock `url_launcher` 平台通道）；地址为空时用 `https://z-lib.by/registration`。
- `about_screen` 测试：版本与许可证文案。

## 5. 文件清单

- `crates/dailybooks-core/src/schema.rs`（新表）
- `crates/dailybooks-service/src/lib.rs`（`download_queue` 字段、启动续跑）
- `crates/dailybooks-service/src/download_jobs.rs`（队列、取消、`queued`/`position`）
- `crates/dailybooks-service/src/handlers_net.rs`（`download.queue`、`download.cancel`、去重）
- `crates/dailybooks-service/src/handlers_bookshelf.rs`（`download_error`）
- `mobile/lib/screens/bookshelf_screen.dart`、`home_shell.dart`、`feed_screen.dart`、`book_detail_screen.dart`、`zlib_screen.dart`、`about_screen.dart`
- `mobile/lib/widgets/feed_card.dart`、`download_wait.dart`、新 `download_queue_sheet.dart`
- `mobile/test/`：`v311_shelf_not_downloaded_test.dart`、`v311_download_queue_test.dart`、`v311_quota_refresh_test.dart`、`v311_register_link_test.dart`、`v36_download_test.dart`、`feed_sync_test.dart`（按需）
- 文档：`docs/ship/2026-12-29-v311-*.md`、验收记录 `docs/ship/2026-12-29-v311-evidence/`

## 6. AC → 方案对应

| AC | 方案节 | 测试 |
|---|---|---|
| AC1 | §3.1 | 书架对话框 / 跳搜书 / 跳详情页 widget 测试 + 模拟器 |
| AC2 | §2（`bookshelf.add`）、§3.2 | Rust `bookshelf_add_*` + `v36_download_test.dart` |
| AC3 | §1、§2、§2.1、§3.3 | Rust 队列测试 + Flutter 队列面板测试 + 模拟器 |
| AC4 | §3.4 | `v311_quota_refresh_test.dart` + 模拟器 |
| AC5 | §3.5 | `v311_register_link_test.dart` + 模拟器（看能否跳浏览器） |
| AC6 | §3.6 | about 测试 + 模拟器截图 |

## 7. 风险与回滚

- 队列改成串行后，批量下载（`download.run` 一次 10 本）总时长变长——与原来单任务内逐本串行一致，多任务之间才排队。
- `download_queue` 表只增不改；回滚只需删代码，旧库多一张空表不影响。
- `taskAffinity` 不动（在 v3.12 里处理）。
- 模拟器到 Z-Library 被拦（503 / 517 / 403）：队列、额度、注册链接用假桥 + Rust 单测验证；真实下载路径与 v3.10 一样只能真机验。

# Ship 技术方案：把「每日书单」做成成熟的阅读软件

日期：2026-12-26
对应故事：`docs/ship/2026-12-26-mature-reader-story.md`
状态：用户 2026-12-26 已批准「按方案执行」；批次 A 已实现（v3.1.1）。

---

## 0. 批次与版本

| 批次 | 内容 | 建议版本 |
|---|---|---|
| A | 卡死 / 503 / 继续加载 / 阅读器安全区与动效 / 胶囊栏 | v3.1.1 热修 |
| B | 生涯成就（时长 / 字数 / 书籍量 / 节约金额 / 徽章） | v3.2.0 |
| C | 越推越懂我（下载即喜欢、读完即喜欢、阶段轮换长列表） | v3.2.x |
| D | 开源阅读功能对齐（按清单逐项） | v3.3+ |

---

## A. 修复与体验（v3.1.1）

### A1 界面不卡死：FFI 移出界面线程（关 AC1、AC2）

**现状**：`NativeBridge.call` 是 async 外壳，真正调用 `dailybooks_ffi_call` 同步跑在界面线程
（`mobile/lib/rust/native_bridge.dart:236`）。地址探测最坏约 80 秒（`door.rs:22-28`，3 批 × 8 域名 × 8s × 两轮）。

**方案**：`NativeBridge` 改为**一个常驻后台工作线程（Dart isolate）**：
- `init()` 时 `Isolate.spawn` 一个 worker，worker 里 `DynamicLibrary.open` + 查符号；
- `call()` 通过 `SendPort/ReceivePort` 发 `{method, params}`，worker 调 FFI 后回传 JSON 字符串；
- worker 串行处理请求（队列），界面线程只 await，不阻塞；
- Rust 侧无需改：`SERVICE` 是 `OnceLock<Arc<AppService>>`（`dailybooks-ffi/src/lib.rs:18`），
  `AppService` 字段都是 `Mutex`（`dailybooks-service/src/lib.rs:171-179`），编译期已证明 `Send + Sync`。
- 降级：worker 启动失败时退回原来的同步调用，并在页面提示「引擎降级」。

**影响面**：所有走 `bridge.call` 的页面同时受益（下载、搜索、豆瓣详情、Z-Library、推荐都包含网络请求）。
唯一风险：跨 isolate 传函数指针不行 → worker 内部自己 `DynamicLibrary.open`，只传字符串。

### A2 探测有上限、有缓存（关 AC1、AC2）

- `door::PROBE_TIMEOUT` 8s → 5s；`discover_with_hosts` 增加**总预算 25 秒**（`Instant::now()` 判断，
  `probe_in_chunks` 每批前检查），超时返回 `error: "25 秒内没有找到可用入口，请检查网络后重试"`。
- `zlib.address.refresh` 增加 `force` 参数（默认 false）：`method=auto` 且 `last_good` 在 `CACHE_TTL=6h`
  内且 `probe_reachable`（3 秒）通过 → 直接返回缓存地址；界面「获取最新网址」传 `force: true`。
- 前端：按钮点击后立即 `setState` 成「获取中…」，期间按钮禁用，避免连点叠加探测。

### A3 登录 503（关 AC3）

**现状**：`zlib.rs:1643-1682` 把 503 当普通失败，`looks_blocked` 只在搜索路径调用（`zlib.rs:1790-1793`）。

**方案**：
1. `ZlibClient::login_session`：GET/POST 遇到 403/503 或 `looks_blocked(page_html)` 为真 →
   返回 `NetError::Blocked("当前入口被人机验证拦截（HTTP 503），请先获取最新网址或换入口")`。
2. `zlib_login` handler（`handlers_net.rs:253-291`）：捕获 Blocked / HttpStatus 503/403 后，
   取 `last_good.domains` 里的下一个候选（或调用一次 `door::discover_with_hosts`）重试**一次**；
   成功则 `record_last_good` 并返回 `{ok:true, address, switched:true}`；仍失败返回上面的中文原因。
3. 前端（`zlib_screen.dart`）：登录失败时显示中文原因 + 「去获取最新网址」按钮；
   不再只显示「HTTP 503」。登录期间按钮显示「登录中…」，界面可返回。

**不确定**：503 是 Z-Library 外部行为（Cloudflare），换入口不一定解决；方案保证「不卡、给原因、自动换一次」。

### A4 推荐页「继续加载」（关 AC4）

**现状**：底部「换一批」= `_resetAndStart(preferReshuffle:true)` 清空重来（`feed_screen.dart:233-236`）；
后端 `books.reshuffle` 随机重洗同一批 36 本并覆盖当天书单（`recommender.rs:2288-2307`）；
`feed.start/feed.next` 只存在于设计文档和桌面 mock。

**方案**：
- **后端新增 `crates/dailybooks-service/src/feed.rs`**，挂进 `dispatch_inner`：
  - `feed.start {count}` → `{session_id, items, has_more, phase}`；
  - `feed.next {session_id, count}` → 追加下一批；
  - `feed.reset {}` → 清掉所有会话（前端「换一批」前调用）。
  - `AppService` 增加 `feed_sessions: Mutex<HashMap<String, FeedSession>>`；
    `FeedSession { cursor, used: HashSet<String>, phase, pool: Vec<Book> }`。
  - 阶段轮换（与 `2026-12-25-v3-native-suite-design.md` 一致）：
    1. `today`：当天书单的候选池（`booklists.payload.pool`，最多 36 本，按顺序）；
    2. `catalog`：书库目录 `catalog_books` 按口味分排序（复用 `catalog::search` 的分页思路，稳定顺序）；
    3. `downloads`：历史下载（`downloads` 表）里没出过的书；
    4. 全部用完 → `has_more=false, exhausted=true`。
  - 会话内去重：用与前端一致的规范化标题（`title.trim()`）记 `used`，避免两端口径不同。
  - 只读候选池，**不写 `booklists`**（不覆盖今日书单）。
- **前端 `feed_screen.dart`**（用户已确认：**不要任何按钮，向下滑自动继续加载**）：
  - 底部不放「继续加载」按钮，也不放「换一批」按钮；
  - 保留现有自动加载：距底 500px 时自动调 `_loadMore()`（`feed.next`），滑到底继续往下滑就继续加载；
  - 加载中底部显示「正在加载…」小转圈；`_exhausted` 时显示「已经到底了，下拉可重新开始」；
  - 下拉刷新 = `feed.reset` + `_resetAndStart()`；
  - 记住 `_sessionId`，每次 `_fetchPage` 带上；
  - 继续复用 `appendUniqueFeedItems` 做前端兜底去重。
- 保留 `books.today` / `books.reshuffle` 不动（桌面端与旧客户端兼容）。

### A6b 阅读器外观参照「多看阅读」（关 AC6b）

用户 2026-12-26 补充：现在用「多看阅读」，觉得它挺美观。阅读器的**视觉与交互**以多看阅读为参照，
**功能清单**仍按开源阅读对齐（D 批）。具体落地：

- **页面不透明**：每一页自带主题背景色，翻页时新旧两页不叠字（这是当前「重影」的直接原因）；
- **翻页**：仿真/覆盖（带阴影与露边）、平移、淡入淡出、无动画、上下滚动；支持左右滑动跟手；
- **顶栏**：返回 / 书名 / 章节名 / 更多；**底栏**：进度条 + 目录 / 夜间 / 设置（与多看一致）；
- **设置面板**：字号、字体、行距、段距、页边距、首行缩进、对齐、背景（纸质/护眼绿/夜间/纯黑/羊皮纸/自定义）、
  亮度、翻页方式、自动阅读、听书；
- **正文排版**：章节标题居中、段首缩进两字符、两端对齐、底部小字页码与百分比；
- **菜单交互**：点中间呼出/收起；点左 1/3 上一页、右 1/3 下一页；下滑可调亮度（多看习惯，可选）。

### A5 阅读器异形屏安全区（关 AC5）

**现状（已复现）**：正文区整棵树没有 SafeArea / viewPadding / displayCutout 处理
（`reader_screen.dart:2300-2336`），正文内边距只有用户设置的 `marginTop`（`reader_screen.dart:1808-1813`）。
沉浸式默认开（`immersiveSticky`，`reader_screen.dart:1113`、`reader_theme.dart:294`），
状态栏隐藏后 `MediaQuery.padding.top` 变 0，正文首行贴着物理顶部，挖孔正好压在第一行文字上。
TXT 分页、TXT 滚动、在线章节、EPUB、PDF 五条正文路径全部零 inset
（`reader_screen.dart:1907-2063`；EPUB/PDF 的 WebView 模板 `#viewer{height:100vh}`，`epub_pdf_view.dart:402-403,785-786`）。
本机已用模拟器挖孔模拟复现（截图见交付说明）。

**方案**：
- 新增 `_safeInsets(context)`：取 `MediaQuery.viewPaddingOf(context)`（沉浸式下 `padding` 为 0，`viewPadding` 仍保留挖孔）；
  竖屏把 `top/bottom` 叠加到正文上/下边距，横屏把 `left/right` 叠加到左/右边距；
- `_contentPadding()` 与 TXT 分页的可用高度（`reader_screen.dart:1918-1919`）同步扣掉 inset；
- EPUB / PDF：在 `EpubReaderView` / `PdfReaderView` 外层加 `Padding`（不改 WebView 内部模板）；
- 顶部菜单栏：`math.max(viewPadding.top, padding.top) + 6`（`reader_screen.dart:2071-2076`）；
- 可选加固：`AndroidManifest.xml`/`styles.xml` 设 `windowLayoutInDisplayCutoutMode=shortEdges`。
- 验收：模拟器开挖孔模拟截图（`adb shell cmd overlay enable com.android.internal.display.cutout.emulation.hole`），横屏再截一张。

### A6 翻页动效（关 AC6）

**现状（调研确认 6 个原因；已复现）**：
0. **两页透明叠在一起**：翻页时新旧两页同时绘制且页面本身没有背景色，出现重影字
   （模拟器截图 `docs/ship/2026-12-26-mature-reader-evidence/turn-overlap-1-2026-12-26.png`、`-2.png`），
   看起来就像「没有动画/闪一下」；
1. **根本没有滑动翻页**：点击层只有 `onTapUp`（`reader_screen.dart:1817-1857`），全仓没有
   `onHorizontalDrag / PageView`；点击层 `HitTestBehavior.opaque` 在最上层（`reader_screen.dart:2322-2327`），
   滑屏事件被丢弃 —— 用户「滑着不动、动效失灵」最符合这一条；
2. **动画进行中再翻页被丢弃**：`didUpdateWidget` 里 `if (!_animating) _runTurn()`（`page_turn.dart:87`），
   动画期间 `_currentId` 不更新，快速连点/自动阅读（最高 60 页/分）会直接硬切、甚至从旧页开始动画；
3. **系统关闭动画时不可见**：默认 `AnimationBehavior.normal`，系统「移除动画」会把 260ms 压到约 13ms；
4. **260ms 线性、无缓动**，且 `perspective` 从未传入（`page_turn.dart:31`），
   `_peelEdge` 恒为空、`_edgeShade` 是死代码 —— 覆盖翻页只有平移，没有仿真露边；
5. EPUB / PDF / 在线章节完全不经过 `PageTurnPage`（只在 `reader_screen.dart:1949` 一处使用）。

**方案**：
1. **页面不透明**：每页包一层主题背景色（`_palette.background`），重影问题消失；
2. **加左右滑动手势**：点击层同时注册 `onHorizontalDragUpdate/End`（位移 > 屏宽 15% 或速度 > 300 即翻页），
   点击分区保持不变；长按选字需要另行处理（当前点击层也挡住了长按，见下）；
3. 动画进行中再翻页不丢弃：`_runTurn` 先 `stop()` 再重开，并保证 `_animating` 一定复位
   （用 `TickerFuture.whenCompleteOrCancel` 或显式状态机）；
4. `AnimationController(animationBehavior: AnimationBehavior.preserve)`：系统关动画时仍播；
5. 时长 320ms + `Curves.easeOutCubic`；传入 `perspective: 0.25` 让覆盖翻页有露边阴影；
6. EPUB / PDF 外层套 `PageTurnPage`（pageId 用当前定位串），至少淡入/滑动有过渡；
7. 五种方式保持：cover（覆盖+阴影）、swipe（平移）、none（直切）、fade（淡入淡出）、scroll（滚动）；
8. 顺带：动画期间两页共用 `_selectionFocusNode`（`reader_screen.dart:166,1937`）→ 每页独立 FocusNode。

### A7 底部胶囊栏（关 AC7）

**现状**：高亮块 68×50 / 79×50，占胶囊宽 23.6%~24.6%（`home_shell.dart:128-192`）。

**方案**（全部在 `home_shell.dart`）：
- 外层左右 36 → 24；胶囊高 62 → 66；圆角 33；
- 三个 tab 改 `Expanded` 均分（去掉 `spaceEvenly` 的空隙）；
- 选中高亮：**浅底大块**（`kPrimary.withValues(alpha: 0.16)` 浅色 / `0xFF4A2F1D` 深色），
  占满整格（约胶囊 1/3 宽），文字/图标用主色；未选中用 `kInk` 75%；
- 图标 22 → 24、字号 10.5 → 11、图标与文字间距 2 → 3；
- `extendBody: true` 下给书架/推荐列表底部加 `MediaQuery.viewPadding.bottom + 12` 的留白。

---

## B. 生涯成就（v3.2.0，关 AC8–AC12）

### B1 数据结构（迁移）

`schema.rs` 的迁移里新增（`CREATE TABLE IF NOT EXISTS` / `ALTER TABLE ... ADD COLUMN`，老库自动升级）：

| 表 | 新列 | 说明 |
|---|---|---|
| `bookshelf` | `word_count INTEGER NOT NULL DEFAULT 0` | 全书字数（TXT 导入/下载后计算；EPUB 解析正文；PDF 记 0） |
| `bookshelf` | `price REAL NOT NULL DEFAULT 0` | 书价（元；豆瓣定价优先，其次当当价；取不到 0） |
| `bookshelf` | `price_source TEXT NOT NULL DEFAULT ''` | `douban` / `dangdang` / 空 |
| `reading_sessions` | `words INTEGER NOT NULL DEFAULT 0` | 本次会话折算的已读字数 |
| 新表 `achievements` | `id TEXT PRIMARY KEY, unlocked_at REAL NOT NULL` | 已解锁徽章及日期 |

### B2 字数怎么算

- **TXT**：导入/下载后读取文件，字数 = 去掉空白后的字符数（中文按字、英文按字母）。
- **EPUB**：用现有 `epub` 依赖解压后统计正文文本长度（新增 `dailybooks-core::epub::count_words`）。
- **PDF**：不统计（记 0），成就页注明「PDF 不计入字数」。
- **会话字数**：会话结束时 `words = max(0, percent_end - percent_start) × word_count`（向上取整）；
  `percent_start` 取会话开始时的进度。这样重复阅读不重复计，进度回退也不扣。
- 成就页的「累计阅读字数」= `SUM(reading_sessions.words)`；老会话没有 words → 0，
  页面注明「字数自 v3.2 起统计」。

### B3 价格怎么算

- 详情页打开时已有豆瓣定价（`book_detail_screen.dart` 的 `_douban['price']`）与当当价，
  **下载加入书架时一并写入** `bookshelf.add` 的 `price` / `price_source`。
- 已有书架的书：新增 `bookshelf.fill_price {book_id?}`（按书名查豆瓣/当当补价），
  在「阅读生涯」页提供「补全书价」按钮（批量，限速，失败跳过）。
- **已节约金额** = `SUM(price)`（书架里所有有价格的书）；用户已确认口径：**豆瓣定价优先，取不到再用当当价，都取不到不计入**；页面写明该口径。

### B4 接口

新增 `stats.lifetime {}`（`handlers_bookshelf.rs`）：

```json
{
  "ok": true,
  "total_seconds": 123456, "today_seconds": 3600, "streak_days": 7,
  "books_total": 42, "books_finished": 9, "books_reading": 3,
  "words_read": 1234567, "money_saved": 356.80,
  "achievements": [
    {"id": "time_1h", "title": "初读一刻", "desc": "累计阅读 1 小时", "unlocked_at": 1798...},
    {"id": "books_10", "title": "书虫入门", "desc": "读完 10 本书", "unlocked_at": 0, "progress": 0.6}
  ]
}
```

- 徽章清单（写死在 Rust，便于测试）：
  - 时长：1 小时 / 10 小时 / 100 小时 / 500 小时
  - 书籍：读完 1 / 10 / 50 / 100 本
  - 连续：7 / 30 / 100 天
  - 节约：100 / 500 / 1000 元
  - 字数：10 万 / 100 万 / 1000 万字
- 每次调用 `stats.lifetime` 时评估并写入新解锁的 `achievements`（`unlocked_at = now`）。

### B5 前端

- 新页面 `mobile/lib/screens/achievements_screen.dart`：
  顶部大数字（累计时长、字数、读完本数、节约金额），中间「连续 N 天」火焰条，
  下方徽章墙（已解锁彩色 + 日期，未解锁灰色 + 进度条）。
- 入口（用户已确认）：「我的 → 阅读生涯」；书架顶部一张小卡片（累计时长 / 读完本数 / 节约金额），点进成就页。
- 书架 `_percentOf` 已是 0~1 → 百分比（v3.1.0 修过）。

### B6 测试

- Rust 单测：迁移（老库升级后列存在）、会话字数计算（进度差 × 字数，回退不扣）、
  节约金额汇总、徽章解锁与幂等（同一天调用两次不重复写）。
- Flutter 测试：成就页渲染（mock 数据）、入口存在。

---

## C. 越推越懂我（v3.2.x，关 AC13–AC15）

### C1 把「选书」变成喜欢信号

| 动作 | 信号 | 落点 |
|---|---|---|
| 点 👍 | like 1.0 | 已有 `feedback.set` |
| 点 🚫 | dislike 1.6 | 已有 |
| 加入书架（`bookshelf.add`） | like 0.5（软） | `handlers_bookshelf::bookshelf_add` 末尾调 `taste::update_tags` |
| Z-Library 下载成功 | like 0.8 | `download_run` 成功后调 `feedback.set` 等价逻辑 |
| 读到 99.5%（自动 finished） | like 1.0 | `bookshelf_progress` 检测到 `percent >= 0.995` 时 |
| 搁置（status=dropped） | dislike 0.5 | `bookshelf.update` 状态变更时 |

- 为避免重复计数：每本书每个动作只记一次（`feedback` 表里按 `(title_key, source)` 去重）。
- `feedback.set` 增加可选参数 `category` / `author` / `tags`：卡片与详情页把书单里已有的
  `category` / `family` 传上去，解决 `catalog_hint` 查不到导致 `family=''` 的问题
  （`handlers_core.rs:386-397`）。
- `taste::decay`（90 天衰减，`taste.rs:262-273`）接到 `feedback_set`：距上次衰减 > 30 天就衰减一次。

### C2 推荐长列表（与 A4 同一个 `feed.*`）

- 阶段轮换让列表能一直加载；每批 12 本，滑到底自动 `feed.next`。

### C3 卡片显示「为什么推荐」

- 卡片底部增加一行小字：命中的口味标签（最多 3 个）+ 「因为你喜欢《…》」；
- 数据来自 `books.today` 已有字段（`tags` / `why`），无需新接口；大模型理由继续用 `books.fill_llm_why`。

---

## D. 开源阅读功能对齐（需用户拍板，再排期）

### D1 两条路线（**不替用户选**）

| | A 继续 Flutter 补齐（推荐） | B 以 Legado 为底重写 |
|---|---|---|
| 做法 | 保留现有 App 与 Rust 核心，按差距清单补功能 | 用 Legado（GPL-3.0，Kotlin）做底座，把推荐/Z-Lib/大模型/成就移植过去 |
| 工作量 | 缺口逐项补；其中 5 项 Rust 已实现、只差接线 | 重写 UI 层 + JVM 桥接 Rust + 重测反爬链路 |
| 许可证 | 保持 MIT | 分发须按 GPL-3.0 开源 |
| 风险 | 长尾功能长期比 Legado 少 | 桌面端/后台要另养一套；推荐引擎与 Z-Lib 要在新底座重做 |
| 结论 | **建议 A** | 不建议 |

### D2 差距清单（A 路线下的待办，按用户优先级排）

| 功能 | 现状 | 工作量 |
|---|---|---|
| 导出数据 UI | Rust `export.bundle` 已有，安卓无按钮 | 小（接线） |
| 目录缓存开关 / 清理 | Rust 已实现且默认开，无 UI | 小（接线） |
| 书源编辑器 / 调试器 | Rust `sources.save/validate/get` 已有，无 UI | 中 |
| 换源 | 无 | 中 |
| 朗读定时 + 前台服务 | 部分有 | 中 |
| 全局替换规则 | 引擎有净化，无用户规则管理 | 中 |
| 简繁转换 | 无 | 中 |
| 自定义字体导入 | 只有 2 个系统字体 | 小 |
| 文内搜索 / 全局搜索 | 无 | 中 |
| 阅读笔记 / 划线 | 无 | 大 |
| 图片背景 | 无 | 小 |
| RSS 订阅 | 无 | 大（可选） |

> 注意：Legado 是 GPL-3.0，不能把它的代码照抄进本项目（MIT），只能参考行为自己写。

---

## E. 改动文件清单

### 批次 A
- `mobile/lib/rust/native_bridge.dart`（worker isolate）
- `mobile/lib/screens/zlib_screen.dart`（按钮状态、错误提示、跳转获取网址）
- `mobile/lib/screens/feed_screen.dart`（继续加载 / 换一批）
- `mobile/lib/screens/reader_screen.dart`（viewPadding、滑动手势）
- `mobile/lib/reader/page_turn.dart`（preserve、时长、排队）
- `mobile/lib/screens/home_shell.dart`（胶囊栏）
- `crates/dailybooks-net/src/door.rs`（总预算、5s 超时）
- `crates/dailybooks-net/src/zlib.rs`（503/Blocked 映射）
- `crates/dailybooks-service/src/handlers_net.rs`（登录重试、地址缓存）
- `crates/dailybooks-service/src/feed.rs`（新增）+ `lib.rs`（注册）
- `crates/dailybooks-core/src/recommender.rs`（候选池只读分页辅助）

### 批次 B
- `crates/dailybooks-core/src/schema.rs`（列 + 表迁移）
- `crates/dailybooks-store/src/bookshelf.rs`（字数/价格写入、`lifetime_stats`）
- `crates/dailybooks-store/src/bundle.rs`（导出新列）
- `crates/dailybooks-service/src/handlers_bookshelf.rs`（`stats.lifetime`、`bookshelf.fill_price`）
- `crates/dailybooks-core/src/epub.rs`（`count_words`）
- `mobile/lib/screens/achievements_screen.dart`（新增）
- `mobile/lib/screens/settings_screen.dart` / `home_shell.dart`（入口）
- `mobile/lib/screens/book_detail_screen.dart`（下载时传价格）

### 批次 C
- `crates/dailybooks-service/src/handlers_core.rs`（feedback.set 扩展、family 传入）
- `crates/dailybooks-service/src/handlers_bookshelf.rs`（加书架 / 进度 / 搁置 → 口味）
- `crates/dailybooks-core/src/taste.rs`（decay 调用）
- `mobile/lib/widgets/feed_card.dart`（显示推荐标签、传 category）
- `mobile/lib/screens/book_detail_screen.dart`（下载后记喜欢）

### 测试文件
- Rust：`crates/dailybooks-service/tests/`（feed、zlib 503、stats）、`crates/dailybooks-net/src/door.rs` 单测、`zlib.rs` 单测
- Flutter：`mobile/test/feed_continue_test.dart`、`mobile/test/reader_inset_test.dart`、`mobile/test/achievements_test.dart`、`mobile/test/tabbar_test.dart`（golden 或尺寸断言）

---

## F. AC ↔ 方案章节

| AC | 关闭章节 |
|---|---|
| AC1 | A1、A2 |
| AC2 | A1、A2 |
| AC3 | A3 |
| AC4 | A4 |
| AC5 | A5 |
| AC6 | A6 |
| AC7 | A7 |
| AC8 | B1、B4、B5 |
| AC9 | B2 |
| AC10 | B3 |
| AC11 | B4 |
| AC12 | B1（迁移）、B4 |
| AC13 | C1 |
| AC14 | A4、C2 |
| AC15 | C3 |
| AC16–AC20 | D2 |

## G. 验证方法

- 每条 AC 一个可失败的检查：Rust 单测 / Flutter 单测 / 模拟器截图。
- 批次 A 必做模拟器复测：挖孔模拟 + 点击获取网址 + 滑到底继续加载 + 翻页录屏。
- 批次 B 必做模拟器截图：成就页、书架小卡片。
- 桌面端：同步 `desktop/` 的胶囊栏不需要（桌面无胶囊栏）；统计接口桌面书架页已有，补新字段显示。

## H. 未决问题（同故事文档）

用户已于 2026-12-26 回答 Q1–Q7：继续 Flutter 补齐；节约金额按豆瓣定价；推荐页**不要按钮、向下滑自动继续加载**；
阅读生涯放「我的」；翻页动效已确认「完全没有动画」；阅读器外观参照多看阅读。
路线决策按用户给的权重（工作量小 0、风险低 1、保留现有功能 0）重新计算：
继续 Flutter = 5 分，换 Legado 底 = 2 分，结论不变。**等待用户明确回复「按方案执行」后开工。**

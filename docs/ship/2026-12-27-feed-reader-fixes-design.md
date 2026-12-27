# 技术方案：推荐得准、翻得动、听书能跟读（v3.4）

日期：2026-12-27
状态：**待你确认（检查点 2）**，确认后才改代码。
故事：`docs/ship/2026-12-27-feed-reader-fixes-story.md`（检查点 1 已确认，Q1–Q6 已答）

---

## 0. 假设块

- 我认为「推诗歌」的主因是分类词表漏词 + 公开推荐阶段不看口味，依据是调研实测：
  `primary_category("神墓") == "其他"`、`recommend.rs:344` 丢弃「其他」、`feed.rs:205` 只按语言排序。
- 我认为「书库也算强偏好」可以落成「同步时把书库里的每本书写一条喜欢」，
  依据是 `feedback::set_feedback` + `taste::update_tags` 已是现成的两段逻辑（`handlers_core.rs:703-706`）。
- 我认为 EPUB/PDF 逐段高亮可行，依据是网页阅读器已经暴露 `getText()/searchText()`（`epub_pdf_view.dart`），
  可以在 JS 里按当前段文字定位并换色；风险是跨页/跨节时定位会失败，需要失败降级。
- 我认为「全量补齐豆瓣评分」必须限速，依据是 `enrich_booklist_content` 现在零限流（`handlers_core.rs:438-492`），
  豆瓣对单 IP 高频会 403。

---

## 1. 数据结构与迁移（增量，不清库）

| 表 | 变更 | 迁移方式 |
|---|---|---|
| `catalog_books` | 新增 `cover TEXT`（存封面 URL） | `schema.rs` 用现有 `ensure_column` 幂等加列 |
| `douban_content` | 新增 `rating REAL`、`votes INTEGER` | 同上；`save_douban_content` 扩参数（rating/votes 可为空） |
| `feedback` / `tag_taste` | 不改表结构；书库与下载通过写反馈复用 | 无迁移 |
| `door_state` | 新增 `douban_enrich` 记录上次补齐时间与游标 | 无迁移（JSON 状态） |

设置键：
- 新增 `reader_tts_rate`（0.5–2.0 浮点，替代现在的 `tts_rate*180` 口径）、`reader_header` / `reader_footer`（JSON 三栏内容）、
  `reader_click_actions`（JSON 九宫格 9 个动作）、`reader_page_anim_speed`（150–600ms）、`reader_font_weight`（0/1/2）。
- 删除使用：`zlib_hide_adult` 保留键但不再读取；`zlib_hide_cbz` 保留并继续生效。

---

## 2. 推荐算法（AC1、AC2）

### 2.1 分类词表（`crates/dailybooks-core/src/taxonomy.rs`）

1. 「男频网文」规则补词（先命中先归类，放在玄幻/仙侠前即可，仍在同一条规则内）：
   `神墓|辰东|遮天|吞噬星空|我天命大反派|天命大反派|凡人修仙|斗罗大陆|武动乾坤|大主宰|圣墟|仙逆|求魔|唐家三少|天蚕土豆|我吃西红柿|诸天|万界|系统流|无敌流|洪荒|修真|网游|电竞|签到`
2. 新增一条规则（放在「经典文学」之前）：`("诗歌散文", "诗歌|诗集|散文|随笔|飞鸟集|泰戈尔|海子|面朝大海|北岛|顾城|席慕蓉|余光中|里尔克|聂鲁达")`。
3. 补一组回归测试：用真实书名（神墓/遮天/吞噬星空/玄幻:我天命大反派）断言 `primary_category` 落进 `男频网文`；
   泰戈尔/飞鸟集/海子 落进 `诗歌散文`；同时断言两类的 `family_of` 不同。

### 2.2 口味来源（Q1：书库也算强偏好）

新增 `crates/dailybooks-core/src/taste.rs::record_like_titles(conn, titles: &[String]) -> usize`：
- 对每个书名 `core_key` 非空 → `feedback::set_feedback(conn, key, "like", family, "")`（已存在则不覆盖「不喜欢」）；
- 用 `tags::tag_book(title, "", category)` 生成标签 → `taste::update_tags(conn, &tags, true)`。

调用点：
- `zlib_sync.rs` 在写快照后，把 `library` 与 `downloads` 的书名批量交给 `record_like_titles`；
- `download_jobs.rs` 成功分支（`insert_download` 后）对单本调用；
- `bookshelf_add`（本地导入/加入书架）不自动喜欢（避免把误导入的书当偏好）。

### 2.3 家族配额与先验

- `recommender.rs::family_weights`：把写死的 `INTEREST_WEIGHTS` 改为「默认值 × (0.5 + 1.5 × 书库该家族占比)」，
  书库为空时退化为默认值（保持现有测试语义）。
- `taste::library_prior`：入参改为 `library + downloads`（调用点 `recommender.rs:2044`），
  `PRIOR_STRENGTH` 2.0 → 6.0（书库 100 本同族时 α≈7，期望 0.875）。
- 删除 `hide_adult` 过滤路径（见 §8）。

### 2.4 推荐流排序

- `feed.rs::online_items`：在 `language_rank` 稳定排序后，再按 `taste::expected_tags` 降序做稳定二次排序
  （同语言块内按口味；中文仍在前）。
- `feed.rs` 阶段顺序改为固定 `Online → Today → Catalog → Downloads`（不再「有今日书单就跳过 Online」）；
  今日书单从 `Today` 阶段进入，池子按 `booklist.pool` 原顺序。
- `catalog_item` / `download_item` 增加口味分字段 `taste`（0–1），供前端显示「按口味」不强制。

### 2.5 验收方式

- 单测：词表分类、`record_like_titles` 幂等、`family_weights` 随书库变化、`online_items` 口味排序稳定。
- 集成：mock 书库 20 本男频 + 20 本诗歌 → 生成推荐 → 前 20 本中男频 ≥ 12 本。

---

## 3. 换一批、下拉、预载与卡顿（AC3、AC4）

### 3.1 后端

`feed.start` 新增可选参数 `shuffle: bool`（默认 `false`，保持老行为）：
- `FeedSession` 增加 `shuffle: bool`；
- `Online` 装载时：同 `language_rank` 组内用 `rand` 打乱（`rand` 已是 service 依赖）；
- `Today` 装载时：池子从随机下标开始循环取；
- `Catalog`：随机起始页（`catalog_page = rand(0..pages)`）；
- `Downloads`：随机 offset（最多 200 条）。
- `used` 只在本会话内去重，换一批 = 新会话，自然放开。

### 3.2 前端

- 把 `RefreshIndicator` 提到 `_buildBody` 最外层（空态、加载中、同步中都能下拉）。
- 下拉与右上角按钮统一调 `refresh(shuffle: true)`：`feed.reset` → `feed.start{shuffle:true}` → 清空卡片与去重集合；
  按钮在请求期间显示转圈，且给出「正在换一批…」文案。
- 预载：
  - `_pageSize` 12 → 24（后端上限 30）；
  - 触发阈值从 500px 提到 1.5 屏；预取下一批时**同时预热封面**（只发请求、不入树）；
  - `_loadMore` 加 `seq` 令牌，避免与下拉刷新串号。
- 卡顿：
  - 瀑布流从 `SliverToBoxAdapter(Column)` 改为两列 `SliverList`（`SliverChildBuilderDelegate`），卡片离屏不 build；
  - 列高改为增量维护，不再每次 build 全量累加；
  - `CoverImage._fileCache` 改为 LRU（上限 120 张 / 80MB）；
  - 网络封面共用一个 `HttpClient`（不再每张一个）；
  - 同步轮询 `setState` 只在文案或状态真的变化时触发。

---

## 4. 封皮与豆瓣评分（AC5、AC6）

### 4.1 封皮

- `zlib.rs::build_card`：从 `<z-bookcard>` 内部取第一张 `<img src>`（过滤 `.svg`，只认 `cdn-zlib`/`covers`），
  输出 `cover`；`fetch_mylibrary`、`fetch_download_history` 对 `cover` 做 `absolute_url`。
- `schema.rs`：`catalog_books` 加 `cover`；`catalog.rs::import_snapshot` 落库。
- `feed.rs`：`catalog_item` / `download_item` 输出 `cover`。
- 前端 `CoverImage` 已有兜底（失败/空 → 设计封面），不改。

### 4.2 豆瓣评分（Q2：全量补齐，限速）

- `book_detail.rs::parse_douban_subject` 增加 `votes`（`(\\d+)人评价`），补夹具 `douban_subject_with_votes.html`。
- 新增 `dailybooks-net::douban::suggest_url(title) -> Option<String>`（`/j/subject_suggest`，带 Referer）。
- `douban_content` 加 `rating` / `votes` 列与读写参数。
- 新增后台补齐线程（`dailybooks-service/src/douban_enrich.rs`）：
  - 触发：`zlib.sync` 完成后、以及 `feed.start` 时若缓存缺失数量 > 0 且距上次尝试 > 30 分钟；
  - 范围：全量推荐候选（公开推荐 + 今日书单 + 书库 + 下载记录，去重后最多 300 本/轮）；
  - 节奏：每本间隔 1.5 秒（约 40 本/分钟，一轮 300 本约 7 分钟），失败后该本 30 分钟内不重试，整轮失败 5 次即停；
  - 写 `door_state.douban_enrich = {at, done, failed, total}`，前端「设置 → 数据」可看进度（只读展示）。
- 前端显示规则：卡片评分优先 `douban_rating`（10 分制，带「豆瓣」小字），没有则 `rating`（zlib 5 分制 ×2，带「zlib」小字）；
  详情页显示豆瓣评分 + 评分人数 + zlib 评分（都标来源）。

---

## 5. 阅读页（AC7）

### 5.1 翻页动画

- `page_turn.dart`：新增 `ReaderPageTurn.simulation`（折角仿真），用 `CustomPaint` 画两条二次贝塞尔 + 折痕阴影 + 背面镜像，
  参数：折角起点跟手、动画 300ms、阴影 25px；低端机（帧耗时 > 24ms 连续 3 帧）自动降级为 `cover` 并提示一次。
- 动画时长可调（`reader_page_anim_speed`，默认 300ms），`perspective` 随动画时长推导。
- 修复：`_scrollMode` 只在「上下滚动」时禁用横向滑动；「点击区域=上下翻页」不再禁用横向滑动。
- 自动阅读：接上 `PageTurnPage.onPageTurned`，动画播完再计时下一页。
- 在线书：章节双缓冲预取（当前章 + 下一章正文缓存），翻章时用 `PageTurnPage` 以「章」为单位过渡；
  网络未回来时先显示「下一章加载中」占位页，回来再填字，不再整屏遮罩。
- EPUB/PDF：Dart 侧加过渡层（淡入/滑动 200ms），翻页按钮与滑动都走过渡；网页翻页完成回调后再结束动画。

### 5.2 选项与页眉页脚

- 页眉/页脚：左/中/右三栏，内容可选：章节名 / 时间 / 电量 / 页码 / 全书进度 / 书名 / 无；可整体开关；
  四种阅读模式（TXT / 在线 / EPUB / PDF）共用。
- 电量：原生 `MethodChannel("dailybooks/battery")` 读取（不加第三方依赖），每 60 秒刷新；时间每秒刷新（只在页脚可见时）。
- 九宫格点击区域：9 格可各自指定动作（菜单/下一页/上一页/下一章/上一章/朗读上一段/朗读下一段/加书签/目录/全文搜索/朗读暂停继续），
  默认照主流阅读器：左列上一页、右列下一页、中中菜单；没有一格是菜单时强制恢复中中格。
- 字重（正常/粗体/细体）、页边距上下、首行缩进 0–4 字，四种模式尽量透传（EPUB/PDF 通过 JS `setTypography` 扩展字段）。

### 5.3 EPUB/PDF 排版透传

- `epub_pdf_view.dart` 的 JS 接口扩展：字体族、页边距、段距、对齐、首行缩进、字重；
- `setTypography()` 在设置变更时即时调用（不再重建整个 WebView）；
- 目录：EPUB 用 `book.locations`/spine 生成，PDF 用 worker 的 outline（已有则复用）。

---

## 6. 听书（AC8，Q4：四种格式都要高亮）

### 6.1 朗读粒度与队列

- 新概念：`TtsParagraph { chapterIndex, index, text, startOffset, endOffset }`。
- 文本来源：
  - TXT：整本按行切段，段带全书字符偏移；
  - 在线章节：当前章按行切段（跨章由 `onChapterEnd` 取下一章）；
  - EPUB：JS `getText()` 取当前节文本按行切段（节末 `onChapterEnd` 翻到下一节）；
  - PDF：JS 取当前页文本按行切段（页末自动翻页）。
- `TtsService.speakQueue` 改为接受段落列表并暴露 `currentParagraph`、`paragraphProgress`、`currentChapter`。

### 6.2 高亮

- TXT / 在线：`TxtPaginator` 每行带 `(startOffset, endOffset)`；朗读进度（词级 offset）→ 当前段 → 行区间 →
  `ReaderText` 对该行文字换强调色（照开源阅读：只换字色，不画底色）。
- EPUB / PDF：JS 接口 `highlightParagraph(text)`：在当前节/页找该段文字，包一层 `<span style="color:accent">`；
  找不到（跨页/跨节）则高亮整节/整页并给一次提示；切换段落时先清除上一处。
- 暂停/停止/手动翻页：清除高亮（照开源阅读行为）。

### 6.3 播放器面板

底部面板（替换现有弹出菜单）：
- 第一行：上一章 · 上一段 · 播放/暂停 · 停止 · 下一段 · 下一章；
- 第二行：倍速滑条 0.5–2.0（显示当前倍率，改速立即生效）；
- 第三行：定时关闭（关闭/5/10/15/30/60/90/180 分钟，显示剩余）；
- 第四行：音色 / 朗读引擎（沿用现有列表）；
- 点正文任意段：从该段开始朗读并继续整章。

### 6.4 锁屏 / 通知栏

- 现有 4 按钮保留；标题改为「书名 · 章节名」，第二行显示当前段前 20 字；进度条用 `PlaybackState.setProgress`（段落级）。
- `TtsService` 的 `notifyListeners` 接到阅读页（`ListenableBuilder`），不再靠定时 setState。

---

## 7. 推荐页搜索框（AC9）

- `feed_screen.dart` 顶部额度条右侧（未登录时额度条不显示 → 搜索框仍在，点击提示先登录）加输入框 + 搜索按钮。
- 调用 `zlib.search {keyword}`（已有）：结果底部面板列出书名/作者/评分/格式，每条带「下载」按钮；
  点下载 → `download.run` → `download.status` 轮询 → 成功后「加入书架」并提示（复用详情页 `_waitDownload` 逻辑，抽成公共函数）。
- 结果列表显示被过滤数量（CBZ 开关仍生效）。
- 接口不变，仅前端新增调用。

---

## 8. 移除成人过滤（AC10）

- `zlib_screen.dart`：删除「隐藏 18+ 内容」开关、「查看词表」与词表内容。
- `feed.rs` / `handlers_net.rs` / `handlers_core.rs` / `zlib_sync.rs`：不再读 `zlib_hide_adult`，不再调用 `is_adult_title`。
- `config.rs`：`zlib_hide_adult` 从 `default_settings` 与 `SETTING_KEYS` 移除（老库里的残留键被 `sanitize_settings` 丢弃）。
- 词表常量与 `is_adult_title` 保留（其它地方可能引用），但推荐/搜索路径不再使用；补一条测试断言「18+ 标题不再被过滤」。

---

## 9. 测试计划

| 层 | 测试 |
|---|---|
| taxonomy | 男频书名落 `男频网文`、诗歌落 `诗歌散文`、老规则不回归 |
| taste/feedback | `record_like_titles` 幂等、已「不喜欢」不被覆盖、书库影响 `family_weights` |
| recommender | 书库 20 男频 + 20 诗歌 → 前 20 本男频 ≥ 12 |
| feed | `shuffle:true` 两次结果不同；阶段顺序固定（Online 先出）；口味排序稳定；换一批重合 ≤ 1/3 |
| net | `build_card` 解析封皮；mylibrary 封皮绝对化；豆瓣 votes 解析 |
| service | 豆瓣补齐限速与退避（mock 服务器 + 时钟注入）；下载写喜欢；不写重复 |
| Flutter | 下拉在空态可用；换一批调用 `feed.start{shuffle}`；预载阈值；封面 LRU；翻页仿真不崩；九宫格动作；TTS 段落推进/高亮/面板；搜索框下载 |
| 实机 | 模拟器截图：推荐页换一批前后、封面、豆瓣评分、翻页动画帧、页眉页脚、听书高亮、播放面板、搜索下载 |

---

## 10. 文件清单

Rust：
- `crates/dailybooks-core/src/taxonomy.rs`、`taste.rs`、`feedback.rs`、`schema.rs`、`catalog.rs`、`recommender.rs`
- `crates/dailybooks-net/src/zlib.rs`、`book_detail.rs`、新增 `douban.rs`
- `crates/dailybooks-service/src/feed.rs`、`handlers_net.rs`、`handlers_core.rs`、`zlib_sync.rs`、`download_jobs.rs`、新增 `douban_enrich.rs`
- `crates/dailybooks-service/tests/v33_privacy_sync.rs`（更新）、新增 `v34_feed.rs`

Flutter：
- `mobile/lib/screens/feed_screen.dart`、`widgets/feed_card.dart`、`widgets/cover_image.dart`
- `mobile/lib/screens/reader_screen.dart`、`reader/page_turn.dart`、`reader/reader_theme.dart`、`reader/reader_settings_sheet.dart`、
  `reader/epub_pdf_view.dart`、`reader/progress_sheet.dart`、`reader/toc_sheet.dart`
- `mobile/lib/tts/tts_service.dart`、`mobile/android/.../TtsForegroundService.kt`、`MainActivity.kt`
- `mobile/lib/screens/zlib_screen.dart`（移除成人开关）、`screens/book_detail_screen.dart`（豆瓣评分）
- 测试：`mobile/test/` 新增 6 个文件

文档：`docs/API_V3.md`、`CHANGELOG.md`、`README.md`、本目录三份文档。

---

## 11. AC 覆盖

| AC | 由哪节关闭 |
|---|---|
| AC1 口味排序 | §2.1–2.4 |
| AC2 下载即喜欢 | §2.2、§9 service 测试 |
| AC3 换一批 | §3.1–3.2 |
| AC4 预载与流畅 | §3.2 |
| AC5 封皮 | §4.1 |
| AC6 豆瓣评分 | §4.2 |
| AC7 翻页动画与选项 | §5.1–5.3 |
| AC8 听书 | §6.1–6.4 |
| AC9 推荐页搜索 | §7 |
| AC10 移除成人过滤 | §8 |

---

## 12. 风险与回滚

| 风险 | 影响 | 应对 |
|---|---|---|
| 豆瓣限流 / 403 | 评分补齐变慢或整轮失败 | 1.5s 间隔、失败退避 30 分钟、连续 5 次失败停轮；卡片回落 zlib 评分 |
| EPUB/PDF 高亮定位失败 | 高亮不显示 | 降级为整节/整页高亮 + 一次提示；不影响朗读 |
| 仿真翻页掉帧 | 低端机卡 | 帧耗时检测自动降级为覆盖 |
| 换一批导致「看过的书重复出现」 | 体验变差 | 会话内仍去重；换一批重合度 ≤ 1/3 作为验收 |
| 书库自动喜欢污染口味 | 误判 | 「不喜欢」优先于「喜欢」；可在设置里「重置口味」 |

回滚：所有改动按 AC 分 6 个提交（推荐 / 换一批预载 / 封皮评分 / 阅读页 / 听书 / 搜索与移除过滤），
任一提交可单独 revert；数据库迁移只加列，可安全回退。

---

## 13. 明确不做

- 不做桌面端。
- 不复制开源阅读代码/素材。
- 不加翻页音效、双击手势、拖动调亮度。
- 不重写推荐算法架构。
- 不做 EPUB/PDF 的双页/段评等冷门功能。

---

## 14. 实现记录（2026-12-27）

- 故事、方案均按检查点 1 / 2 的确认执行；用户新增的两条要求（推荐页下拉换一批 + 预载；推荐页额度旁搜索框）已纳入 §3.2、§7。
- 「成人词表无需展示，展示和隐藏的功能都不使用」→ 已按 §8 移除开关与词表展示，过滤逻辑停用。
- 与方案有出入的地方（都写在验收记录里）：
  - 翻页方式实际为 6 项（覆盖 / 滑动 / 仿真 / 无动画 / 上下滚动 / 淡入淡出），方案写的「五种」是旧口径。
  - 听书高亮最初只按「整页文本」算偏移，实测会把整页染成强调色；已改成按段换算，并在设备上复验（见验收记录截图 14）。
  - 本地 TXT 听书最初从全书第一句念起，与「朗读眼前内容」不符；已改成从当前页所在段开始，并在分页模式下自动翻页跟随。
  - 同步进行中点「换一批」会一直转圈（转圈状态没人复位），已加兜底复位与回归测试。
- 验证：Rust 工作区单测全绿；Flutter `flutter analyze` 0 错误、`flutter test` 全绿；模拟器截图见
  `docs/ship/2026-12-27-feed-reader-fixes-evidence/`（需要登录态的路径与中文语音播放在模拟器上无法验证，已列出）。

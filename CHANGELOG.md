# 更新日志

版本号只在 `backend/app/__init__.py` 的 `__version__` 定义一处，
`pyproject.toml` 通过 `dynamic = ["version"]` 从这里读。

## v2.1.2 — 2026-12-26

### 修复

- **点了下载一直停在「正在提交 N 本…」**：`POST /api/download` 之前在请求线程里
  同步调用 `read_quota()`，每次提交都起 Playwright 打开 Z-Library 下载页；
  站点的 `Checking your browser ...` 校验常要 30~120 秒，校验被拦时更久，
  而且 `quota_session` 一次只跑一个操作，连点提交/前一个请求卡住时会继续排队。
  - 提交时改为只读**额度缓存**（内存或 `door_state` 持久化值），**绝不开浏览器**；
    缓存额度不足直接 409，提交本身 0.01 秒返回 job_id 并启动后台下载线程；
  - 下载每成功一本本地扣减缓存额度并写回持久化；
  - 真实额度仍由 Z-Library 下载接口校验；读取最新额度用显式刷新。
- 同步补上：`today_booklist` 从候选池补位时也会后台补新书的豆瓣简介/高赞短评。
- 测试新增「提交不打开浏览器读额度」断言 + 全部下载 API 用例按缓存额度契约更新。

## v2.1.1 — 2026-12-26

### 修复 / 新增

- **已下载的书仍然被推荐**（如《乙女游戏逃生版》）：`downloads` 表里下载成功（ok=1）
  的书之前没有算进「已拥有」，只看了快照里的下载历史。现在 `catalog.download_rows()`
  合并实际下载成功的记录，`owned_keys` / `is_owned` 统一剔除；实测今日书单已不再出现
  《乙女游戏逃生版》《罗杰疑案》《恶意》《油炸绿番茄》等已下载书。
- **每次启动服务自动刷新书库并重算推荐**：新增 `services/library_sync.py`，FastAPI
  startup 事件在 daemon 线程里：
  1. 立刻用本地数据重算今日书单（成功下载过的书直接从推荐里剔除，热启动也无需等网络）；
  2. 若已绑定 Z-Library 账号，登录后抓取账号的 `mylibrary`（线上书库，多页）与
     `users/downloads`（下载历史），写回快照，再重算一次今日推荐；
  3. 排除已下载后候选不足时，后台预热搜索缓存（最多 6 个词）并再算一次，尽量凑满
     `book_count` 设置的 30 本；
  4. 结果/失败原因记录在 `door_state("library_sync")`；抓取失败保留本地书库不覆盖，
     不影响服务启动和页面打开。设置项 `startup_sync`（默认开）。
  - `ZlibClient.search()` 也改为轮询等待浏览器校验后的结果卡片，不再 25 秒就误判无结果。
- **Z-Library 登录一直失败 / 获取不到额度**：站点现在会先返回 503 的
  `Checking your browser ...` 浏览器校验页，JS 校验通过后才显示登录表单并跳回首页；
  旧流程在 `click()` 等导航、又要求跳到 `/profile/`，导致误判失败。
  - 等登录表单**可见**，点击不等待导航（`no_wait_after`），以拿到
    `remix_userkey` cookie 为准；
  - 把登录态 `storage_state` 持久化到数据目录 `zlib_browser_state.json`（600），
    额度/下载/重启后直接复用 cookie，不必每次重新过校验；
  - 登录验证下载页时顺手读出额度并返回，额度 API 不再重复导航第二次；
  - 额度结果持久化到 `door_state("zlib_quota_cache")`：进程重启后页面**秒显上次额度**，
    不会一直卡在「正在读取剩余下载额度…」；失败结果不落盘。
- **浏览器缓存旧页面**：部署新版后浏览器仍用旧的 `app.js`/`style.css`，
  看不到豆瓣简介、仍是模板 `why`。静态资源 URL 加 `?v=版本号`，并新增中间件对
  `/static/*` 和 `/`、`/admin`、`/catalog` 返回 `Cache-Control: no-cache, must-revalidate`。

### 本机

- 桌面新增 **每日书单.app**（启动器，图标取仓库最新版安卓 `ic_launcher.png`）：
  双击会确保本地服务在跑后再用默认浏览器打开 http://127.0.0.1:8000/。

## v2.1.0 — 2026-12-26

**书单每本都带豆瓣简介 + 高赞短评**，不再用「豆瓣 9.1 分、多少人评价，属于某方向的口碑新书」凑数。

### 新增

- `services/book_content.py`：从豆瓣条目页解析**完整简介**和**有用数最高的 3 条短评**
  （作者/评分/内容/有用数/日期/原文链接）；按 `core_key` 缓存 30 天（`book_content` 表）。
- 豆瓣联想接口 `j/subject_suggest` 为没有豆瓣 URL 的书补条目；对
  「【丛书名】主标题」「主标题：副标题」做标题变体重试。
- 生成书单后后台线程自动补齐缺内容的书（`content_auto_enrich`，不在热路径等待）；
  也支持 `POST /api/books/content/refresh` 和 CLI `daily-books enrich-content [--day] [--force]`。
- 书单接口补充 `douban_url / summary / summary_source / reviews / content_ready` 字段。
- Web 书单卡：新增「豆瓣简介」面板与「豆瓣高赞短评」面板；**当有真实简介/短评时，
  不再显示模板 `why`**（大模型写的一句推荐语保留）；没有豆瓣条目的书仍用模板兜底。
- 安卓 Book 模型与书单卡同步支持简介与短评（最多 3 条）。
- 新增 `backend/tests/test_book_content.py`（9 个用例：解析、排序、截断、缓存、变体搜索、失败降级）。

### 实测（2026-12-26 书单 30 本）

- 27/30 补上豆瓣内容：26 本有简介 + 27 本共 80 条高赞短评；3 本豆瓣无对应条目
  （《乙女游戏逃生版》《当代中国心理科学文库》《阿瑟·克拉克科幻经典》）保持无简介。
- 例：《钟表馆事件》简介 318 字 + 3 条短评；《流俗地》简介 387 字 + 3 条短评。

## v2.0.1 — 2026-12-25

### 修复

- **批量下载全部失败：`Cannot switch to a different thread`**
  `ZlibSession` 把 Playwright 会话固定在工作线程上，但 `download_best`
  把工作线程里拿到的 Playwright `APIResponse` 对象返回给调用方（下载任务线程），
  再访问 `resp.ok` / `resp.body()`，触发 greenlet 线程亲和性错误。
  现在在工作线程内就把响应读成普通 Python 数据（status/headers/body bytes），
  调用方只碰普通数据；新增 `tests/test_zlib_download.py` 用线程绑定桩做回归测试。

### 说明（下载额度）

- 失败的 7 次尝试里 Z-Library 实际已返回文件，额度按次扣减（当时显示已用 7/10）。
  修复后已重新下载成功 3 本到 `~/Downloads`：`乙女游戏逃生版（无限流）.epub`、
  `恶意 = 悪意.epub`、`罗杰疑案.epub`。

## v2.0.0 — 2026-12-25

**性能 100 倍提升 + 安卓端完全本地离线运行。**

### 性能：书单生成 156 秒 → 约 0.1 秒（实测 1200×+）

根因：推荐算法本身只要几十毫秒；慢的是热路径里同步等大模型（155.9 s）、
缓存未命中时起 Playwright 搜索（约 40 s/词）、以及热路径里抓豆瓣。

- **热路径 100% 本地**：`generate()` / `today_booklist()` / `reshuffle()` / 反馈
  不再发任何网络请求；`build_with_pool(..., allow_network=False)` 默认只读缓存。
- **大模型推荐语后台异步**：书单立即返回模板文案（`why_source: "template"`）；
  `schedule_llm_reasons()` 后台线程生成后写回，只替换 `why`，不覆盖用户换批/反馈。
- **搜索缓存跨天复用 7 天**；热路径只读缓存，显式预热用 `daily-books warm [--douban]`。
- **豆瓣候选只读本地**：`load_douban_pool(allow_fetch=False)` 默认离线；解析结果按
  文件 mtime 做进程内 memo；`ratings.attach_many` 整批只加载一次候选池。
- **延迟导入 httpx**：离线路径不再付 ~0.8 s 的 httpx/httpcore 导入成本。
- **SQLite `synchronous=NORMAL`**（WAL 下安全，写入更快）。
- **实测**：`POST /api/books/refresh` 88–125 ms（原先 156–274 s），
  `GET /api/books/today` 4.7 ms，`GET /api/catalog` 3.7 ms，
  `GET /api/export/bundle` 11.6 ms，后端全量测试 124 s → 10.7 s。
  详见 [docs/PERFORMANCE.md](docs/PERFORMANCE.md)，可用 `scripts/bench.py` 复现。

### 安卓端：纯 Dart 本地引擎，完全离线

`mobile/` 不再连接后端，APK 内自带完整推荐引擎：

- `lib/core/taxonomy.dart` / `tags.dart` / `taste.dart` / `engine.dart`：
  纯 Dart 移植的分类规则、6 维标签、Beta Thompson Sampling、综合分、探索位配额、
  历史轮换、换一批、自动补位、目录标签/格式筛选/搜索。零 Flutter 依赖。
- `lib/core/store.dart`：本机 JSON 状态（原子写入 App 私有目录）。
- `lib/local/local_client.dart`：按 `BooksGateway` 接入界面，页面完全不感知后端。
- 新增依赖：`path_provider`、`file_selector`、`url_launcher`、`test`（dev）。
- App 启动直接进入主界面，不再需要连接地址/密码；设置页可导入/粘贴桌面数据、
  调本数/探索比例、查看与重置口味。
- 书单卡片显示多维标签、综合分，并支持「喜欢 / 不感兴趣」；书库页支持格式筛选。
- **下载**：离线模式点击打开 Z-Library 页面，由系统浏览器完成下载（无需服务器）。
- **数据同步**：新增 `GET /api/export/bundle`，后台 #设置 有「导出安卓离线数据（JSON）」
  按钮；导出包不含任何账号密码/密钥（有测试覆盖）。安卓端导入 127 本书约 34 ms。
- **纯 Dart 引擎实测**：generate(20) 54–83 ms、today 0 ms、点踩补位 11–19 ms、
  换一批 7–13 ms、目录检索 1 ms。
- 新增 `mobile/test/engine_test.dart`，CI 在构建 APK 前运行 `flutter test`。

### 其它

- `docs/PERFORMANCE.md`、`scripts/bench.py`。
- 后台 #设置 的启用大模型提示更新为「异步后台生成，书单秒出」。
- `daily-books warm`：显式预热 Z-Library 搜索缓存（可同时 `--douban` 刷新豆瓣池）。

## v1.4.1 — 2026-12-25

### 修复

- **README 截图丢失**：清理验证产物时误删了 `docs/screenshots/`，README 首页的
  截图引用变成死链。已重新截取今日书单页和书库目录页（含格式筛选、直接下载、
  标签折叠等新功能）。

## v1.4.0 — 2026-12-25

推荐算法与书库体验的一批改进。

### 新增

- **综合分**：多来源评分加权混合（豆瓣 0.6 / 起点 0.3 / QQ阅读 0.25 / Z-Library 0.15），
  缺的来源直接忽略而不是按 0 分算，避免没上豆瓣的书被压低。作为加分项融入排序。
- **探索位**：`settings.explore_ratio`（默认 0.2）。留 20% 坑位给「权重最低、反馈最少」
  的方向，避免书单永远是男频网文。`explore=0` 时与旧行为完全一致。
- **书单自动补足**：缓存本数少于设置值时从候选池补齐（纯本地，不发网络请求），
  补进来的书会重新生成推荐理由。解决了「设置 20 本但只显示 8 本」。
- **标签栏折叠**：书库目录页的分类标签默认只显示前 6 个，点「展开全部 ▾」换行铺开，
  不再横向滑动。
- **格式筛选**：书库页按格式筛选（EPUB / PDF / TXT / AZW3 / 全部），`GET /api/catalog/formats`。
- **书库直接下载**：书库里每本书加了「下载」按钮，方便补下以前的书
  （`POST /api/catalog/download`，复用已有的下载 job 机制）。
- **下载目录可选**：`settings.download_dir`，后台可填绝对路径。三级回退：
  设置 → `DAILY_BOOKS_DOWNLOADS` 环境变量 → 系统默认；目录不可写时自动回退不报错。
- **首页标签栏改为「本单标签」**：不再显示书库分类统计，改为当前书单自己的多维标签，
  点标签跳 `/catalog?q=标签`。
- **下拉框样式**：去掉原生箭头，改用 CSS 画的箭头（离右边框 11px），focus 时边框变主色。

### 修复

- **`（内容略）` 污染源码**：上次清理历史时 `--replace-text` 误把代码里的分类名
  `成人向加料` 替换掉了，导致 `HIDDEN_CATEGORIES` 失效、书库标签里出现不该公开的分类。
  已恢复 4 处代码 + 1 处测试。
- **Z-Library 额度读取失败**：额度是页面加载后异步拉取的，`wait_for_selector` 只等元素
  出现不等文本渲染，`inner_text()` 拿到空串就误报「登录已失效」。改为轮询等文本出现，
  并加一次重试。
- **登录后立即跳转会读到未登录页**：cookie 出现不代表服务端会话生效，加了 3 秒等待。

### 已知限制

**网文平台评分抓不到。** 实测：
- 起点详情页有 JSON-LD 结构化数据，但**没有 aggregateRating**（站方不公开评分）
- 番茄阅读搜索页有**字体加密反爬**，页面文本是乱码
- QQ阅读搜索接口 404

所以网文评分实际只有豆瓣（能搜到的）+ Z-Library 自带分。
代码里保留了抓取器，但拿不到数据。

## v1.3.0 — 2026-12-25

多来源评分：一本书不再只有一个豆瓣分。

### 新增

- **`services/ratings.py`**：把多个来源的评分归一到 0~10 统一展示。
  - Z-Library 自带评分（5 分制，直接可用）
  - 豆瓣（先查本地池，查不到再用 Playwright 渲染搜索页抓）
  - 起点 / QQ 阅读（尽力抓，见下）
  - 按来源可信度排序（豆瓣 > 起点 > QQ > Z-Library），最多 4 个
- **`Book.ratings` 字段**：前端显示成 `豆瓣 9.0` / `起点 8.7` / `Z-Library 4.2/5`
  的小标签，按分数分色，有链接的可点。没有 ratings 的老数据自动退回单值显示。
- **`daily-books enrich` 命令**：给书单里没有评分的书用豆瓣搜索补分
  （每本约 5 秒，做成单独命令而不是塞进书单生成）。
- **评分缓存**：`rating_cache` 表，同一本书一周内不重复抓。

### 已知限制

**起点和 QQ 阅读的评分抓不到。** 实测：
- 起点 `www.qidian.com/so/<书名>.html` 返回 202（反爬验证页）
- QQ阅读 `book.qq.com/search?keyword=` 返回 404

代码里保留了抓取逻辑（万一以后可用），但默认拿不到数据，实际来源只有
豆瓣 + Z-Library。豆瓣搜索页是 JS 渲染的，纯 HTTP 也拿不到，所以用了 Playwright。

### 修复

- `_to_book` 输出的 `rating` 混了两种制式（豆瓣 10 分制、Z-Library 5 分制），
  新增 `rating_scale` 字段标出来，避免归一化时算错。

## v1.2.1 — 2026-12-25

### 修复

- **关掉自动补位后，被踩的书还留在书单里**。`auto_refill=false` 时
  `refill()` 直接返回、没有剔除，导致点「不感兴趣」的书照样显示。
  现在不管补不补位都会先移除，只是 `only_remove=true` 时不再补新书。

## v1.2.0 — 2026-12-25

隐私清理与体验补充。

### 隐私

- **从仓库和 git 历史中移除 `archive/`**：旧版页面留档里是真实的每日推荐书单，
  开源后等于公开阅读偏好。用 `git-filter-repo` 重写了历史，所有提交哈希已变化。
  文件备份在仓库外的 `reading/archive-backup/`。
- **重写 `legacy/reading/README.md`**：旧版 README 里写了个人阅读画像
  （各方向藏书数量、成人向书目的数量），已改写成纯粹的旧版实现说明。
  历史中的敏感词也用 `--replace-text` 一并抹除。

### 新增

- **安卓端「换一批」**：书单页工具条加了换一批按钮，调 `POST /api/books/reshuffle`。
- **补位开关**：`settings.auto_refill`，控制点「不感兴趣」后是否立刻从候选池
  补一本。默认开（书单数量不掉）；关掉后书单会变少，需要手动点「换一批」。
  后台 #设置 有开关。

## v1.1.0 — 2026-12-24

多维度口味建模。核心改动是「一本书不再是一个分类」。

### 新增

- **多维标签体系**：一本书从 6 个维度打 5–10 个标签
  （题材 / 基调 / 节奏 / 时代 / 受众 / 主题）。互斥维度各只取一个，
  避免「快节奏 + 慢热」这种矛盾组合；题材会反推默认时代和基调。
- **Thompson Sampling 口味模型**：每个标签独立维护 `Beta(α, β)`，
  点赞加 α、点踩加 β（强度 ×1.6）。打分用采样而非期望值，
  没见过的标签方差大、偶尔被采样成高分，天然带探索。
  一次反馈同时更新这本书命中的全部维度。
- **候选池 + 换一批**：生成书单时同时算出候选池（本数 × 3）。
  `POST /api/books/reshuffle` 换一批，已点赞的保留。
- **踩完自动补位**：点「不感兴趣」立刻从候选池补一本，书单数量不掉。
- **格式优先级可配**：`settings.format_priority` / `format_disabled`
  替代写死的 `FORMAT_ORDER`；后台 #设置 做成可拖动排序列表，
  左侧 ⋮⋮ 拖动、右侧开关停用。
- **标签级口味展示**：后台显示每个标签的偏好百分比，支持一键重置
  （`POST /api/feedback/reset`）。

### 修复

- 后台「口味反馈」的标签级口味区块被误插进 catch 分支，正常路径不显示。
- 反馈打标时用 `family`（英文族名）当分类，导致题材兜底失效；
  改为查 `catalog_books` 的真实分类和作者。
- 首次初始化 `POST /api/auth/setup` 只接受本机请求，避免局域网内被抢设密码。
- Playwright 会话用错 API（`close()` 应为 `stop()`），一次异常后整个
  浏览器会话永久失效，直到重启服务。

### 性能

- `GET /api/zlib/quota` 改为缓存优先（Z-Library 上真读要 38 秒），
  只有 `?refresh=1` 或缓存为空时才真读。
- `today_booklist` 不再因为本数设置变化就同步重算，避免首页白屏几十秒。
- 大模型调用超时放宽到 120 秒并重试一次（首次请求常有冷启动延迟）。

## v1.0.0 — 2026-12-24

首个版本。

- 每日书单：Z-Library 线上书库 + 下载历史 + Z-Recommend + 豆瓣榜单
- 自定义推荐本数（1–50），配额按口味权重分配
- 线上书库目录：点标签浏览、搜索、分页
- 一键下载：自动挑评分最高的 epub 存到本地
- 后台：登录 Z-Library、绑邮箱（Magic Email 取入口）、配大模型
- 网页前台 + Flutter 安卓客户端
- 凭证 Fernet 加密落库，仓库自带扫描器

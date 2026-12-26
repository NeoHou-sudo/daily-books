# Daily Books v3 设计文档（重建版）

> 说明：本文件根据 2026-12-25 远端工作区里已确认的 v3 规划汇总重建（远端当时不可达，
> 本地仓库停在 v2.0.1：Python 后端 + 纯 Dart 安卓端）。原 32 项计划里的新增模块
> —— 书架管理、阅读器、书源规则引擎、TTS 听书、WebDAV 备份、本地备份 —— 全部保留。
> 算法部分（taxonomy → tags → taste → catalog → candidates → quota/choose → recommender）
> 以现有 Python/Dart 实现的行为为准逐条移植，旧测试是验收基线。

## 1. 目标形态

- **一套 Rust 核心**（`crates/`）：推荐算法、存储、网络服务、书源引擎、TTS、备份全部下沉到 Rust。
- **桌面端**：Tauri 2 + 静态前端（`desktop/`），WebView 渲染 EPUB.js / PDF.js，TXT 自绘分页；
  托盘保活。
- **安卓端**：Flutter（`mobile/`）+ Rust `.so`（C ABI），保留原有离线能力；新增书架、阅读器、
  书源、TTS。
- **数据全部本地**：SQLite（WAL），沿用系统数据目录；敏感信息 AES-256-GCM 加密后存 `secrets` 表。

## 2. 仓库布局

```
Cargo.toml                   Rust workspace
crates/
  dailybooks-core/           纯算法与时序模型（不碰 IO/网络）：taxonomy, tags, taste,
                             catalog, feedback, ratings, recommender, config, model
  dailybooks-store/          SQLite 存储、迁移、加密密钥、设置读写、书架/进度/书源/缓存表
  dailybooks-net/            Z-Library 客户端与入口发现、LLM、邮箱/豆瓣、多源评分、
                             WebDAV、本地备份（zip + 7 天轮转）
  dailybooks-scraper/        书源规则引擎（JSON 声明式规则：CSS + 正则，可选 boa JS 扩展）
  dailybooks-tts/            平台原生 TTS（macOS AVSpeech / Windows SAPI / Linux speech-dispatcher）
  dailybooks-service/        AppService：统一门面 + JSON 方法分发（桌面与安卓共用）
  dailybooks-ffi/            C ABI（Android .so）
src-tauri/                   桌面壳（命令、托盘保活、窗口）
desktop/                     桌面前端（静态 HTML/CSS/ES Modules，6 个页面 + 阅读器）
mobile/                      现有 Flutter 工程（新增 Rust 桥、书架/阅读器/书源/TTS 页面）
docs/                        DESIGN.md（本文件）、PLAN.md、API.md
```

## 3. 核心算法（阶段 A / B）

行为与 v2.0.1 Python 实现逐条对齐（旧测试 `backend/tests/` 是验收基线）：

| 模块 | 内容 |
|---|---|
| taxonomy | 10 条分类规则（先命中先归类）、`NARRATIVE_SENSITIVE` 防误判、`HOT_BANNED` / `BIG_BOX` / `BAIT_TITLE`、`core_key` 归一化、`display_title` / `category_title`、偏好家族与权重、豆瓣映射、作者提示 |
| tags | 6 维度（genre/tone/pace/era/audience/theme）规则匹配；每维上限（题材 2、主题 2、其余 1）；分类→题材/受众兜底；非虚构兜底；不足 5 个时按题材推断时代/基调等；最多 10 个 |
| taste | 每标签 Beta(α, β) Thompson 采样；先验 `α0 = 1 + 2 × 书库占比`；赞 +1.0、踩 +1.6（×标签权重）；90 天衰减；`composite_score`（豆瓣 .6 / 起点 .3 / QQ .25 / Z-Lib .15） |
| catalog | 快照导入按 `core_key` 去重，只补空字段；`origin=library/downloads`；标签/格式聚合（隐藏「成人向加料」）；分页检索；统计 |
| candidates | zrec / zhot（白名单 + 评分 + 语言 + 长度过滤）/ zsearch（只读 7 天缓存）/ douban（标签+栏目→分类，评分/热度/新鲜度/上榜时长加权）；综合分 |
| quota/choose | 家族权重 × 反馈偏置；最大余数法分配；探索位给低权重、少反馈家族；豆瓣不超过 ceil(30%) 且不补男频；历史轮换惩罚（比例制，下限 0.6）；跨家族补满 |
| recommender | `build_with_pool`（候选池 = 本数 × 3）；`generate / today / reshuffle / refill / history`；`score = base × (0.5 + 0.8×taste) × (1 + 0.3×composite/10)`；`why` 模板与可选 LLM 后补 |

## 4. 数据库（SQLite）

沿用 v2 全部表（`settings`、`secrets`、`llm_providers`、`mail_accounts`、`downloads`、
`booklists`、`door_state`、`catalog_books`、`feedback`、`tag_taste`、`search_cache`、
`rating_cache`），v3 新增：

- `bookshelf`：书架条目（`book_key` 唯一、标题/作者/封面/分类/家族/格式/本地路径/书源 ID 与 URL、
  分组 `group_name`、状态 `want|reading|finished|dropped`、星标、个人评分、标签 JSON、总章节/当前章节、
  进度、时间戳）。
- `reading_progress`：每本一条细粒度进度（章节、页、百分比、定位符：EPUB CFI / PDF 页码 / TXT 偏移）。
- `reading_sessions`：阅读时长记录（开始/结束/秒数/章节范围），用于统计。
- `book_sources`：书源（`id` PK、名称、分组、启用、`rule_json`、更新时间）。
- `chapter_cache`：书源抓到的章节内容缓存（`source_id, book_url, chapter_index` 主键）。
- `backups`：本地/WebDAV 备份记录（路径、大小、时间、类型、远端路径）。
- `tts_state`（可选，存于 `settings`）：语速/音色/自动下一章。

表结构由 `dailybooks-store` 的 `schema()` 幂等创建（`CREATE TABLE IF NOT EXISTS`），
另提供 `ensure_column()` 对旧库做增量补列，不清库。

## 5. 新增模块设计（阶段 C）

### 5.1 书源规则引擎（`dailybooks-scraper`）

JSON 声明式书源（尽量兼容「阅读」/Legado 习惯，但字段精简、可校验）：

```json
{
  "id": "source-id",
  "name": "示例书源",
  "group": "默认",
  "enabled": true,
  "base_url": "https://example.com",
  "charset": "utf-8",
  "headers": {"User-Agent": "..."},
  "search": {
    "url": "{{base}}/search?q={{key}}&page={{page}}",
    "method": "GET",
    "list": "css:.book-list li",
    "name": "css:h3 a@text",
    "author": "css:.author@text",
    "cover": "css:img@src",
    "intro": "css:.intro@text",
    "kind": "css:.tag@text",
    "last_chapter": "css:.latest@text",
    "book_url": "css:h3 a@href"
  },
  "book": {
    "name": "css:h1@text", "author": "css:.author@text", "cover": "css:.cover@src",
    "intro": "css:.intro@text", "kind": "css:.kind@text", "last_chapter": "css:.latest@text"
  },
  "toc": {
    "url": "{{base}}{{book_url}}",
    "list": "css:#list dd a",
    "chapter_name": "css:@text",
    "chapter_url": "css:@href",
    "is_volume": "css:.volume@text"
  },
  "content": {
    "url": "{{base}}{{chapter_url}}",
    "content": "css:#content@html",
    "next_url": "css:a.next@href",
    "replace_regex": ["广告.*?请收藏", "<br\\s*/?>\\n"],
    "purify": true
  }
}
```

规则串支持：
- `css:选择器@text`（默认取文本）、`css:选择器@html`、`css:选择器@attr`（如 `href` / `src` / `data-src`）；选择器为相对当前列表项时，用 `@` 后的属性；`css:` 前缀可省略；
- `regex:模式` 或 `正则##替换`；`$1` 回填；
- `json:a.b.c`（JSON 响应）；
- 多个候选规则用 `||` 分隔，依次尝试；
- URL 模板变量：`{{base}}`、`{{key}}`、`{{page}}`、`{{book_url}}`、`{{chapter_url}}`、`{{url}}`；相对地址用 `base_url` 解析。
- 字符集：`encoding_rs` 处理 GBK/GB2312 等老站点。
- 可选 JS 扩展：`script` 字段（`search`/`book`/`toc`/`content` 前后处理），由 `boa` 引擎执行，
  **放在 Cargo feature `js`（默认关闭）**，避免核心构建体积失控；不启用时 `script` 字段被忽略。

对外接口（service 层）：`sources.list/save/delete/toggle/import`、`sources.validate`、
`sources.search(source_id, keyword, page)`、`sources.book_info`、`sources.toc`、`sources.content`（带缓存）。

**实现约定（`crates/dailybooks-scraper`，详见该 crate 的 `README.md` 与 `src/js.rs`）**

- 默认值：`enabled=true`、`charset="auto"`（按响应头 / BOM / meta / 探测解码）、`group="默认"`、
  `search.method="GET"`、`content.purify=true`；`enabled=false` 的书源抓取返回 `ScrapeError::Disabled`。
- 公开 Rust API：`validate_source(&str)`、`search`、`book_info`、`toc`、`content(source, chapter_url, book_url)`、
  `fetch_url(source, url, timeout)`；以及 `*_with(..., &Fetcher)` 离线注入版本与纯函数
  `eval` / `eval_rule` / `eval_list` / `purify_html` / `decode_html`。
- 规则细节：裸规则默认 CSS；`@text`/`@html`/`@outerHtml`/`@attr`；`模式##替换` 对输入全文替换；
  JSON 响应/JSON 列表项里字段规则可省略 `json:`；`||` 取第一个非空；URL 属性与模板结果均解析为绝对地址；
  列表项为 `<tr>`/`<td>`/`<option>` 时自动包装解析以保留节点结构。
- 正文：`replace_regex` 按顺序在原始内容上替换，再净化（去 script/style、`<br>` 与块级标签断段、剥标签、
  实体解码、压缩空白）；`next_url` 最多合并 8 页，按规范化 URL（去 `#`）与重定向最终地址双重防重复，
  达到上限时第 9 页地址放入 `next_url`；第 2 页起抓取失败保留已得内容。
- JS 协议（feature `js`，默认关闭）：`script` 为对象，支持
  `{ "search": {"before": "...", "after": "..."}, "book": ..., "toc": ..., "content": ... }`
  或扁平键 `beforeSearch/afterSearch/beforeBook/afterBook/beforeToc/afterToc/beforeContent/afterContent`。
  钩子代码可为 `function beforeSearch(ctx){...}` 声明，或直接写函数体（`ctx` 在作用域内）；
  统一 `fn(ctx) -> ctx`，返回 `undefined` 时使用就地修改的 `ctx`。`ctx` 字段：
  - `beforeSearch`: `{baseUrl,url,keyword,page,headers}` → 可改 `url`/`headers`；
  - `afterSearch`: `{baseUrl,url,html,results[]}` → 可改 `results[]` 或 `html`（改 html 会重新解析）；
  - `beforeBook`/`beforeToc`: `{baseUrl,bookUrl,url,headers}`；`afterBook`: `{...,html,book}`；`afterToc`: `{...,html,chapters[]}`；
  - `beforeContent`: `{baseUrl,bookUrl,chapterUrl,url,headers}`（仅第一页前调用一次）；
    `afterContent`: `{baseUrl,bookUrl,chapterUrl,url,title,content,nextUrl}`（多页合并后调用一次）。
  每个钩子独立 JS 上下文、同步执行；异常返回 `ScrapeError::Js`；默认关闭时整个 `script` 被忽略。

### 5.2 书架与阅读进度（`bookshelf`）

- 添加来源：推荐页「加入书架」、目录页「加入书架」、书源搜索结果「加入书架」、
  本地文件导入（epub/pdf/txt）。
- 管理：按分组（默认/想读/在读/读完/自定义）筛选，按状态/星标/评分/加入时间/最近阅读排序，
  搜索标题/作者；批量移动分组、改状态、删除。
- 进度：每次翻页/换章保存章节 + 页 + 百分比 + 定位符；读完自动标 `finished`；
  记录阅读时长（开始阅读/退出时结算）。
- 与推荐闭环：书架中的书自动成为「已拥有」，不再推荐；点赞/踩反馈继续走原反馈表。

### 5.3 TTS（`dailybooks-tts`）

- 抽象 `TtsEngine` trait：`voices()`, `speak(SpeakRequest)`, `pause()`, `resume()`, `stop()`, `status()`。
- 平台实现：
  - macOS：`say`（底层 AVSpeechSynthesizer），支持 `-v <voice>`、`-r <rate>`；暂停/继续用进程信号
    `SIGSTOP/SIGCONT`；停止 `SIGTERM`。
  - Windows：PowerShell `System.Speech.Synthesis.SpeechSynthesizer`（SAPI），支持 voice/rate；
    暂停/继续/停止通过 PowerShell 管道控制或进程管理。
  - Linux：`spd-say`（speech-dispatcher），不可用时回退 `espeak-ng`。
- 播放队列：按章节顺序，播完自动下一章（可关）；状态：`idle | speaking | paused`；
  当前书、章节、进度、语速、音色。
- 安卓：`flutter_tts`（平台原生 TTS），后台播放（前台服务 + 通知可选），由 Flutter 侧管理队列，
  文本来自 Rust 书源读取或本地 EPUB/TXT 解析。

### 5.4 WebDAV 备份与本地备份（`dailybooks-net::backup`）

- **本地备份**： `.dailybooks-backup.zip`，包含：
  - `manifest.json`（format: `dailybooks-backup-v1`、version、created_at、app_version、counts）；
  - `database.json`（书架、进度、阅读记录、口味、反馈、书单、设置中的非机密项、书源、目录元数据）
    以及原始 `daily-books.db`（可选，默认包含，便于整库恢复）。
  默认目录 `<data_home>/backups/`；保留最近 7 天（按天每日一份 `dailybooks-YYYYMMDD.zip`，
  超过 7 天的自动清理；手动备份不清理）。
- **WebDAV**：`reqwest` blocking + Basic Auth；上传前 `MKCOL` 递归建目录，
  `PUT` 备份文件，`GET` 拉取，`PROPFIND` 列目录（Depth: 1）。默认远端目录 `/daily-books/`。
  支持仅上传/下载合并（按 `updated_at` 取较新记录）两种模式；密码存 `secrets` 表。
- 自动备份：桌面端每次启动/退出时检查当天备份是否存在；设置里可关。

## 6. 桌面端（阶段 D，Tauri 2）

- 窗口 1200×800，最小 960×640；WebView 加载 `desktop/index.html`。
- 6 个页面（侧边栏切换，hash 路由）：
  1. **今日书单**：今日推荐、换一批、重算、喜欢/不感兴趣、加入书架、打开 Z-Library 链接、下载按钮。
  2. **书库**：标签与格式筛选、搜索、分页、加入书架。
  3. **书架**：分组/状态/排序/搜索、批量操作、继续阅读、删除。
  4. **阅读器**：EPUB.js（epub 文件）、PDF.js（pdf 文件）、TXT 自绘分页；目录、字号/行距/主题、
     进度保存；书源在线章节阅读；TTS 朗读控制条（播放/暂停/继续/停止/语速/音色/自动下一章）。
  5. **书源**：书源列表、导入 JSON、新建/编辑/校验/启停/删除、在线搜索、加入书架、抓取章节。
  6. **设置**：Z-Library 账号与入口、LLM、邮箱、下载目录与格式、推荐参数、阅读/主题、TTS、
     WebDAV、本地备份（立即备份/列表/恢复/清理）、导出安卓数据。
- 托盘保活：关闭窗口隐藏到托盘不退出；托盘菜单「显示主窗口 / 立即备份 / 退出」；托盘提示「每日书单」。
- 桥接：所有后端操作走一个命令 `api(method, params)`（JSON-RPC 风格，见 `dailybooks-service::dispatch`），
  前端 `desktop/lib/api.js` 封装。

## 7. 安卓端（阶段 E）

- 构建：`crates/dailybooks-ffi` 编成 `cdylib`，用 `cargo-ndk` 交叉编译
  `arm64-v8a` / `armeabi-v7a` / `x86_64` 到 `mobile/android/app/src/main/jniLibs/<abi>/libdailybooks.so`；
  提供 `scripts/build_android_rust.sh` 一键脚本，CI 里执行。
- Dart 绑定：`mobile/lib/rust/native_bridge.dart`，`DynamicLibrary.open('libdailybooks.so')`，
  调 `dailybooks_ffi_call(method, params_json)` 返回 JSON 字符串；`dailybooks_ffi_free` 释放。
- 页面：
  - 设置：TTS（语速/音色/自动下一章）、WebDAV（地址/账号/密码/备份/恢复）、本地备份；
  - 书架/书源：书架列表（分组/状态/排序/批量）、书源管理（导入/启停/删除）、在线搜索与加入书架；
  - 阅读器：TXT 自绘分页（与桌面一致的排版模型）、EPUB/PDF 交系统 WebView/原生组件、
    章节阅读、TTS 工具栏（`flutter_tts`，支持后台播放）。
- 兼容：保留 v2 离线导入数据（`daily-books-bundle.json`）解析；老数据首次启动自动进 Rust SQLite。

## 8. 接口与安全

- 桌面端仅监听本机（Tauri IPC），不再暴露 HTTP 端口；旧 Python 后端保留在仓库作为历史版本（legacy）。
- 机密（Z-Library 密码、LLM Key、邮箱密码、WebDAV 密码）写入 `secrets` 表，AES-256-GCM 加密，
  密钥文件 `secret.key` 权限 600；任何 `settings.get` / 备份清单默认不含机密，备份里的数据库为加密后的密文。
- 对外 URL 打开走系统默认浏览器；书源/网络请求全部在 Rust 侧完成，WebView 不直接跨域抓网页。

## 9. 验收与测试

- `cargo test --workspace`：核心算法移植测试（对齐 Python 旧测试）、存储迁移与 CRUD、
  书源规则引擎（CSS/正则/JSON/分页/编码）、TTS 状态机（mock 后端）、备份 zip 与保留策略、
  WebDAV（本地 mock server）。
- `cargo check -p dailybooks-desktop`（Tauri 后端）通过。
- 前端：`desktop/` 静态页面在浏览器里对 mock 数据可交互（开发用 `?mock=1` 模式）；
  Tauri 构建产物可直接启动（本机 macOS 验证）。
- 安卓：Rust `.so` 在本机以 host 目标编出静态库自测；APK 构建依赖 Flutter/Android SDK，
  本机缺工具链时由 CI 验证（如实标注，不假装已构建）。

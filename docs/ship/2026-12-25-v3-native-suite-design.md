# 技术方案：Daily Books v3 多端原生版（2026-12-25）

> 对应故事：`docs/ship/2026-12-25-v3-native-suite-story.md`（检查点 1 已确认）。
> 状态：**检查点 2 已按用户「继续，多用 subagent，swarm it」进入执行**（2026-12-25）。
> 暂定：图标方案 A（可随时替换）；不推送 GitHub/CI 直到用户明确授权；
> Legado 边界与性能口径按 §20 执行。已在跑的 v3 底座属于上一轮已授权范围，继续收尾。
> 决定：P0=C、P1=C、P2=A、P3=A、P4=A；瀑布流只在推荐页，预留 `feed_layout` 开关。

## 0. 本机现实约束（先说清，避免后面假装验证过）

| 项 | 现状 | 影响 |
|---|---|---|
| Rust 工具链 | 已装（rustup，cargo 可跑） | 核心/服务/书源/TTS/备份 全部可本机编译测试 |
| 磁盘 | 剩余 ~5.4 GB | 不能装 Flutter SDK + Android SDK/NDK；Rust 构建要清产物 |
| Xcode | 只有 Command Line Tools，无完整 Xcode/iOS SDK | iOS 不能本机编译 |
| 桌面前端 | Chromium/Edge 无头可跑，Playwright 可截图 | 桌面 UI 可用真实浏览器截图验证 |
| Tauri 安装包 | 可在本机打 macOS `.dmg`（若磁盘够） | Windows/Linux 安装包只能由 CI 矩阵产出 |
| 手机端 | Flutter/Android 不能本机编译 | 安卓/iOS 的编译与真机验证只能走 GitHub Actions 或你本机装了 Flutter 后验证 |

**所以：桌面端与 Rust 全部本机验证；安卓/iOS 的“编译通过、出安装包”如需证据，要在
实现阶段把分支推到 GitHub 跑 CI（需要你届时授权推送；不推则如实标注“未编译”）。**

## 1. 总架构

```
┌──────────────────────────── 桌面（Tauri 2，三端） ────────────────────────────┐
│ desktop/ 静态前端（无打包器，ES Modules）                                     │
│   三栏：推荐图书(瀑布流) · 书架(iBooks) · 后台设置(含全部二级功能)            │
│   EPUB.js（原书 CSS/字体/图片保真） · PDF.js · TXT 自绘分页 · TTS 控制条      │
│  src-tauri：原生菜单/托盘/文件对话框/窗口材质/单实例/自动备份线程             │
└───────────────────────────────┬──────────────────────────────────────────────┘
                                │ Tauri IPC: api(method, params)
┌───────────────────────────────▼──────────────────────────────────────────────┐
│ crates/dailybooks-service  AppService + dispatch（桌面/安卓共用唯一门面）     │
│  handlers_core / handlers_sources / handlers_net / handlers_backup / covers   │
│  v2 迁移 Module：migration.rs                                                 │
└──┬──────────────┬──────────────┬──────────────┬──────────────┬───────────────┘
   │              │              │              │              │
 core          store          net          scraper         tts
 算法/模型      SQLite+加密     Z-Lib/LLM/   原生规则引擎    say/SAPI/
 口味/标签      书架/进度/     邮箱/豆瓣/    + Legado 兼容   spd-say/
 推荐/EPUB解析  书源/备份       WebDAV/备份   (CSS/XPath/    flutter_tts
 └──────────────┴──────────────┴──────────────┴──────────────┴───────────────┘
                                │ C ABI: dailybooks_ffi_call / free / init
┌───────────────────────────────▼──────────────────────────────────────────────┐
│ mobile/ Flutter（安卓 + iOS 同一工程）                                        │
│   三栏底部导航：推荐(瀑布流) · 书架(iBooks) · 设置(二级功能分层)              │
│   Material 3（安卓）/ Cupertino（iOS）自适应 · flutter_tts · WebView EPUB.js  │
│   pdfrx 渲染 PDF 首页封面 · 文件选择/分享/TTS 后台播放                         │
└──────────────────────────────────────────────────────────────────────────────┘
```

原则：
- **一套业务逻辑只写一次**（Rust service），两端 UI 只做展示和平台原生交互。
- 新能力优先放进现有 crate 的小模块，不新造框架（满足 CLAUDE.md 第 19 条）。
- 离线优先：所有页面先渲染本地数据/设计封面，网络失败只影响网络功能。

## 2. 数据结构与迁移

### 2.1 新增表（`crates/dailybooks-core/src/schema.rs`，`SCHEMA_VERSION = "3.1"`）

```sql
-- 删除墓碑：同步时让“删除”也能跨端传播（AC-B2）
CREATE TABLE IF NOT EXISTS bookshelf_tombstones (
    book_key   TEXT PRIMARY KEY,
    deleted_at REAL NOT NULL
);

-- 书源级 KV：Legado 的 java.put/get、cookie 持久化（AC-A4）
CREATE TABLE IF NOT EXISTS source_kv (
    source_id TEXT NOT NULL,
    key       TEXT NOT NULL,
    value     TEXT NOT NULL DEFAULT '',
    updated_at REAL NOT NULL DEFAULT 0,
    PRIMARY KEY (source_id, key)
);

-- 同步状态（上次上传/下载/错误，界面展示用）
CREATE TABLE IF NOT EXISTS sync_state (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
```

增量列（`ensure_column`，旧库不清）：
- `bookshelf.meta_json TEXT NOT NULL DEFAULT '{}'`：EPUB 元数据扩展（语言/出版社/简介/标识符/章节数）。
- `bookshelf.cover_src TEXT NOT NULL DEFAULT ''`：封面来源 `epub | pdf | remote | design | user`，便于重算与排查。
- `book_sources.format TEXT NOT NULL DEFAULT 'native'`：`native | legado`，导入时判定后落库，不必每次猜。
- `book_sources.warnings TEXT NOT NULL DEFAULT ''`：Legado 导入时的不支持项/告警（JSON 数组，界面展示）。

升级是幂等的：`schema::init` 每次启动执行 `CREATE TABLE IF NOT EXISTS` + `ensure_column`，
不删旧数据、不重灌。

### 2.2 新增设置项（`config.rs` 默认值 + 白名单 `SAFE_SETTING_KEYS`）

| 键 | 默认 | 说明 |
|---|---|---|
| `feed_layout` | `"waterfall"` | 推荐页布局：`waterfall` 瀑布流 / `cards` 经典对称卡片（预留开关） |
| `feed_page_size` | `12` | 每次下拉加载条数（6–30） |
| `shelf_view` | `"ibooks"` | 书架样式：`ibooks` 仿真书架 / `list` 列表 |
| `recommend_feed_enabled` | `true` | 推荐页使用信息流（关掉等同经典书单，与 `feed_layout` 二选一保留） |
| `tts_background` | `true` | 手机端后台/锁屏继续播放 |
| `webdav_sync_on_start` | `false` | 启动时自动同步（AC-B2 三种方式） |
| `webdav_sync_on_close` | `false` | 关闭窗口时自动上传 |

`webdav_sync_mode` 保留 `upload`（只上传）/ `sync`（下载→合并→上传）；`webdav_auto_sync` 保留为总开关。
所有新键都进白名单并允许 `settings.update` 校验；备份里有 `webdav_url/username/dir`，没有密码。

### 2.3 模型（`crates/dailybooks-core/src/model.rs`）

```rust
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FeedCard {
    #[serde(flatten)]
    pub book: Book,          // 已有字段（含 cover / why / tags / score 等）
    pub card_aspect: String, // "2:3" | "3:4" | "4:5" 错落用
    pub feed_phase: String,  // "today" | "reshuffle" | "catalog" | "downloads"
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct EpubMeta {
    pub title: String,
    pub author: String,       // 多人以 " / " 连接；缺失为空（不得用文件名硬顶）
    pub language: String,
    pub publisher: String,
    pub description: String,
    pub identifier: String,
    pub cover: Option<CoverImage>, // {mime, bytes, source: "opf-meta"|"opf3-property"|"guide"|"first-image"}
    pub toc_count: usize,
}
```

`Book.cover` 语义统一为“可直接显示”的字符串：
- `https://…` 远程图（加载失败前端回退设计封面）；
- `data:image/svg+xml;base64,…` 设计封面（由 Rust 生成，< 4 KB，直接内嵌）；
- `file:<hash>.<ext>` 本地缓存图（真实封面，走 `covers.get` 读 bytes）；
- 空字符串只在服务层内部出现，**任何对外返回前必须补齐**（见 §4）。

### 2.4 备份包格式 v2（兼容读 v1）

`dailybooks-backup-v2` zip：
```
manifest.json        format/version/app_version/created_at/counts/包含的 covers 列表
data.json            书架(含 meta_json/cover_src/tombstones) 进度 阅读时长 口味 反馈 书单
                     书源(rule_json/format/warnings) 目录 快照 设置(安全白名单，不含机密)
daily-books.db       可选（backup_include_db）
covers/<hash>.<ext>  封面缓存文件（AC-B1：另一台设备恢复后书架也有封皮）
```
- 导出：`bundle::build_bundle` 升级到 v2，新增 `tombstones`、`covers` 清单与文件、全部 `SAFE_SETTING_KEYS`
  （排除 `download_dir` 这类本机路径与所有 secrets）。
- 导入：`bundle::import_bundle` 同时认 v1/v2；合并语义（见 §10）。
- 兼容 v2 安卓的 `daily-books-bundle.json`：由迁移器转换后走同一导入入口。

## 3. 接口改动（service 方法，沿用 `api(method, params)`）

已有接口见 `docs/API_V3.md`；实现 `dailybooks-service` 时一次性落齐。本轮新增/调整：

| 方法 | 入参 | 返回 | AC |
|---|---|---|---|
| `covers.get` | `{path}`（`file:` 后的相对路径） | `{mime, base64}` | A2 |
| `covers.set` | `{book_id, base64, mime, source?}` | `{cover}` | A2 |
| `covers.design` | `{title, author?, category?}` | `{svg, data_uri}` | A1/A2 |
| `feed.start` | `{count?}` | `{session_id, items:[FeedCard], has_more, phase}` | A1 |
| `feed.next` | `{session_id, count?}` | 同上 | A1 |
| `feed.reset` | `{}` | 清空本次会话（换一批时用） | A1 |
| `taste.profile` | `{}` | `{dimensions:[{dimension, tags:[{tag, mean, bias, observed, weight}]}], summary}` | B4 |
| `sync.status` | `{}` | `{last_upload_at, last_download_at, last_error, mode, auto}` | B2 |
| `sync.now` | `{mode?:"upload"\|"merge"}` | `{uploaded?, merged?, counts?, error?}` | B2 |
| `migration.status` | `{}` | `{from: "v2"\|"v2-bundle"\|"none", at, counts, secrets_need_reentry, backup_path}` | B5 |
| `sources.import`（调整） | `{json}` | `{results:[{id, name, format, ok, errors[], warnings[]}]}` | A4 |
| `sources.validate`（调整） | `{json}` | `{format, errors[], warnings[]}` | A4 |
| `sources.search/book_info/toc/content`（调整） | 同前，`source_id` 自动按 `format` 分发 | 同前 | A4 |
| `bookshelf.import_local`（调整） | `{path, title?, author?}` | 条目带 `meta`、`cover`、`cover_src` | A2/A5 |
| `bookshelf.list`（调整） | 同前 | 每条 `cover` 已补齐（真实或设计封面），分页 `limit/offset` | A2 |
| `bookshelf.remove`（调整） | 同前 | 同时写墓碑 | B2 |
| `webdav.get`（调整） | 返回不含密码，只含 `has_password` | B2 |

`feed.start/next` 的会话状态放 `AppService` 内存（`Mutex<HashMap<String, FeedSession>>`）：
- 这是**可丢的临时游标**，重启/未知 session 时服务端自动新开会话并返回新 `session_id`，不存业务数据
  （不是“先存内存里”那种会丢用户数据的情况；用户数据仍全在 SQLite）。
- 同一会话内按 `core_key` 去重；阶段轮换见 §6.3。

## 4. 封面管线（AC-A2，用户点名的重点）

### 4.1 提取（`crates/dailybooks-core/src/epub.rs`，新增模块，依赖 `zip` + `quick-xml`）

```rust
pub fn read_epub_meta(bytes: &[u8]) -> Result<EpubMeta, String>;
pub fn read_epub_meta_path(path: &Path) -> Result<EpubMeta, String>;
```

步骤（严格按优先级，任一步找到即停并记录来源）：
1. `META-INF/container.xml` → `<rootfile full-path>` → 读 OPF（支持 OPF 在子目录，href 相对 OPF 所在目录解析，
   `%xx` 解码失败再按原样试一次，兼容样本里带 `:`、`*` 的怪文件名）。
2. 元数据：`dc:title`、全部 `dc:creator`（按出现顺序连接）、`dc:language`、`dc:publisher`、
   `dc:description`（去 HTML 标签、压空白）、`dc:identifier`（优先 `unique-identifier` 指向的 id）。
3. 封面候选：
   - a. EPUB2 `<meta name="cover" content="ID">` → manifest 中 `id=ID` 的 href（样本《我真是大明星》命中 `mid1705`）；
   - b. EPUB3 manifest item `properties` 含 `cover-image`；
   - c. `<guide><reference type="cover" href="…">`：href 若是图片直接用；若是 xhtml/html，读出其中第一张 `<img src>`；
   - d. manifest 中 `id` 含 `cover`（不区分大小写）的图片项；
   - e. manifest 中第一张图片（按 spine 外图片清单顺序；有 `cover` 字样优先）。
4. 图片读取：zip 内按 href 解码路径找条目；限制单图 ≤ 8 MB、只认 `image/jpeg|png|webp|gif`；
   mime 取 manifest `media-type`，缺失则按扩展名推断。
5. 目录数：解析 `toc.ncx`/`nav.xhtml` 的 `navPoint|a` 计数（粗略，仅展示用；读不到为 0，不猜）。
6. 失败类型分开：不是 zip / 无 container / 无 OPF → `Err`（导入报“EPUB 结构损坏”）；metadata 缺字段 → 空串；
   无封面 → `Ok(cover=None)`，由服务层用设计封面兜底。

**PDF**：Rust 侧不做（不引 PDFium 重依赖）。
- 桌面：书架/导入后，前端用 PDF.js 把第 1 页渲染到 canvas → `covers.set` 存缓存（`cover_src=pdf`）；
  失败或未渲染前给设计封面（带 PDF 角标）。
- 安卓/iOS：用 `pdfrx`（MIT）`PdfDocument.openFile` 渲染第 1 页 PNG → 写缓存文件 → 同 `cover_src=pdf`；
  插件不可用/渲染失败 → 设计封面。
- **TXT**：设计封面（`cover_src=design`）。
- **在线/推荐书**：书源/接口给的封面 URL 直接用（`https://`）；加入书架时 `covers.cache_remote`
  下载一次存缓存（限制 10 MB、10 秒超时、校验图片魔数，失败不影响入库）；无 URL 或失败 → 设计封面。

### 4.2 设计封面（`crates/dailybooks-service/src/covers.rs`）

- 纯函数 `design_cover_svg(title, author, category) -> String`：600×900 SVG，按 `family_of(category)`
  选 10 套配色（每个家族一套主/副色），按标题哈希选纹样（圆弧/格子/波浪/书页条 4 种），
  书名自动折行（按字符宽度估算，最多 3 行，超出省略），作者小字，底部小标；`xml_escape` 防注入；
  无 `category` 时归“其他”色系。同一本书在任何端生成结果一致（哈希只用标题+作者，不随机）。
- 缓存：`<data_home>/covers/`；真实封面 `covers/<sha1>.<jpg|png|webp|gif>`，
  设计封面默认直接 `data:` 内嵌（< 4 KB，不入库文件）；需要落盘时（PDF 生成）用 `covers.set`。
- **补齐顺序**（对外返回前统一走 `ensure_cover(entry)`）：本地 EPUB 有 `file_path` 且封面空 → 现提一次并缓存；
  否则 `cover_src=design` 生成 data URI。**禁止返回空 cover**，由单测保证。

### 4.3 验收样本实测依据（已做，来源记录）

上传文件 `/Users/Apple/.paseo/uploads/upload_1827ab43-…/我真是大明星.epub`：
14,890,695 字节，1739 个 zip 条目，`OEBPS/content.opf`（EPUB 2.0），`dc:title=我真是大明星`，
`dc:creator` 为空，`dc:language=zh-CN`，`<meta name="cover" content="mid1705"/>` → 封面 301,341 字节
→ 已在 Edge + epub.js 里打开：标题、封面、11 条目录、封面页均正常，无报错。
该文件是用户个人文件，**不进仓库**；实现阶段用它做人工验收，自动化测试改用自造 EPUB fixture。

## 5. EPUB 保真阅读器（AC-A5）

- 引擎统一为 **epub.js**（已 vendor 到 `desktop/vendor/` 与 `mobile/assets/reader/`，本地离线）。
- 打开参数：`flow: "paginated"`、`spread: "none"`（单栏，中文小说默认）、`allowScriptedContent: false`
  （禁书内脚本，安全）；书内 CSS、`@font-face`、图片、颜色**原样加载**，不做全局样式覆盖。
- 用户调节：
  - 主题 `原书`（默认，不覆盖任何颜色）| 浅色 | 米黄 | 深色：仅通过 `rendition.themes.override`
    设置 `body` 背景/文字色（不改图片、不改带 class 的彩色元素：只对 `body` 与 `p` 默认继承）；
    字号/行距只在用户改动时覆盖 `body` 的 `font-size`/`line-height`（`!important` 仅作用于 body），
    `img { max-width: 100%; height: auto }` 以不破版，但不动原书字体族（`reader_font_family` 为空=原书字体）。
  - 设置项沿用 `reader_theme/reader_font_size/reader_line_height/reader_font_family/reader_page_mode`。
- 目录/进度：epub.js `book.loaded.navigation` 取目录；进度用 CFI 存 `reading_progress.locator`；
  阅读时长走 `session.start/end`。
- TTS：取当前章节文档 `contents.document.body.innerText`（清洗多余空白）作为朗读文本，
  跨章由阅读器在章节结束时调用 `tts.play` 下一章；TXT 取当前章文本；PDF 用 `page.getTextContent()`；
  在线书源走 `sources.content` 缓存。
- 安卓/iOS：`WebView` 加载 `reader.html` + 本地 epub.js；epub 文件写应用缓存目录，页面用
  `file://` + `<base>` 加载（Android `allowFileAccessFromFileURLs=true`；iOS `loadFileURL` 配
  `allowingReadAccessTo` 目录）；若 WebView 拦截本地 XHR，回退为分块 JS 注入（每块 256 KB base64）。
  CI 里加一个 WebView 冒烟用例（无法本机跑，如实标注）。
- 新增自动化测试：
  - Rust：构造测试 EPUB（含 1 张图 + 1 个字体 + 1 条 `@font-face`/颜色 CSS + 2 章 + 封面）→ `read_epub_meta` 断言；
    损坏 zip / 无 OPF / 无封面 → 断言对应结果；
  - 桌面前端：Playwright 打开该测试 EPUB → 断言 `<img>` 已解码（naturalWidth>0）、
    `document.fonts` 含内嵌字体、`h1` 颜色等于书内 CSS 值、翻页后 CFI 进度变化；再对用户样本人工截图（不上传仓库）。

## 6. 三栏主界面 + 推荐瀑布流（AC-A1）

### 6.1 信息架构（桌面与手机一致）

| 一级栏 | 内容 | 二级功能去向 |
|---|---|---|
| 推荐图书（默认） | 无限下拉瀑布流 / 经典卡片（`feed_layout`） | 换一批、口味反馈 |
| 书架 | iBooks 仿真书架 / 列表（`shelf_view`），分组/状态/搜索/排序/批量 | 阅读器（全屏） |
| 后台设置 | 分组表单 | 账号与服务（Z-Library/LLM/邮箱）、书库目录、书源管理、下载与格式、阅读与听书、备份与同步（含 WebDAV）、口味画像、导入导出、关于与迁移报告 |

- **桌面**：左侧栏只留 3 个一级项（图标 + 文字），`#/recommend` 默认；`#/shelf`；`#/settings`
  （内部二级导航，复用现有 catalog/sources 页模块作为子视图，不重写）。旧 hash 路由做重定向：
  `#/books→#/recommend`、`#/bookshelf→#/shelf`、`#/catalog→#/settings?tab=catalog`、
  `#/sources→#/settings?tab=sources`。阅读器为覆盖层（保留返回位置），不占一级导航。
  三个主视图首次创建后常驻 DOM（`hidden` 切换），切换不重建、不丢滚动位置，目标 ≤ 100 ms。
- **手机**：底部导航 3 项（Material 3 `NavigationBar` / iOS `CupertinoTabBar`），`IndexedStack` 保状态；
  设置页为分组列表，点进二级子页；阅读器 `Navigator.push` 全屏。

### 6.2 瀑布流（仅推荐页；`feed_layout` 预留开关）

- **桌面实现**：vendor 开源 **masonry-layout v4.2.2（MIT，~7 KB）** 到 `desktop/vendor/masonry.pkgd.min.js`
  （保留版权头，不引 CDN）。`desktop/lib/masonry.js` 封装：`itemSelector: '.feed-card'`、
  `columnWidth: '.feed-sizer'`、`percentPosition: true`。卡片先按 `card_aspect` 预留封面比例
  （2:3 / 3:4 / 4:5 错落），图片 `load` 后 `layout()`；`append` 后 `appended(items)`；
  窗口 resize 防抖重排。`prefers-reduced-motion` 时关过渡。
- **手机实现**：`flutter_staggered_grid_view`（MIT，纯 Dart）的 `SliverMasonryGrid.count(crossAxisCount: 2)`；
  iOS 用 `CupertinoSliverRefreshControl`、安卓用 `RefreshIndicator` 下拉刷新。
- **卡片**：封面（真实或设计封面，`Image.network`/`<img>` 失败 `onerror` 立刻换设计封面）；
  分类小标签；书名；作者；评分（有则显示，无则不显示，不编造）；一句 `why`；底部操作
  「喜欢 / 不感兴趣 / 加入书架」。操作就地变状态（不重排卡片，滚动位置不动），失败 toast + 回滚。
  文字卡片（无封面时仍显示设计封面，不出现纯空白块）。
- **无限滚动**：每批 `feed_page_size`（默认 12）；桌面 `IntersectionObserver` 距底 600px 触发，
  手机 `ScrollController` 距底 500px 触发；加载中显示 2 张骨架卡；失败显示「加载失败 · 重试」。
  到底时显示「已经到底了」+「换一批」按钮（调 `books.refresh` → `feed.reset` → `feed.start`）。
- **开关**：`feed_layout = "waterfall" | "cards"`。`cards` 时用原来的对称 2 列卡片（同一份数据与操作），
  只影响推荐页布局；设置里「推荐页布局」可切，推荐页右上角也放一个小切换（记住用户选择）。

### 6.3 数据来源轮换（`dailybooks-service/src/feed.rs`）

一次会话阶段（每阶段取完自动进下一阶段，同一 `core_key` 不重复）：
1. `today`：今日书单（`today_booklist`，没有则 `generate` 一次，可联网失败则本地/目录）；
2. `reshuffle`：同日换一批池（最多 3 轮 `reshuffle`，跳过已出过的 key）；
3. `catalog`：书库目录按当前口味标签/分类抽样（SQL `ORDER BY RANDOM()` 分页取 12，带标签、设计封面）转 `Book`；
4. `downloads`：历史书单/已缓存下载记录（`booklists`、`downloads` 表）中未出现过的书；
5. 全部取完 → `has_more=false, exhausted=true`。
- 每张卡 `cover` 由 §4.2 `ensure_cover` 保证非空；`card_aspect` 由 `hash(core_key) % 3` 决定；
  `why` 可空，空则用 `meta_line`（不编造推荐语）；不调用 LLM（避免下拉卡顿），LLM 推荐语只在书单生成后异步补。
- 阶段内网络错误不阻塞：直接跳过该阶段进入下一阶段并在结果里带 `warnings`。
- 会话超 30 分钟或超过 2000 条自动回收；`feed.reset` 清掉。

## 7. iBooks 仿真书架（AC-A2）

- **桌面**（`desktop/pages/shelf.js` 重写展示层，数据接口沿用 `bookshelf.*`）：
  - 每排书 4–6 本（随宽度），排底一条木质隔板：CSS 渐变 + 内阴影 + 轻微纹理（内联 SVG data URI，无外网），
    书本封面 2:3，`perspective + rotateY(-6deg)`、左侧书脊高光、底部投影；hover 上浮 4px 并加深阴影；
    点击封面以缩放过渡打开阅读器；底部细进度条 + 在读圆角标；长按/右键出菜单（继续阅读、详情、改状态、移除）。
  - 顶部：分组 chips、状态筛选、排序（最近阅读/加入时间/书名/评分）、搜索框、批量模式、
    视图切换（iBooks / 列表，写 `shelf_view`）。
  - 进入时书本按序轻微上浮淡入（`prefers-reduced-motion` 关闭）。空书架显示 3 个引导按钮
    （导入本地文件 / 去推荐页 / 去书源搜索）。
- **手机**（`bookshelf_screen.dart` 重写）：
  - 每排 3 本 + `CustomPainter` 画隔板；`Hero` 封面过渡到阅读器；iOS `CupertinoSliverNavigationBar` +
    `CupertinoContextMenu`，安卓 `SliverAppBar` + 长按菜单；`HapticFeedback.selectionClick` 触感；
    `RefreshIndicator` 刷新；列表视图同样保留。
  - 封面：`file:` 走 `covers.get`（内存 LRU + 磁盘缓存），`https:` 走 `Image.network`（失败换设计封面），
    `data:` 直接 `Image.memory`；列表分页加载，滚动不重复解码。
- 封面补齐时机：`bookshelf.add`、`import_local`、`bookshelf.list` 首次遇到空 cover、迁移旧数据时。

## 8. 与开源阅读 Legado 融合（AC-A4，P1=C 含 JS）

### 8.1 模块与判定

- 新增 `crates/dailybooks-scraper/src/legado/`（`mod.rs` 入口、`rules.rs` 规则解析执行、`js.rs` boa 桥、
  `source.rs` 校验与字段映射），原生 JSON 格式（DESIGN §5.1）继续保留。
- `detect_format(json)`：含 `bookSourceUrl` 或 `ruleSearch` → `legado`；否则 `native`；两者都不是 → 报错。
- `BookSource` 入库保存原始 JSON（`rule_json`），`format` 列记录；`sources.import` 支持单个对象或数组；
  原生与 Legado 可混在一个数组里（逐条判定）。

### 8.2 字段映射（Legado 3.0 书源）

| Legado 字段 | 本系统 |
|---|---|
| `bookSourceUrl` / `bookSourceName` / `bookSourceGroup` / `enabled` | id（URL 归一作 id，若提供别的 `id` 用 `id`）、name、group_name、enabled |
| `header` / `charset` / `cookie` | 请求头、字符集（缺省 auto 探测）、书源级 cookie（`source_kv`） |
| `bookSourceType` | 非 0（音频/图片）→ 导入警告「仅支持文本书源」并禁用该源 |
| `searchUrl` | 搜索 URL：字符串或 `{url, method, body, charset, headers}`；支持 `{{key}}`、`{{page}}`（从 1 开始）、`{{(page-1)*20}}` 等 JS 模板、末尾 `,{json}` 选项 |
| `ruleSearch.bookList/name/author/kind/wordCount/lastChapter/intro/coverUrl/bookUrl` | 搜索结果字段 |
| `ruleBookInfo.init/name/author/kind/wordCount/lastChapter/intro/coverUrl/tocUrl` | 详情（`init` 先抓详情页；没有则沿用搜索结果） |
| `ruleToc.chapterList/chapterName/chapterUrl/formatJs/isVolume/updateTime/nextTocUrl` | 目录（`isVolume` 的卷标题并入章节名或跳过：作为不可点分组项追加到名称前） |
| `ruleContent.content/title/nextContentUrl/webJs/sourceRegex/replaceRegex` | 正文：`sourceRegex` 先在原始响应里抽文本再按 `content` 规则；`replaceRegex` 是 `##` 语法；`webJs`/`nextContentUrl` 支持；多页合并上限 20 页 |
| `customOrder`、`weight`、`lastUpdateTime`、`respondTime`、`bookSourceComment` | 落库/展示（`customOrder` 排序，其它仅保存） |
| `loginUrl`/`loginUi`/`webView`/`exploreUrl`/`ruleExplore`/`ruleReview`/`payAction`/`imageStyle`/`downloadUrls`/`jsLib` | **不支持**：导入时写入 `warnings` 中文逐条说明（例如「该源需要登录或 WebView，暂不支持，已导入但可能无法搜索」），不静默丢弃；`jsLib` 作为可选 JS 库加载（能支持就支持，见 8.3） |

### 8.3 规则语法兼容目标（`legado/rules.rs`）

一条 Legado 规则按以下顺序处理（与 Legado 行为对齐）：
1. **`||` 备选**：顶层按 `||` 拆（引号/括号内不拆），逐个求值取第一个非空结果（列表规则取非空数组）。
2. **`&&` 合并**：对文本规则，各部分结果拼接。
3. **`{{JS}}` 插值**：规则或 URL 中含 `{{…}}` 时用 JS 引擎求值并替换为字符串（如 `{{page}}` 直译、`{{(page-1)*20}}`）。
4. **运行段**：按 `@` 分段（支持前缀）：
   - `@css:` / 裸选择器（`@css:.list@css:li@text` 链式；`class.x@tag.a@href` 旧写法转 CSS；`@text/@textNodes/@ownText/@html/@outerHtml/@href/@src/@data-*` 属性；`@abs:` 取绝对地址）。
   - `@xpath:`（`sxd-document` + `sxd-xpath`，支持 `text()`、`@attr`、`//`、`[contains(...)]` 等常用 XPath 1.0；结果节点序列化/取文本）。
   - `@json:`（`serde_json_path`，`$..x`、`$.a[0]`、切片、过滤 `[?(@.a=='b')]`；JSON 响应且规则无前缀时默认按 JSONPath 试一次，再退 CSS——与 Legado 的 `json` 默认行为对齐）。
   - `@js:` / 以 `<js>…</js>` 包裹：交 JS 引擎；脚本的最后表达式值作为结果；`result` 预置为上一段结果、`src` 为原始响应；
     JS 可返回字符串 / 数组 / 对象，后续段继续处理。
   - `##正则##替换` / `##正则`：对字符串做替换（`$1` 回填；第二个 `##` 缺省为空串）；可出现在任意段后。
   - `@regex:`：用正则从输入里取第一个匹配组/匹配串。
5. **列表规则**：`bookList`/`chapterList` 若结果是字符串，逐项当元素处理；CSS 结果为空时按“取子元素”；
   JSON 数组逐项作为上下文；`isVolume` 标记卷。
6. **变量**：`{{baseUrl}}` `{{key}}` `{{page}}` `{{searchKey}}` `{{bookUrl}}` `{{chapterUrl}}` `{{title}}` 等；
   相对 URL 一律按 `baseUrl` 解析为绝对地址（`url::Url::join`），无效则原样返回。

### 8.4 JS 引擎（boa 0.20，默认启用）

- 依赖 `boa_engine` 进 `dailybooks-scraper` 的**默认 feature `js`**（`default = ["js"]`）；`--no-default-features`
  仍可编出不含 JS 的精简版（P1=C 默认带 JS）。
- 每次规则求值创建干净 `Context`（不复用、线程内同步），注入：
  - `result`、`src`、`baseUrl`、`bookSource`（原始 JSON 对象）、`book`（当前书对象）、`chapter`、`title`、`key`、`page`、
    `cookie`（当前源 cookie 串）、`java`（桥对象，见下）、`source`（同 bookSource，兼容）。
  - **`java` 桥**（boa native function 回调用 Rust 实现）：
    - `java.ajax(url, headers?)`：同步 GET（带源 headers/cookie、自动编码探测、最多 3 次重定向限制、15s 超时），返回字符串；结果按源+URL 在本次求值内缓存。
    - `java.ajaxAll(list)`：顺序 `ajax` 返回数组。
    - `java.connect(url)`：返回对象 `{url(), body(), string(), bytes(), charset(), header(name)}`（简化版；够常见源用）。
    - `java.getString(rule)` / `java.getElements(rule)`：在当前 `src` 上执行规则，返回字符串 / 元素外部 HTML 数组。
    - `java.base64Decode/Encode`、`java.md5Encode`、`java.md5Encode16`、`java.hexDecode`、`java.hexEncode`、
      `java.urlEncode`、`java.urlDecode`、`java.log(...)`、`java.timeFormat(ms)`、`java.put(k,v)`/`java.get(k)`（`source_kv` 持久化）。
    - 未实现的 `java.xxx`：访问返回 `undefined`，调用时抛错 `JS_ERROR: java.xxx 未支持` → 作为该源的抓取错误中文提示，
      **不静默返回空**。
  - `jsLib` 字段：若存在，在每次执行规则脚本前先执行 `jsLib`（只执行一次，顶层函数可被后续规则调用；语法错 → 源告警）。
- 安全与限制：每段 JS 执行 instruction/时间上限（boa `Context::runtime_limits` 或步数计数 + 墙钟 8 秒），
  超时返回 `ScrapeError::Js("脚本执行超时")`；JS 无文件/系统/网络直连能力（只能通过 `java.ajax`），
  不会执行书源里的反射类调用（无 `Packages.java.lang...`，遇到即报未支持）。
- 同步 HTTP 在 JS 里执行：`java.ajax` 用现有 `Fetcher` trait（可注入 fixture fetcher，测试不联网）。

### 8.5 导入校验与全链路

- `validate_legado` 产出：`{format:"legado", name, group, errors:[硬错误：JSON 结构/缺 searchUrl 或 ruleSearch/非法规则语法], warnings:[不支持字段、可能失效的提示]}`。
- 硬错误 → 不保存该条；有 warnings → 保存但界面标黄，仍可尝试搜索。
- 全链路：`sources.search` → `book_info`（有 `init` 才抓详情）→ `toc` → `content`（多页合并 + 净化 + 缓存）→
  `bookshelf.add`（source_id/source_url/format=online）→ 订阅/阅读 → TTS。搜索结果、目录、正文统一返回现有
  `SearchResult/BookInfo/Chapter/ContentResult` 结构，前端与书架无需区分原生/Legado。
- 阅读器交互对齐 Legado 习惯：点击中间区域呼出菜单、左/右点击（或方向键）翻页、目录长按/选中高亮当前章、
  底部进度条拖动、章节预取缓存（当前章 ±2 预取，失败不影响阅读）。桌面用鼠标+键盘，手机用点按/滑动手势。
- 测试 fixture（不联网）：5 个示例 Legado 源（CSS 列表、XPath 目录、JSONPath 搜索、`@js:` 拼接、`{{JS}}` + POST GBK），
  各自配 HTML/JSON 响应样本；断言搜索/详情/目录/正文输出；另测：`java.ajax` 走注入 fetcher、JS 超时、`||`/`##`/`&&`/
  `<js>`、未知 `java` API 报错、不支持字段 warnings、混合数组导入。

## 9. 平台原生能力矩阵（AC-A3）

| 能力 | macOS | Windows | Linux | Android | iOS |
|---|---|---|---|---|---|
| 窗口/外观 | Tauri + `window-vibrancy`（侧栏材质）、`titleBarStyle: Overlay` 交通灯、跟随系统深浅色 | `window-vibrancy` Mica/Acrylic（Win11；Win10 回退纯色） | GTK 原生标题栏（系统主题）、窗口圆角随桌面 | Material 3 动态主题（品牌青种子色，系统深色模式）、edge-to-edge | Cupertino 外观、系统深浅色、大标题导航 |
| 原生菜单/托盘 | 原生菜单栏（应用/文件/编辑/窗口/帮助）+ 托盘（显示/备份/退出） | 托盘 + 原生右键菜单；隐藏到托盘保活 | 托盘（ayatana appindicator）+ 原生菜单 | 无托盘（系统限制）；通知 | 无托盘；系统分享 |
| 文件对话框 | `tauri-plugin-dialog` 打开/保存 | 同左 | 同左（GTK） | `file_picker`（SAF） | `file_picker`（UIDocumentPicker） |
| 打开外链/目录 | `tauri-plugin-opener`（浏览器 / Finder 显示） | 默认浏览器 / 资源管理器 | xdg-open | 系统浏览器（`url_launcher`） | 系统浏览器 |
| TTS | `say`（AVSpeech） | SAPI（PowerShell） | speech-dispatcher / espeak-ng | `flutter_tts` + 前台服务通知（`audio_service` 包装） | `flutter_tts`（AVSpeech，AVAudioSession `.playback` + `UIBackgroundModes: audio`） |
| 动效/反馈 | CSS 过渡 + 系统弹簧曲线；`prefers-reduced-motion` | Fluent 风格圆角/焦点环；Mica 过渡 | Adwaita 风格 | `MaterialPageRoute`/`Hero`/下拉刷新/触感 `HapticFeedback` | `CupertinoPageRoute`/`CupertinoContextMenu`/弹性滚动/触感 |
| 图标 | `.icns` + 托盘模板图标 | `.ico` + 托盘 `.ico` | PNG 各尺寸 | 自适应图标（前景/背景/monochrome）+ 通知小图标 | AppIcon 全尺寸 + 启动屏 |
| 单实例/后台 | `tauri-plugin-single-instance`；关窗隐藏托盘 | 同左 | 同左 | 前台服务通知 | 后台音频模式 |

- 前端通过 `app.info` 返回 `platform`，写 `<html data-platform="macos">`，用少量 CSS 变量区分圆角/字体/阴影，
  **不**为三桌面各做一套 UI；移动端用 Flutter 原生组件而非 WebView。
- 依赖清单（均为 MIT/Apache 许可，离线打包）：
  - Rust：`window-vibrancy`、`tauri-plugin-dialog`、`tauri-plugin-opener`、`tauri-plugin-single-instance`（可选 `tauri-plugin-notification`）。
  - Flutter：`file_picker`、`share_plus`、`url_launcher`、`pdfrx`、`flutter_staggered_grid_view`、`audio_service`（后台 TTS 通知）。
    每个新增依赖都要在 CI 里真编译；本机无法编译的，交付时如实写「待 CI 验证」。

## 10. 图标重绘（AC-A6，P3=A）

- 原创三方案（元素级融合「翻页书本/书页」+「字母 Z」+「每日书单」气质，不描摹任何第三方商标）：
  - 方案 1「书页 Z」：圆角方形暖色渐变底，两片翻起的青色书页构成斜向 Z 的负形，右下小书签；
  - 方案 2「翻书 Z 徽章」：深青圆底，白色打开的书，中央蓝色 Z 由书脊与翻页折线组成；
  - 方案 3「层叠书页 Z」：三层错落书页（青→青绿→蓝），顶层书页切出 Z 形镂空，底部暖橙描边。
- 先用脚本生成 1024/512/128/32/16 预览图（`docs/icon-candidates/`）在检查点 2 请你选一个；
  选定后由同一脚本导出：
  - macOS `icon.icns`（16–1024）、托盘模板 PNG（黑/白单色）；
  - Windows `icon.ico`（16–256）+ 托盘 ico；
  - Linux `32x32/128x128/256x256/512x512` PNG；
  - Android `mipmap-*` 前景（带安全区）/背景/单色 + `ic_launcher.xml` 自适应配置 + 通知小图标；
  - iOS `AppIcon.appiconset` 全套 PNG（含 1024）。
- 生成脚本 `scripts/gen_icons.py`（PIL，无网络依赖）；图标源 SVG 入 `assets/icon/`。
- 小尺寸校验：16/32 px 下仍能看出书本轮廓与 Z（脚本输出对比图人工确认）。

## 11. 原生安装包与 CI（AC-A7，P4=A）

- **Tauri 打包配置**（`src-tauri/tauri.conf.json` → `bundle`）：
  - macOS：`targets: ["dmg", "app"]`，`macOS.minimumSystemVersion: "11.0"`；未签名（ad-hoc），交付附
    `docs/INSTALL.md`：首次打开右键→打开，或 `xattr -dr com.apple.quarantine /Applications/DailyBooks.app`。
  - Windows：`targets: ["nsis", "msi"]`；NSIS 安装向导（当前用户安装、开始菜单、控制面板卸载）；
    未签名提示「更多信息 → 仍要运行」。
  - Linux：`targets: ["deb", "appimage"]`；deb `depends` 含 `libwebkit2gtk-4.1-0`、`libayatana-appindicator3-1`；
    `dpkg -i` 安装、`apt remove` 卸载。
  - 图标：`bundle.icon` 指向 §10 新图标；`identifier: "com.dailybooks.app"`。
- **CI 工作流**（`.github/workflows/release.yml`，push tag `v*` 或手动触发）：
  - matrix：`macos-latest`（dmg）、`windows-latest`（nsis/msi）、`ubuntu-22.04`（deb/AppImage，装 webkit2gtk-4.1 等）；
  - 步骤：checkout → Rust 1.101 → `cargo test --workspace` → 装 Tauri CLI → `tauri build` → 上传 artifact；
    签名位：预留 `APPLE_CERTIFICATE` / `WINDOWS_CERTIFICATE` secrets 环境变量（未配置则跳过签名）。
  - `android.yml`（已有，补全）：Flutter 构建 release APK（未签名/调试签名），跑 `flutter test`、`cargo ndk` 生成 `.so`；
    预留 keystore secrets 位。产物上传 artifact。
  - `ios.yml`（新增，macos runner）：Flutter 创建/构建 iOS（`flutter build ios --no-codesign`），编译 Rust
    `aarch64-apple-ios`/`aarch64-apple-ios-sim` 静态库并合 `xcframework`；无签名产出 `.app`/未签名 ipa 配置；
    预留 `ExportOptions.plist` 签名位。
- **本机验证**：macOS 本机 `cargo tauri build --bundles dmg`（磁盘允许时）并打开 `.app` 截图；Windows/Linux/手机
  安装包由 CI 产出，本机不假装验证。
- 卸载：macOS 拖废纸篓；Windows 控制面板/设置卸载；Linux `apt remove`；Android 设置→应用→卸载；iOS 长按删除。

## 12. 备份互通与 WebDAV 同步（AC-B1 / AC-B2）

### 12.1 备份包 v2 与合并语义

- 导出内容见 §2.4；清单 `counts` 记每类条数，恢复后界面显示「恢复了 X 本书架、Y 条进度、Z 条反馈、N 个书源」。
- **合并规则**（`store::bundle::import_bundle`）：
  - 书架：`book_key` 相同 → 字段按 `updated_at` 新者胜（`meta_json`/`cover_src` 跟随胜者）；本地独有保留；
    备份独有新增。进度：`updated_at` 新者胜；若相同则取 `percent` 大者。阅读时长：按
    `(book_key, started_at)` 去重后累加（不重复计）。
  - 口味：`tag_taste` 行按 `updated_at` 新者胜（不是相加，避免重复导入翻倍）。
  - 反馈：按 `(book_key)` 合并，较新 `updated_at` 胜；缺席不删。
  - 书源：按 `id` 合并，`updated_at` 新者胜。
  - 书单/快照/目录：快照按 `captured_at` 新者胜；目录按 `core_key` 去重补空字段。
  - 墓碑：备份里的墓碑 `deleted_at` 大于本地条目 `updated_at` → 删除本地条目并保留墓碑；
    本地墓碑较新 → 不复活备份里的旧条目。墓碑保留 90 天后清理。
  - 覆盖范围：`data.json` 里的集合是“备份里出现的记录”；实现时用 `ImportCounts` 逐类计数返回。
- 恢复前自动先做一份本地备份（`restore` 默认 `safety_backup=true`），失败可回滚。
- 损坏/版本过高 zip：`manifest.format` 不认识或 zip 解析失败 → 拒绝，当前数据不动，中文原因。

### 12.2 WebDAV

- 已有 `dailybooks-net::webdav`（test/upload/download/list/mkdir_all）与 `dailybooks-net::backup`；
  服务层新增 `sync.now`、`sync.status`，并在启动/关闭时按 `webdav_sync_on_start/on_close` 触发。
- 流程（`sync` 合并模式）：`backup.webdav.download` 拉最新 → `import_bundle` 合并 → `create_local_backup` →
  `upload` 新 zip（命名 `dailybooks-YYYYMMDD-HHMMSS.zip`，避免覆盖同日的另一台设备备份）。
  `upload` 模式：只上传本机新备份。冲突：按 §12.1 的 `updated_at` 规则，删除靠墓碑。
- 密码只进 `secrets`（`webdav_password`），`webdav.get` 不返回密码只返回 `has_password`；日志/错误脱敏；401/超时/证书错误给中文提示，不影响本地。
- 测试：两套临时 `AppService` 数据目录 A/B + `tiny_http` 假 WebDAV 服务器：A 加书架/进度/口味/书源 → 上传 →
  B 下载恢复 → 断言条数、进度、α/β、书源一致；再测墓碑删除同步、合并重复导入不翻倍、损坏包拒绝、401 提示。

## 13. 性能基线、方法与阈值（AC-B3，P0=C）

### 13.1 基线（固定并记录）

| 基线 | 指标 | 记录值 | 来源/复现 |
|---|---|---|---|
| v1 旧版（Python 多源实时抓取） | `generate(20)` | 156.2 s | `docs/PERFORMANCE.md`（v2 实施前的原始记录；实现时若能跑旧代码就在脚本里重测并注明版本/commit） |
| v2.0.1（当前已发布） | `generate(20)` 进程内 | 0.12 s | `docs/PERFORMANCE.md`；复现命令写入 `scripts/bench_v2.sh`（跑 `backend` 现有基准函数） |
| v2.0.1 | HTTP `refresh` | 88–125 ms | 同上 |
| v2.0.1 | 今日缓存读取 | 6.4 ms | 同上 |
| 环境 | macOS 本机（Apple Silicon）、Rust 1.101、SQLite WAL；CI 为 ubuntu-latest | — | 每次基准输出写入 `docs/ship/bench-results.md` 带日期/commit |

### 13.2 v3 基准（新增 `crates/dailybooks-service/src/bin/bench.rs`，无第三方基准框架）

- 构造 fixture：1 万条 `catalog_books`、500 条书架、30 条反馈、今日书单；每条测 50 次（预热 5 次），
  输出 JSON（P50/P95/mean）+ Markdown 表；`scripts/bench_v3.sh` 生成结果。
- 指标与方法：
  1. `books.refresh {count:10}` 本地池生成（不含网络）：`build_with_pool` / `dispatch` 计时 → 目标 **P50 ≤ 20 ms**；
     相对 v2 `generate(20)` 0.12 s 的冲刺目标 ≤ 1.2 ms（如实报告，不达标即写未达标）。
  2. `books.today` 缓存命中：≤ 5 ms。
  3. `catalog.search` 1 万本关键词 + 分页：**P50 ≤ 50 ms**。
  4. `bookshelf.list` 500 本首页 60：≤ 30 ms。
  5. 1000 章在线解析（fixture HTML + 目录规则）：**P50 ≤ 300 ms**（含正则解析，不含网络）。
  6. 冷启动到可交互：桌面端 `main` 到首屏 `ready` 事件（脚本记录时间戳）≤ 2 s 热缓存 ≤ 1 s（WebView 预热另记）。
  7. 三栏切换：Playwright 点三次切换测 `performance.now()` 差 → 均 ≤ 100 ms。
- 优化手段（只在基准证明是瓶颈时做，避免过度设计）：`AppService` 进程内只读缓存（settings/snapshot/taste/library 索引，
  任何写操作版本号失效）、预编译正则（已有 `LazyLock`）、SQL 索引（`catalog_books` 的 category/format/dedupe_key 已有）、
  feed 批次不调 LLM。

## 14. 口味精准度评估（AC-B4）

- 评估集：`crates/dailybooks-core/tests/fixtures/taste_eval.json`（自造合成数据，不含版权文本）：
  - 120 本书：6 个家族 × 2 种偏好画像；每本带标题/作者/分类/标签/综合分（字段与 CatalogBook 输入一致）；
  - 画像甲（悬疑/推理/冷峻/民国向）正例 30 本、负例 30 本（玄幻/热血/升级流）；画像乙相反；
  - 反馈序列：20 条（12 赞正例、8 踩负例，含踩掉的标签）；
  - 明确指标定义：
    1. **命中率** Top10 中 `category/family` 属于偏好方向且不含被踩标签的书占比；
    2. **踩过标签再出现率**：被踩书的全部 `genre` 标签在后续 5 次推荐结果中的出现比例（任一出现即计）；
    3. **换一批重合率**：同日连续两次 `reshuffle` Top10 的交集 / 10；**多样性**：两批合计覆盖的不同 `genre` 标签数；
    4. 冷启动对照：无反馈、仅先验时同样计算命中率。
  - 方法：固定随机种子跑 20 次取均值 ± 标准差；输出 `docs/ship/taste-eval.md` 表格。
  - 阈值（验收）：命中率相对冷启动 **≥ +30%**；踩过标签再出现率 **≤ 5%**；连续换一批重合 **≤ 30%**。
- 实现位置：`crates/dailybooks-core/tests/taste_eval.rs`（调用 `recommender::build_with_pool` + `feedback` + `taste`），
  结果可打印；CI 断言阈值。若实测未达标：先查是否评估定义问题，再考虑最小改动（例如对被踩标签的家族配额降权），
  改前改后都留数据。
- 可视化：`taste.profile`（见 §3）按维度返回 α/β 均值、偏置、样本量；桌面设置页「口味画像」与手机设置子页用横条展示
  （偏置正=绿、负=红、样本少=灰），数值与算法一致；「重置口味」调用已有 `taste.reset`。

## 15. v2 数据无损升级（AC-B5）

- 入口：`dailybooks-service/src/migration.rs`，`AppService::new` 完成后自动检查（幂等，`schema_meta` 记 `migrated_v2_at`）。
- 场景：
  1. **桌面 v2 SQLite 同路径**（`daily-books.db` 表结构兼容）：先复制一份 `daily-books.db.v2.bak`（带时间戳），
     再 `schema::init` 增量建表/补列；`catalog_books/booklists/feedback/tag_taste/door_state/settings` 原样可用。
     v2 secrets 是 Fernet 密文，v3 用 AES-256-GCM 无法解：把旧 `secret.key` 另存 `secret.key.v2.bak`、旧 secrets 行导出
     `v2-secrets.json`（600 权限）后清空新 `secrets` 表，报告 `secrets_need_reentry=true`（Z-Library/LLM/邮箱/WebDAV
     密码需重填，不丢其它数据）。
  2. **安卓 v2**：`daily_books_state.json`（SharedPreferences/文件）由 Dart 迁移器读入并转成 bundle 调 `import.bundle`
     （已有 `mobile/lib/data/bundle_migrator.dart`，本轮补测试与错误兜底）；v2 导出的 `daily-books-bundle.json`
     由设置页「导入 v2 数据」直接导入。
  3. 失败回滚：任何一步失败保留 `.v2.bak` 与原文件，当前库若半途失败用备份替换回去（迁移在事务 + 文件级备份下进行）。
- 报告：`migration.status` 返回 `{from, at, counts:{books, progress, sessions, feedback, taste_tags, sources, booklists, catalog}, secrets_need_reentry, backup_path}`；
  桌面/手机首次启动弹一次性中文摘要；设置「关于」里可再次查看。
- 测试：用 fixture 生成 v2 结构 SQLite（含书架/进度/反馈/口味/目录/书单/settings + Fernet secrets 占位）→ `new()` →
  断言 counts、旧数据可查、secrets 清空并标记、重复启动不再迁移、损坏库不删除原文件；bundle v1/v2 转换断言。

## 16. 测试计划（TDD：先写失败测试 → 最小实现 → 跑通）

| 层 | 正常 | 失败 / 边界 |
|---|---|---|
| EPUB 解析 (`dailybooks-core`) | 自造 EPUB2（meta cover）、EPUB3（cover-image）、guide 指向 xhtml 内 img；元数据字段齐全；嵌套 OPF 路径；href 含 `%20`/空格 | 非 zip；缺 container；缺 OPF；封面文件缺失 → cover=None 回退设计封面；超大封面跳过；dc:creator 多个/缺失；标签未闭合 |
| 封面/设计封面 (`service`) | 三来源优先级；`ensure_cover` 对空 cover 永远返回非空；SVG 可解码；同书两端结果一致 | 标题含 `<>&"'` 注入转义；空标题/超长中文标题；远程封面 404/非图片/超时 → 设计封面；`covers.get` 路径穿越（`../`）拒绝 |
| 三栏 + 瀑布流（Playwright mock 与真数据） | 默认推荐页；三栏切换；滚到底自动加载下一批直到「已到底」；点击喜欢/踩/加书架不丢滚动位置；`feed_layout=cards` 切换；`feed_layout` 持久化 | feed.next 未知 session 自动重开；网络失败显示重试；候选池只有 3 本时不重复、显示到底；重复点击不重复加书架 |
| iBooks 书架（Playwright + Flutter widget test） | 书本带真实封面渲染；进度条；分组/状态/搜索/排序；批量删除；`shelf_view` 切换；空书架引导；导入样本 EPUB 显示真实封面 | 封面加载失败显示设计封面不空白；500 本分页流畅（不一次渲染）；标题超长截断；删除后墓碑写入 |
| EPUB 保真（Playwright + tiny WebView fixture） | `<img>` 解码、内嵌字体生效、`h1` 颜色=书内 CSS；封面页可翻；目录 11 项（样本）；字号/主题覆盖不破坏图片 | 无字体文件时回退系统字体不报错；script 标签不执行；坏章节不崩 |
| Legado 规则（`dailybooks-scraper` 单测，fixture 不联网） | CSS/XPath/JSONPath/正则/`##`/`||`/`&&`/`@js:`/`<js>`/`{{}}`/POST/GBK/多页合并/`java.ajax` | 未知 `java.xxx` 报明确错误；JS 超时/异常；空结果→「规则可能失效」；不支持字段 warnings；非法 JSON 不改现有书源；`webView` 源标记不可用 |
| TTS（mock 后端 + Flutter 逻辑测试） | 播放/暂停/继续/停止/语速/音色/自动下一章；无引擎给中文提示 | 朗读中再次 play；切换书打断；回复后状态不卡 speaking |
| 备份/同步（Rust 集成，`tiny_http`） | zip v2 再导入一致；A→B 跨数据目录恢复；重复导入不翻倍；墓碑删除传播；WebDAV 上传/列表/下载/合并；v1 包可读 | 损坏 zip；版本过高；缺 manifest；401/超时中文提示；备份不含 secrets 断言（扫描 zip 内文本无密码/key） |
| 性能/口味基准 | 阈值达标（见 §13/§14）；结果写文档 | 未达标如实报告并记录瓶颈 |
| v2 迁移（Rust 集成） | 同路径旧库迁移；counts 正确；幂等；`.v2.bak` 存在；secrets 需重填提示 | 损坏旧库不删原文件；半途失败回滚；bundle v1 导入；重复迁移 no-op |
| 原生/打包 | 本机 macOS `.dmg` 构建并打开截图；桌面三栏/iBooks/阅读器/设置截图；图标各尺寸 | Windows/Linux/Android/iOS 由 CI 产出（若未授权推送则如实标注“未编译验证”） |

验收证据统一落 `docs/ship/evidence/`（截图、测试 JSON/日志摘要、基准表、CI 运行链接）；本机无法测的逐条写“无法测 + 原因”。

## 17. 完整文件清单（新增 / 修改）

**Rust**
- `Cargo.toml`（随依赖/feature 小改）
- `crates/dailybooks-core/Cargo.toml`（+`zip`、`quick-xml`）
- `crates/dailybooks-core/src/lib.rs`（导出 `epub`）
- `crates/dailybooks-core/src/epub.rs`（新）
- `crates/dailybooks-core/src/model.rs`（`FeedCard`、`EpubMeta`、`CoverImage`）
- `crates/dailybooks-core/src/schema.rs`（新表/列，版本 3.1）
- `crates/dailybooks-core/src/config.rs`（新设置键与白名单）
- `crates/dailybooks-core/tests/taste_eval.rs` + `tests/fixtures/taste_eval.json`（新）
- `crates/dailybooks-store/src/{lib.rs,bookshelf.rs,bundle.rs}`（墓碑、meta_json、cover_src、v2 备份、安全设置清单、sync_state）
- `crates/dailybooks-net/src/{backup.rs,webdav.rs}`（如有需要：v2 zip 的 covers 写入/读取；现有接口基本够用）
- `crates/dailybooks-scraper/Cargo.toml`（+`sxd-document`、`sxd-xpath`、`serde_json_path`；`default = ["js"]`）
- `crates/dailybooks-scraper/src/{lib.rs,error.rs}` + `src/legado/{mod.rs,rules.rs,js.rs,source.rs}`（新）
- `crates/dailybooks-scraper/tests/legado_*.rs` + fixtures（新）
- `crates/dailybooks-service/Cargo.toml`、`src/lib.rs`（AppService/dispatch 实现，替换占位）
- `crates/dailybooks-service/src/{handlers_core.rs,handlers_sources.rs,handlers_net.rs,handlers_backup.rs,covers.rs,feed.rs,migration.rs}`（新）
- `crates/dailybooks-service/src/bin/bench.rs`（新）+ `tests/{backup_sync.rs,migration.rs,covers_feed.rs}`（新）
- `crates/dailybooks-ffi/src/lib.rs`（修 `str` 尺寸编译错，保持 C ABI 不变）
- `src-tauri/{Cargo.toml,tauri.conf.json,capabilities/default.json,src/main.rs,src/lib.rs,icons/*}`（菜单、vibrancy、dialog/opener/single-instance、打包配置、新图标）

**桌面前端**
- `desktop/index.html`、`styles.css`、`app.js`（三栏路由、旧路由重定向、覆盖层阅读器）
- `desktop/lib/api.js`、`ui.js`、`mock.js`（新方法/新 mock 数据）、`masonry.js`（新）、`covers.js`（新：data/https/file 解析与失败回退）、`reader.js`、`tts.js`
- `desktop/pages/feed.js`（新）、`shelf.js`（新，iBooks）、`settings.js`（二级分组，嵌入 catalog/sources）、`reader.js`、`catalog.js`、`sources.js`、`books.js`（删除或薄重定向）
- `desktop/vendor/masonry.pkgd.min.js` + `masonry.LICENSE`（新）

**安卓 / iOS（Flutter）**
- `mobile/pubspec.yaml`（依赖：`file_picker`、`share_plus`、`url_launcher`、`pdfrx`、`flutter_staggered_grid_view`、`audio_service`）
- `mobile/lib/main.dart`、`theme/app_theme.dart`（新）
- `mobile/lib/screens/{home_shell.dart,feed_screen.dart(新),bookshelf_screen.dart,settings_screen.dart,reader_screen.dart,sources_screen.dart}` + `screens/settings/*.dart`（新分组子页）
- `mobile/lib/widgets/{feed_card.dart,cover_image.dart,shelf_painter.dart,empty_state.dart}`（新）
- `mobile/lib/rust/native_bridge.dart`、`lib/reader/{txt_paginator.dart,epub_pdf_view.dart}`、`lib/tts/tts_service.dart`、`lib/data/bundle_migrator.dart`
- `mobile/android/app/src/main/AndroidManifest.xml`、`mobile/android/app/build.gradle*`（权限/前台服务/minSdk/图标）
- `mobile/android/app/src/main/res/{mipmap-*,drawable,values}`（新图标、启动屏）
- `mobile/ios/**`（新：Runner、Info.plist 后台音频、AppIcon、Podfile）
- `mobile/assets/reader/**`（已有 vendor 资源随新阅读页调整）、`mobile/test/**`（widget/单元测试）

**资源 / 脚本 / CI / 文档**
- `assets/icon/`（3 方案 SVG + 选定图标源）、`docs/icon-candidates/`（预览图）
- `scripts/gen_icons.py`、`build_ios_rust.sh`、`bench_v2.sh`、`bench_v3.sh`、`build_android_rust.sh`（微调）
- `.github/workflows/{release.yml(新),ios.yml(新),android.yml,rust.yml}`
- `docs/{INSTALL.md(新),API_V3.md,DESIGN.md,PLAN.md,PERFORMANCE.md?}`、`docs/ship/{bench-results.md,taste-eval.md,evidence/*}`
- `README.md`、`CHANGELOG.md`（v3.0.0）

## 18. AC → 方案章节映射

| AC | 关闭章节 | 主要证据 |
|---|---|---|
| AC-A1 三栏 + 瀑布流 + 开关 | §6（+§3 feed.*、§2.2 feed_layout） | Playwright 截图/滚动加载测试；手机 widget/集成测试 |
| AC-A2 iBooks 书架 + 真实封皮 | §4、§7、§2（epub.rs） | 样本 EPUB 截图；封面单测；书架交互截图 |
| AC-A3 平台原生能力 | §9（+§1、§11） | 桌面截图（材质/菜单/托盘）；Flutter 主题/控件测试；CI 构建日志 |
| AC-A4 Legado 融合 | §8（+§2.1 表/列、§3 sources.*） | legado 测试集；导入样例 warnings；搜索→阅读→TTS 链路测试 |
| AC-A5 阅读与听书 / EPUB 保真 | §5（+§8.5、§7） | EPUB 保真 Playwright 断言；样本截图；TTS 状态机测试 |
| AC-A6 图标重绘 | §10 | 3 方案预览图（检查点 2 选）；各端图标文件与尺寸校验图 |
| AC-A7 原生安装包 | §11 | macOS 本机 dmg 构建+打开截图；CI 产物（Windows/Linux/APK/iOS） |
| AC-B1 跨端备份互通 | §2.4、§12.1 | Rust 集成测试 A→B；zip 内容断言；secrets 不在包内断言 |
| AC-B2 WebDAV 同步 | §12.2、§3 sync.* | tiny_http 假服务器集成测试；中文错误提示测试 |
| AC-B3 100 倍性能 | §13 | bench 结果表（v1/v2/v3 同表）、启动/切换测量 |
| AC-B4 口味精准 | §14 | `taste_eval` 结果表 + 阈值断言；口味画像截图 |
| AC-B5 v2 迁移 | §15 | 迁移集成测试；首次启动报告截图 |

## 19. 危险信号自查（检查点 2 重点）

| 信号 | 本方案回答 |
|---|---|
| 「先存内存里」 | 用户数据全部进 SQLite/文件并落盘；仅 feed 会话游标、只读缓存、TTS 播放队列在内存，丢了可再生，重启后用户无感（重启最多少一屏已加载的卡片）。 |
| 「鉴权先跳过」 | 这是单用户本地应用，没有账号体系/远程服务，不存在登录鉴权面。机密（Z-Library/LLM/邮箱/WebDAV 密码）一律 AES-256-GCM 入库，备份包**不含**机密，接口不回传明文，日志脱敏；`covers.get` 只允许读 `covers/` 下哈希文件（拒绝 `..`/绝对路径）。 |
| 「多租户以后再说」 | 不适用：单机单用户，无多租户/服务端；跨设备只通过用户自己的 WebDAV。 |
| 过度设计 | 不新造框架：Legado 走独立小模块且只在导入时启用；瀑布流用现成 MIT 小库；封面设计封面是纯函数；不引入 PDF 渲染重依赖（桌面用已有 PDF.js，手机用 pdfrx）。 |

## 20. 未决问题 / 需要你拍板的分叉

1. **图标三选一（P3=A）**：预览图在 `docs/icon-candidates/`（见检查点 2 消息）。选 A/B/C；选定后不再改。
2. **手机端与 Windows/Linux 安装包如何验证**：本机只有 5.4 GB 且无 Flutter/Xcode/Android SDK，编不了。两条路：
   - A（建议）：实现完成后把分支推到 GitHub，让 CI 真编出 APK / iOS 构建 / Windows 安装包 / Linux deb+AppImage；
     需要你授权一次推送（不用合并 main）。
   - B：不推，手机与 Win/Linux 安装包只交付源码 + CI 配置，如实标注「未编译验证」，由你之后在本机或 CI 自行跑。
3. **Legado 的“完整兼容”边界**（P1=C 下无法 100% 的地方，先说明白）：
   文本书源的搜索/详情/目录/正文 + CSS/XPath/JSONPath/正则/模板/JS 规则全部支持；**需要登录、WebView 渲染、
   验证码、音频/图片书源、探索页**这五类无法支持（导入时逐条中文告知并标记，不静默丢弃）。你接受这个边界即可开工。
4. **性能“相对 v2 再快 100 倍”的冲刺目标**：验收按相对 v1 ≥100×（已有把握）；相对 v2 的 100× 需要把 0.12 s 压到
   1.2 ms 以内，Rust 实测能到多少就报多少，不达标不虚报。同意吗？

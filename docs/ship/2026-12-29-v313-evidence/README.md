# v3.13 验收记录：替换根因修复 + 阅读时长 / 书内搜索 / 自定义字体（含阅读设置）在 App 与开源阅读之间打通

日期：2026-12-29　基线：`main` @ `05ee40a`（v3.12.0）　模拟器：Android 13（arm64，1080×2400，360dp 宽）
截图在 `shots/`（360×800 JPEG）。

说明：故事文档 `../2026-12-29-v313-reader-connect-story.md` 里写进「明确不做 / 延期」的四项，
用户在阶段 B 授权时明确要求**全部提到本期**（「徽章也接入开源阅读，延期的也全都提到本期来做」），所以本期实际范围 =
故事里的 AC1–AC10 **加上**：今日/连续徽章计入开源阅读时长、开源阅读字体反同步回 App、系统字体族映射、
在线书 + PDF 全本搜索、主题/字号/行距/翻页/听书同步进开源阅读。

## 逐条结果

| AC | 结果 | 证据 |
|---|---|---|
| AC1 OCR 重排入口不再清掉替换规则 | **代码 + 单测；入口未实测** | `bookshelf_screen.dart` `_openOcrWithLegado` 改成返回 `Future<bool>`：先按 `_shouldUseLegado` 判断（尊重「本地书用开源阅读阅读」开关），走开源阅读时和主入口共用 `_replaceRulesFor` + `_legadoReaderConfig`；打不开时回退自带阅读器并带 `file_path/format`。模拟器上没有扫描版 PDF 的 OCR 重排流程，**这条入口没在模拟器上点过** |
| AC2 「仅本书」作用范围更耐路径变化 | **单测通过** | `replace_rules.dart` `_scopeMatches/_normScopeName/_nameMatches` 归一化（取路径最后一段、去掉 `import_<数字>_` 前缀、带不带扩展名都比）。`mobile/test/v313_reader_connect_test.dart` 5 条：拷贝路径命中、旧导入临时路径命中、只填书名命中、真名恰好以 `import_12_` 开头不误伤、排除范围同样归一化 |
| AC3 PDF 打开前提示 | **通过** | 模拟器：开着替换规则打开 `duopage_sample.pdf` → 弹「提示」对话框：「PDF 页面是图片，文字替换只作用于听书/搜索文本，页面文字不会变。」——`shots/01-pdf-hint.jpg`（每次启动只提示一次） |
| AC4 EPUB/MOBI 已知限制写明 | **文档** | 见 CHANGELOG v3.13.0「已知没验到 / 限制」与 README |
| AC5 手动净化规则反噬提示 | **通过** | 模拟器：把开源阅读设置 `manualReplaceRule=true` 后打开本地书 → 弹「提示」对话框：「开源阅读里开着「手动净化规则」，它会盖掉 App 的替换设置。请到开源阅读的「替换管理」里把它关掉。」——`shots/03-manual-replace-notice.jpg`（不改用户设置，每次启动只提示一次） |
| AC6 自定义字体重启后仍生效 | **通过** | `main.dart` 启动时调用 `loadSavedCustomFonts()`。模拟器：把测试字体 `testfont.ttf` 放进 App 字体目录并写好 `reader_custom_fonts` / `reader_font_id=custom:testfont` → 杀掉 App 重开 → 打开本地书后开源阅读 `readConfig.json` 的 `textFont` 变成 `/storage/emulated/0/Android/data/com.neo.dailybooks/files/font/testfont.ttf`，且该文件被复制过去（23278008 字节）——说明启动时重新注册了自定义字体（不注册就拿不到 `fontPath`） |
| AC7 自定义字体同步进开源阅读（双向） | **通过（双向都验了）** | 正向：见 AC6（App 选 `custom:testfont` → 开源阅读 `textFont` 指向它自己的字体目录里的副本）。反向：清掉 App 字体目录、`reader_font_id` 改回 `serif`，开源阅读 `textFont` 保留该字体 → 重开 App 后 App 设置自动变成 `reader_font_id=custom:testfont`、`reader_custom_fonts=[{"name":"testfont","path":"/data/user/0/com.neo.dailybooks/files/fonts/testfont.ttf"}]`、文件已复制（23278008 字节）。反向不覆盖已有自定义字体由单测 `syncFontFromLegado` 2 条覆盖（App 已选了别的自定义字体时不被开源阅读覆盖） |
| AC7 附：系统字体族映射 | **通过** | 模拟器：App `reader_font_id=serif`、开源阅读 `textFont` 清空 → 打开本地书后开源阅读 `readConfig.json` 的 `textFont=""`、开源阅读设置文件 `com.neo.dailybooks_preferences.xml` 里 `system_typefaces=1`（衬线）；`sans` 映射为 0（无衬线），由桥接代码 `applyReaderExtras` 的 `fontFamily` 分支处理 |
| AC8 开源阅读时长进阅读生涯（含今日 / 连续徽章） | **通过** | ①模拟器：在开源阅读里读《替换测试》后返回书架，顶部卡片「已读 1 小时 37 分」→「1 小时 38 分」（`shots/04-search-hint.jpg` 显示 1 小时 39 分）；App 库 `reading_sessions` 新增 `id=49, book_id=10, seconds=64`；`legado_reading` 行 `('替换测试\0', baseline_ms=64050, last_read_ms=1798563630824)`。②第二次读同一本：开源阅读 `readRecord.readTime` 64050 → 86480（+22430 ms），App 新增 `id=51, seconds=22`，`legado_reading.baseline_ms` 跟着变成 86480。③打开 PDF（`duopage_sample`，开源阅读打开）→ 新增 `id=50, seconds=41`，`legado_reading` 行 `('duopage_sample\0', 41129, …)`。写法是把增量按「今天分钟数」拆进 `reading_sessions`（今天以前的历史记在总时长里、日期记在很久以前不计连续），所以**累计、今日、连续天数都计入**；当时当天 `sum(seconds)=225`，「阅读生涯」页显示连续阅读 4 天。④重复同步不重复计、开源阅读库重建（readTime 变小）基线重置、`clear_history` 后旧时长不复活、首次同步的历史只进累计不进连续：`crates/dailybooks-store/src/bookshelf.rs` 里 4 条单测全过 |
| AC9 退出开源阅读补记尾部时长 | **通过** | `ReadBookActivity.onPause` 加 `ReadBook.upReadTime()`（之前只在翻页/切章时记）。模拟器：进阅读页停 20 多秒不翻页直接返回 → 开源阅读 `readTime` 64050 → 86480，App 记到 22 秒 |
| AC10 书内搜索找得到、行为一致 | **通过** | ①提示：清掉 `reader_search_hint_shown` 后第一次从开源阅读返回书架 → 底部提示「书内搜索在阅读页底部放大镜；长按正文选字也有「全文搜索」」——`shots/04-search-hint.jpg`，并写入 `reader_search_hint_shown=true`。②自带阅读器长按选字（TXT）：弹出「加入书签 / 书中搜索」——`shots/10-selection-menu.jpg`；点「书中搜索」→「共 200 条结果 · TXT：搜整本」——`shots/11-selection-search-results.jpg`；点一条 → 跳到 `第1章` 第 `1/20` 页。③EPUB 全本：自带阅读器打开《1984》→ 书内搜索「1984」→「共 21 条结果 · EPUB：搜整本」，每条带该节自己的标题（前言 / 第1节 / 第3节 / 第4节…）——`shots/05-epub-search.jpg`；点「第3节」那条 → 跳到第 20/179 页、页头显示「第3节」，底部提示「已跳到命中所在章节」——`shots/06-epub-search-jump.jpg`。④PDF 全书：自带阅读器打开 `duopage_sample.pdf` → 搜「2024」→「共 8 条结果 · PDF：搜全书各页」，每条带「第 8 页 / 第 10 页 / 第 12 页…」——`shots/07-pdf-search.jpg`；点「第 12 页」→ 页码变 `12/20` 并显示该页——`shots/08-pdf-search-jump.jpg`（同一段代码的结果文案 `_hitWithLocation` 上，「在线书：搜整本（逐章加载）」这条**没在模拟器上实测**，见下） |
| 追加：主题 / 字号 / 行距 / 翻页 / 听书同步进开源阅读 | **通过（配置写入）** | 模拟器：App 设置同步到开源阅读后 `readConfig.json` 第一条 `textSize=18, lineSpacingExtra=14, pageAnim=2, bgStr=#151614, bgStrNight=#151614, textColorNight=#ffc9c6bc`；开源阅读设置文件里 `ttsSpeechRate=15`（对应 App 2.0 倍速：speechRate=(15+5)/10=2.0）。只在 App 主动传了该项时才写，取不到的项不覆盖 |

## 安装包版本

- 最终安装包（3.13.0）装到模拟器后：`dumpsys package com.neo.dailybooks` 显示 `versionName=3.13.0`，关于页显示「每日书单 App 3.13.0」——`shots/12-about-313.jpg`。

## 自动化测试

- Flutter：`cd mobile && flutter test --no-pub` → **418 passed**（含新增 `test/v313_reader_connect_test.dart` 12 条）
- Flutter 静态检查：`flutter analyze --no-pub` → **0 error**（441 条 info/warning 为仓库原有）
- Rust 存储层：`cargo test -p dailybooks-store --lib` → **46 passed**（含 `legado_sync_*` 4 条）
- Rust 服务层：`cargo test -p dailybooks-service --lib` → **94 passed**；其中 `download_jobs::tests::queue_skips_job_when_quota_used_up`（v3.11 的旧测试，非本期改动）在 4 次全量运行里失败过 2 次、单独跑 5 次全过，属**既有不稳定测试**，本期未改它

## 验收中发现并已修掉的问题

1. **EPUB 全本搜索点击命中不跳转 / 节号对不上**：原先「第 N 节」按书脊序号算，和正文里看到的「第 N 节」/「前言」对不上，且把 `href` 字符串交给 epub.js `rendition.display` 时实测落回第一节。
   改成：命中携带 EPUB 跳转用的书脊序号（`goToChapter`，`rendition.display(序号)`）+ 该节自己的 `h1~h4` 标题做前缀（没有标题才退回「第 N 节」）。
   修后：「第3节」命中点下去就是第 20/179 页的「第3节」（`shots/05`、`shots/06`）。
2. **自带阅读器（TXT/在线书）长按选字根本出不来**：正文上的点击层用的是 `HitTestBehavior.opaque`，把下层 `SelectionArea` 的触点全挡掉了，长按只会当点按翻页。
   改成 `HitTestBehavior.translucent`（点按/横滑仍由点击层优先处理），修后长按能选中文字并弹出「加入书签 / 书中搜索」（`shots/10`、`shots/11`）。
3. **搜索面板说明文案**：搜索框上方原来拼成「只搜已加载的内容（EPUB：搜整本）」，改成直接显示范围说明「EPUB：搜整本 / PDF：搜全书各页 / 在线书：搜整本（逐章加载）/ TXT：搜整本」（`shots/07-pdf-search.jpg` 里可见「PDF：搜全书各页」）。

## 没做 / 没验到的（如实列出）

1. **在线书全本搜索**（自带阅读器逐章加载、最多 60 条）：没在模拟器上实测（需要能连上的书源网络 + 在线书章节），只过了静态检查和同一套结果面板的 UI 路径。
2. **OCR 重排入口**（AC1）：模拟器上没有扫描版 PDF 的 OCR 重排流程，没点过；代码上与主入口共用同一份规则计算和参数构造。
3. **替换作用于 EPUB / MOBI 正文**：没有在模拟器上单独打开验证；EPUB 正文是 HTML，纯文本规则可能被标签/实体打断（已知限制）。
4. **PDF 页面上的替换 / 字体**： PDF 页面是图片，本来就不生效，只给了提示（AC3）；PDF 全本搜索靠文字层，扫描版 PDF（无文字层）搜不到。
5. **系统字体族映射**只区分「衬线 → 1 / 其他 → 0」；开源阅读里选的系统字体不会再反向映射回 App 的「衬线 / 无衬线」选项（只把自定义字体文件反同步回去）。
6. **开源阅读界面语言**：模拟器是英文系统，验证时开源阅读菜单显示英文（截图里的 Replacement 等），中文手机上是中文。
7. 验收时改 `reader_font_id`、`manualReplaceRule`、`legado_embed`、`reader_search_hint_shown` 等开关是**直接改模拟器上的设置文件**（`adb input text` 打不了中文/不方便），不是逐项在界面上点的。
8. 真机安装验证还没做。

## 复现方式

```bash
# Flutter 单测（418 条）
cd mobile && flutter test
# Rust 存储层 / 服务层
cargo test -p dailybooks-store --lib
cargo test -p dailybooks-service --lib
# 装机（模拟器）
adb install -r app-release.apk
```

# v3.13 任务清单

基线：`main` @ v3.12.0（`05ee40a`）。故事与方案见同目录 `2026-12-29-v313-reader-connect-story.md` / `2026-12-29-v313-reader-connect-design.md`。
用户阶段 B 授权：「徽章也接入开源阅读，延期的也全都提到本期来做」。

## 已完成（代码 + 测试）

- [x] 阶段 1 根因调研（OCR 入口漏同步规则、仅本书范围匹配不上、PDF 页面无文本、EPUB HTML 可能漏、manualReplaceRule 反噬、loadSavedCustomFonts 从未调用、阅读时长两张表互不相通、选文「搜索」语义相反、字体两边机制不同）
- [x] 阶段 2 用户故事（`2026-12-29-v313-reader-connect-story.md`）
- [x] 阶段 3 技术方案（`2026-12-29-v313-reader-connect-design.md`）
- [x] AC1 OCR 重排入口与主入口共用规则 / 阅读设置，尊重「本地书用开源阅读阅读」开关（`bookshelf_screen.dart` `_openOcrWithLegado`）
- [x] AC2 「仅本书」作用范围归一化匹配（`replace_rules.dart` `_scopeMatches/_normScopeName/_nameMatches`；`v313_reader_connect_test.dart` 5 条）
- [x] AC3 PDF 提示对话框（`bookshelf_screen.dart` `_showLegadoNotice` + `_pdfReplaceHintShown`）
- [x] AC4 EPUB/MOBI 限制写进 CHANGELOG / README
- [x] AC5 手动净化规则提示（`_warnIfManualReplaceMode`，读 `legado.getReplaceMode`）
- [x] AC6 启动时调用 `loadSavedCustomFonts()`（`main.dart`）
- [x] AC7 字体双向：
  - [x] App → 开源阅读（`fontPath`，桥接复制到 `externalFiles/font` 并设 `ReadBookConfig.textFont`）
  - [x] 开源阅读 → App（`getFont` + `syncFontFromLegado` 启动时复制到 App 字体目录并设为当前字体；已有自定义字体不覆盖）
  - [x] 系统字体族映射（`fontFamily` serif/sans → `AppConfig.systemTypefaces` 1/0，并清空 `textFont`）
- [x] AC8 / AC9 开源阅读时长进阅读生涯（含今日 / 连续徽章）：
  - [x] `legado_reading` 表（`schema.rs`）
  - [x] `sync_legado_read`（`bookshelf.rs`：增量拆分今天/以前、基线幂等、变小重置、清空历史不复活；4 条单测）
  - [x] `legado.sync_read_time` 服务入口（`handlers_bookshelf.rs`）
  - [x] 桥接 `getReadTime`（`LegadoBridge.kt`）+ `ReadBookActivity.onPause` 调 `ReadBook.upReadTime()`（补记退出时尾部时长）
  - [x] 书架返回后 `_syncLegadoReadTime` + 刷新顶部卡片（`bookshelf_screen.dart`）
- [x] AC10 书内搜索：
  - [x] 第一次从开源阅读返回书架提示搜索入口（`_maybeShowSearchHint`，`reader_search_hint_shown`）
  - [x] 长按选文菜单：「书中搜索」（书内）+ 仅在线书显示「书源搜索」；点击层 `opaque → translucent` 让长按能进 `SelectionArea`
  - [x] 自带阅读器 EPUB 全本（逐节 `searchAll`，带节标题，点结果按书脊序号跳转）
  - [x] 自带阅读器 PDF 全书（逐页 `searchAll`，带页码，点结果跳该页）
  - [x] 在线书全本（逐章加载，当前章优先，最多 60 条，点结果切章并滚到命中附近）
- [x] 追加：App 阅读设置同步进开源阅读（字号 / 行距 / 翻页动画 / 文字色 / 背景色 / 听书语速 / 听书引擎 / 字体族或自定义字体；`_legadoReaderConfig` + `applyReaderExtras`）
- [x] 版本号 3.13.0（`Cargo.toml`、`mobile/pubspec.yaml` 3.13.0+23、`src-tauri/tauri.conf.json`、关于页兜底 + 测试）
- [x] `flutter test` 全过（418 条）、`flutter analyze` 0 error、`cargo test -p dailybooks-store --lib` 46 条、`cargo test -p dailybooks-service --lib` 94 条

## 验收

- [x] 模拟器验收（PDF 提示 / 手动净化规则提示 / 搜索入口提示 / 时长进阅读生涯+徽章与幂等 / 字体正向+反向+系统字体族 / 设置写入开源阅读配置 / EPUB 全本搜索+跳转 / PDF 全书搜索+跳转 / 长按选字「书中搜索」+结果）——见 `2026-12-29-v313-evidence/README.md`
- [x] 验收中修掉 3 处：EPUB 命中跳转与节标题；点击层挡掉长按选字；搜索面板范围文案
- [ ] 在线书全本搜索没在模拟器实测
- [ ] OCR 重排入口没在模拟器实测
- [ ] EPUB / MOBI 的替换没单独实测
- [ ] 真机安装验证（需用户手机连电脑，阻塞项）

## 备注

- 既有不稳定测试：`download_jobs::tests::queue_skips_job_when_quota_used_up`（v3.11 旧测试）全量并行跑时偶发失败，单独跑稳定通过；本期未改。
- 发版：v3.13.0。

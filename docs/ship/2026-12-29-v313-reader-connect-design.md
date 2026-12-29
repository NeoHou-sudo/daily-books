# v3.13 技术方案：替换根因修复 + 阅读时长 / 书内搜索 / 自定义字体 打通

日期：2026-12-29　基线：`main` @ `05ee40a`（v3.12.0 发布）
故事：`2026-12-29-v313-reader-connect-story.md`

## 方案总览（最小改动，每处可追溯）

分四档：P0 替换（用户报的 bug，必须）、P1 字体（含 1 个真 bug + 单向打通）、P2 阅读时长、P3 搜索。
**不碰开源阅读平台逻辑**（除 P2 的 `ReadBookActivity.onPause` 补一行计时——本仓库本就 fork 了开源阅读，已有 `displayBookName` 等定制）。

---

## P0 替换（AC1–AC5）

### 1. 抽公共「算规则」函数 + OCR 入口补传（AC1）

- `mobile/lib/screens/bookshelf_screen.dart`：把 `_openLocalWithLegado` 里 `rulesForBook(...)` → `replaceRules` 的那段
  （约 777-796 行）抽成 `Future<List<Map<String, dynamic>>> _replaceRulesFor(String filePath, String title)`；
  `_openOcrWithLegado`（约 945-955）改为调它并把结果传给 `legado.openBook(replaceRules: ...)`；
  `_openOcrWithLegado` 开头加 `if (!await _shouldUseLegado('txt', txtPath)) { /* 回退自带阅读器 */ }`
  （OCR 结果本质是 TXT，格式传 `'txt'`；回退逻辑与 `_openBook` 的失败分支一致）。
- 效果：OCR 入口不再 `syncReplaceRules(null)` → 不再清空 `group=每日书单` 规则、不再把书级开关置 false。

### 2. 「仅本书」作用范围归一化（AC2）

- `mobile/lib/reader/replace_rules.dart` `rulesForBook`：把 `bookKey` 与 `rule.scope` / `rule.excludeScope`
  都先归一化再比较。归一化函数（模块内私有）：
  ```
  String _normKey(String s) {
    // 取最后一个路径段；再去掉 import_<数字>_ 前缀；再按文件名与不带扩展名两种形态比较
    var name = s.replaceAll('\\', '/').split('/').last;
    name = name.replaceFirst(RegExp(r'^import_\d+_'), '');
    return name;
  }
  bool _match(String key, String scope) {
    final n = _normKey(scope); if (n.isEmpty) return true;
    final k = _normKey(key);
    return k.contains(n) || k.split('.').first.contains(n) || n.split('.').first.contains(k);
  }
  ```
  匹配条件从 `bookKey.contains(scope) || title.contains(scope)` 改为 `_match(bookKey, scope) || _match(title, scope)`；
  `excludeScope` 同理用 `_match`。**不加 extraKeys 参数**（批评已指出它冗余且不够——basename 匹配已覆盖
  「scope=开源阅读拷贝路径」，旧导入临时路径靠 `import_<数字>_` 前缀剥离覆盖）。
- 注意「真名就是 `import_123_xxx.txt`」的边界：只剥 `^import_\d+_` 前缀、且只做等值/包含匹配，不吞合法名字。

### 3. PDF 明确提示（AC3）

- `mobile/lib/screens/bookshelf_screen.dart`：`_openLocalWithLegado` 里在 `rulesForThisBook` 非空且 `format == 'pdf'`
  时，`_showSnack('PDF 页面是图片，文字替换只作用于听书/搜索文本，页面文字不会变')`（`replace_rules.dart:34` 已有同口径文案，复用）。

### 4. EPUB/MOBI 已知限制（AC4）

- 只改 `CHANGELOG.md` / `README.md`：「开源阅读里 EPUB/MOBI 的替换在 HTML 字符串上做，pattern 被标签打断或含 HTML 实体时可能漏匹配」。

### 5. manualReplaceRule 反噬提示（AC5）

- `mobile/android/app/src/main/kotlin/com/neo/dailybooks/LegadoBridge.kt` `openBook`：同步规则前读 `AppConfig.manualReplaceRule`，
  为 true 时在返回值之外给 Dart 侧一个提示位（新增返回值结构或单独 channel 方法返回 flag）。
  最小做法：`openBook` 返回 `null` 保持成功语义，同时 Dart 侧在打开前调用新增桥方法 `getReplaceMode()` 读取
  `AppConfig.manualReplaceRule`，为 true 则 `_showSnack('开源阅读开了「手动净化规则」，会盖掉 App 的替换设置；请在开源阅读「替换管理」里关掉')`。
  （不改用户配置，只提示——避免「帮用户关掉他主动开的设置」。）

---

## P1 字体（AC6–AC7）

### 6. 修「自定义字体重启失效」（AC6）

- `mobile/lib/screens/reader_settings_sheet.dart` 的 `loadSavedCustomFonts()`（约 893 行）从未被调用 → 在 App 启动路径
  （`mobile/lib/main.dart`，`runApp` 前或首帧后）调用一次（`unawaited` 或 await，需在自定义字体注册前）。
  同时确认 `reader_theme.dart` 的 `customFontPaths` 在重启后能恢复（读 `reader_custom_fonts` 键 + 文件存在性检查）。

### 7. App 自定义字体 → 开源阅读（AC7）

- `mobile/lib/reader/legado_channel.dart`：`openBook` 加可选参数 `String? fontPath`，非空才写进 `args['fontPath']`。
- `mobile/lib/screens/bookshelf_screen.dart`：`_openLocalWithLegado` 与 `_openOcrWithLegado` 两处调用前取当前字体 id
  （SharedPreferences 键 `reader_font_id`），仅当以 `'custom:'` 开头时取 `customFontPath(id)`（`reader_theme.dart:235`）作为 `fontPath`；
  否则**不传**（绝不强制覆盖开源阅读的 `textFont`）。
- `mobile/android/app/src/main/kotlin/com/neo/dailybooks/LegadoBridge.kt` `openBook`：读 `call.argument<String>("fontPath")`，
  非空时：`val dest = File(FileUtils.getPath(context.getExternalFilesDir(null), "font", 文件名))`；不存在则复制；
  然后 `ReadBookConfig.textFont = dest.absolutePath; ReadBookConfig.save()`。空则什么都不做。
  因为每次都是新开 `ReadBookActivity`，设全局 `textFont` 即可生效，无需 `postEvent(UP_CONFIG,[2,5])`。
- 反向（Legado→App）、系统字体族映射：**不做**（延期）。

---

## P2 阅读时长（AC8–AC9）

采用「读开源阅读自己的累计时长 + 基线增量」模型（幂等、不重复、防清库复活），**不用墙上时钟会话**（避免与自带阅读器语义混用、开着书暂停也计入）。

### 8. 桥：读开源阅读时长

- `mobile/android/app/src/main/kotlin/com/neo/dailybooks/LegadoBridge.kt`：`onMethodCall` 注册 `"getReadTime"`；
  方法按 `bookUrl` 查 `Book` 行 → `appDb.readRecordDao.getRecord(AppConst.androidId, book.name, book.author)?.readTime`
  （毫秒，`ReadRecordDao.kt:66-68`），返回 `{readTimeMs, lastRead, bookName, author}`，查不到返回 null。
  （R8 检查项：release 打包后核对 `usage.txt` 里 `ReadRecordDao.getReadTime` 是否被剥离；被剥离则补
  `-keep class io.legado.app.data.dao.ReadRecordDao { *; }`。）
- `mobile/lib/reader/legado_channel.dart`：加 `Future<Map<String, Object?>?> getReadTime(String bookUrl)`（仿 `getProgress`）。

### 9. Rust：基线表 + 累计时长并入

- `crates/dailybooks-core/src/schema.rs`：幂等建表
  `legado_reading(book_key TEXT PRIMARY KEY, read_time_ms INTEGER NOT NULL DEFAULT 0, baseline_ms INTEGER NOT NULL DEFAULT 0, updated_at REAL NOT NULL DEFAULT 0)`
  其中 `book_key` = `Legado 的 bookName + '\u0000' + author`（**不是书架行 id**——书架行删了再重导同一本书不重复计）。
- `crates/dailybooks-store/src/bookshelf.rs`：新增 `upsert_legado_read(conn, book_key, read_time_ms)`：
  - 读旧行；`if read_time_ms < baseline_ms { baseline_ms = read_time_ms; }`（开源阅读库被重建/升级 → 重置基线，不产生负增量）；
  - `contribution = max(0, read_time_ms - baseline_ms)`；upsert 写 `read_time_ms`、`updated_at`；
  - `reading_stats.total_seconds` 改为 `SUM(reading_sessions.seconds) + round(SUM(legado_reading 贡献)/1000)`
    （贡献列单独存：表加一列 `contribution_ms`，避免每次重算；或每次算 `read_time_ms - baseline_ms`，更简单——用后者）。
  - `today_seconds` / `streak_days` / `words_read` / `finished_books` / `money_saved` **不动**（只累计时长含开源阅读）。
- `crates/dailybooks-service/src/handlers_bookshelf.rs`：dispatch 加 `"legado.sync_read_time"`，handler 收 `{book_key, read_time_ms}` 调 `store::upsert_legado_read`。
- `crates/dailybooks-service/src/handlers_core.rs`：`privacy.clear_history` 的 `"reading_sessions"` 分支追加：把 `legado_reading.baseline_ms` 冻结为 `read_time_ms`（不清表），否则下次同步把旧开源阅读时长又加回来。

### 10. Dart：返回时同步 + 刷新生涯卡

- `mobile/lib/screens/bookshelf_screen.dart`：`_openLocalWithLegado` 的 `_syncLegadoProgress(entry, target.path)` 之后加
  `await _syncLegadoReadTime(entry, target.path)`：`final t = await LegadoBridge().getReadTime(target.path);`
  非空则 `bridge.call('legado.sync_read_time', {'book_key': '${t['bookName']}\u0000${t['author']}', 'read_time_ms': t['readTimeMs']})`；
  最后 `await _loadLifetime()`（书架顶部卡片刷新）；`_openBook` 返回处（约 664 行）也补 `_loadLifetime()`。

### 11. 退出补记尾部时长（AC9）

- `mobile/android/legado/app/src/main/java/io/legado/app/ui/book/read/ReadBookActivity.kt` `onPause`（约 962-975 行）：
  在 `saveRead()` 前补一行 `ReadBook.upReadTime()`（正确性必需——原逻辑只在翻页/换书/换源时落库，直接退出会丢尾段）。

---

## P3 搜索（AC10）

### 12. 一次性提示入口

- `mobile/lib/screens/bookshelf_screen.dart`：`_openLocalWithLegado` 成功打开后，用 SharedPreferences 一次性标记
  （键 `reader_search_hint_shown`），未标记时 `_showSnack('书内搜索在阅读页底部放大镜；长按正文选字也有「全文搜索」')` 并写标记。

### 13. 自带阅读器选文「搜索」改书内搜索

- `mobile/lib/screens/reader_screen.dart`：长按选文菜单「搜索」（约 1869-1870 行，`_searchKeyword` → `sources.search`）
  改为调 `_runBookSearch`（书内搜索）；书源搜索挪到「更多」菜单/搜索面板作为独立入口（避免同一手势两边语义相反）。

---

## 测试

### 单测（Dart / Rust）

- `mobile/test/v36_replace_rules_test.dart`：`rulesForBook` 加 3 条——(a) scope=开源阅读拷贝路径命中；(b) scope=旧 `import_<毫秒>_<名>` 临时路径、书重导入后仍命中；(c) scope=书名命中；加 1 条「真名以 import_ 开头不被误伤」。
- `mobile/test/legado_bridge_test.dart`：OCR 路径传 `replaceRules`、且尊重 `_shouldUseLegado`（若可测）；`getReadTime` 参数校验。
- `mobile/test/v313_replace_norm_test.dart`（新）：`_normKey` / `_match` 单测。
- `crates/dailybooks-service/src/bookshelf.rs`（Rust 单测）：`upsert_legado_read`——(a) 同一 readTime 同步两次 contribution=0（幂等）；(b) current<baseline（开源阅读库重建）→ 基线重置、无负增量；(c) 正常增量=current-baseline。
- `mobile/test/v313_reader_connect_test.dart`（新）：`loadSavedCustomFonts` 在启动被调用；选文「搜索」走书内搜索；一次性提示只弹一次。

### 模拟器验收（截图）

- 替换：OCR 重排一个 PDF → 进开源阅读「替换管理」确认 `group=每日书单` 规则仍在；OCR 出的书正文被替换。
- 作用范围：书重导入后，「仅本书」规则仍生效（截图对比）。
- PDF 提示：打开本地 PDF + 启用规则 → 截图出现「PDF 页面是图片…」。
- 字体：导入 .ttf → 杀进程重启 → 自带阅读器仍是该字体（重启前后对比）；App 选自定义字体 → 打开本地 TXT（开源阅读）→ 正文是自定义字体；没选自定义字体时不影响开源阅读字体。
- 阅读时长：开源阅读里翻几页、返回书架 → 顶部「已读 X 小时 Y 分」增加 ≈ 读到的增量；再同步一次不重复增加。
- 搜索：本地 TXT 在开源阅读点放大镜 → 全本搜索命中；自带阅读器长按选文「搜索」→ 走书内搜索。
- R8：release 打包后核对 `build/app/outputs/mapping/release/usage.txt`，`ReadRecordDao.getReadTime` 未被剥离。

## 不变量

- 不改开源阅读平台逻辑（除 onPause 一行）；不动 `reading_sessions` 语义；不建按天明细表。
- `total_seconds` 只增不减、同步幂等；`clear_history` 后旧开源阅读时长不复活。
- 用户没选自定义字体时，绝不覆盖开源阅读的 `textFont`。
- 不引入新的平台权限 / 新依赖（Room 表复用现有 `appDb`；Rust 表走现有 schema 风格）。

## 明确不做（延期）

- 今日/连续徽章含开源阅读时长；在线书/PDF 全本搜索；字体反向与系统字体族映射；主题/字号/行距/翻页/听书同步进开源阅读。

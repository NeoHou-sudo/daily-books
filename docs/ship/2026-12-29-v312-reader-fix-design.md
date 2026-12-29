# v3.12 技术方案：阅读器修复（替换 / 广告屏蔽对本地书生效、后台单任务）+ 排查出的问题

基线：`main` @ `3a3d5b5`（v3.10.0）。对应故事：`2026-12-29-v312-reader-fix-story.md`。

## 0. 现状与根因（调研结论，带行号）

### 0.1 替换功能

| 事实 | 位置 |
|---|---|
| 入口：设置 → 阅读体验 →「文字替换」；阅读页底部「替换」按钮（仅自带阅读器） | `mobile/lib/screens/settings_screen.dart:180, 285-289`；`mobile/lib/screens/reader_screen.dart:3621, 3800` |
| 规则存 SharedPreferences `reader_replace_rules`：`{enabled, rules:[{id,name,pattern,replacement,isRegex,scope,excludeScope,scopeTitle,scopeContent,enabled,order}]}`；**无任何预设** | `mobile/lib/reader/replace_rules.dart:46-92, 165, 223-238` |
| 规则只在 App 自带阅读器里读：`_loadReplaceRules` / `_applyRules`（在线书、本地 TXT / EPUB / PDF） | `reader_screen.dart:546, 574-618, 755, 956, 996-1002, 1571, 3229-3244` |
| 本地书默认走开源阅读（`reader.legado_embed` 默认 true，无界面开关）；`openBook` 只传 `path/fileName/title/author/progressPercent`，**不传规则** | `mobile/lib/reader/legado_channel.dart:28-34, 82-91, 111-116`；`mobile/android/app/src/main/kotlin/com/neo/dailybooks/LegadoBridge.kt:28-61` |
| 开源阅读规则表 `replace_rules` 为空、无预置；实体字段与 App 几乎一一对应 | `mobile/android/legado/app/src/main/java/io/legado/app/data/entities/ReplaceRule.kt:22-64`（`name/group/pattern/replacement/scope/scopeTitle/scopeSource/scopeContent/excludeScope/isEnabled/isRegex/order`）；DAO `insert/update/delete/all`：`ReplaceRuleDao.kt:145-152` |
| 开源阅读净化开关：`useReplace && book.getUseReplaceRule()`；EPUB 本地书默认关；生效规则 `findEnabledByContentScope(name, origin)` / `findEnabledByTitleScope` | `Book.kt:229-240`；`ContentProcessor.kt:146`；`ReplaceRuleDao.kt:101-115` |
| 开源阅读阅读菜单里有替换入口：`fabReplaceRule`（底部按钮）与溢出菜单 `menu_enable_replace`（「替换管理」） | `view_read_menu.xml:200`；`ReadMenu.kt:572`；`ReaderMenuItem.kt:30-34`；`ReadBookActivity.kt:1075-1079, 1368-1369` |
| 测试盲区：`v36_replace_rules_reader_test.dart` 全走自带阅读器；`legado_bridge_test.dart` 不检查规则传递 | `mobile/test/v36_replace_rules_reader_test.dart`；`mobile/test/legado_bridge_test.dart` |

### 0.2 后台两个「每日书单」

| 事实 | 位置 |
|---|---|
| `MainActivity` 写了 `android:taskAffinity=""`；application 无 taskAffinity（默认 = 包名） | `mobile/android/app/src/main/AndroidManifest.xml:20-50`（36 行） |
| `ReadBookActivity`：`singleTask`、无 taskAffinity（默认包名）、无 `excludeFromRecents` | `mobile/android/legado/app/src/main/AndroidManifest.xml:49-61` |
| 启动：`Intent(ReadBookActivity).addFlags(FLAG_ACTIVITY_NEW_TASK)`；`singleTask` 本身强制 NEW_TASK 语义 → affinity 对不上 → 新建任务 | `LegadoBridge.kt:58-61` |
| 合并后的 manifest 只有 1 个 LAUNCHER，两个 Activity 都继承应用名「每日书单」 | `mobile/build/app/intermediates/merged_manifests/release/processReleaseManifest/AndroidManifest.xml:78, 85-137` |

### 0.3 排查出的其他问题（按严重度）

| # | 问题（用户会看到什么） | 证据 | 本版处理 |
|---|---|---|---|
| 1 | 本地书的听书、阅读生涯时长、书内全文搜索、自定义字体不生效（都在自带阅读器里） | `bookshelf_screen.dart:582-595`；`reader_screen.dart:1297-1338, 1940, 3620`；`reader_settings_sheet.dart:558-561` | 写进已知限制（待确认 2） |
| 2 | 「启用听书」开关点了没用 | `data_screen.dart:776-790`；`reader_screen.dart:644-658` | 修（AC5） |
| 3 | WebDAV「自动同步」开关点了没用 | `data_screen.dart:852-862`；`handlers_backup.rs:133, 316` | 先隐藏开关（AC5，待确认 3） |
| 5 | 书架「书籍详情」分组 / 来源永远空白（读 `group`、`source_name`，表里是 `group_name`、没有 `source_name`） | `bookshelf_screen.dart:428-432`；`bookshelf.rs:125, 325` | 修（AC5） |
| 6 | 书源「从剪贴板粘贴」空剪贴板没反应 | `sources_screen.dart:232-237` | 修（AC5） |
| 7 | 没有界面能切回自带阅读器（回滚只能手改偏好） | `bookshelf_screen.dart:23-28` | 加设置开关（待确认 4） |
| 8 | `door_state.download_progress` 只写不读 | `download_jobs.rs:494-505` | v3.11 队列接口替代；旧的写入顺手删（只此一处） |
| 9 | 没有内置书源，普通用户「在线书」入口是空的 | `sources_screen.dart:92, 224`；`handlers_sources.rs:320` | 不做，记录 |
| 10 | 废弃代码：`booklist_screen.dart`、`connect_screen.dart`、`quota_bar.dart`、`_shareText` | 见行号 | 只列不删（按仓库规则 20） |
| 11 | 4 个 Rust 测试长期 `#[ignore]`（需要网络 / 真实邮箱） | `macos.rs:391`、`mail.rs:1858`、`door.rs:979`、`zlib.rs:4221` | 记录 |

## 1. 替换规则同步到开源阅读（AC1）

### 1.1 数据流

```
设置 → 文字替换（SharedPreferences reader_replace_rules）
   └─ 书架点开本地书 _openLocalWithLegado(entry, format, filePath)
        └─ ReplaceRuleStore.load().rulesForBook(bookKey: filePath, title: title)
             └─ LegadoBridge.openBook(..., replaceRules: [ {name, pattern, replacement, isRegex, scopeTitle, scopeContent, enabled, order} ])
                  └─ Kotlin: 删掉 group='每日书单' 的旧规则 → 插入本次规则（scope 置空）→ 书的 useReplaceRule = true
```

### 1.2 Dart

- `mobile/lib/reader/replace_rules.dart`：加 `List<ReplaceRule> rulesForBook({required String bookKey, required String title})`：
  - 总开关 `enabled == false` → 返回空；
  - 每条：`enabled` 且 `scopeContent || scopeTitle`；
  - `scope` 非空 → `bookKey.contains(scope) || title.contains(scope)`；`excludeScope` 非空且命中 → 跳过；
  - 按 `order` 升序。
- `mobile/lib/reader/legado_channel.dart:26-41`：`openBook({path, fileName, title, author, progressPercent, List<Map<String, dynamic>>? replaceRules})`，
  `replaceRules` 非空时随参数一起 `invokeMethod`。
- `mobile/lib/screens/bookshelf_screen.dart:618-667`（`_openLocalWithLegado`）：传入上面算出的规则。

### 1.3 Kotlin（`LegadoBridge.kt`）

- `openBook` 读取 `call.argument<List<Map<String, Any?>>>("replaceRules")`，在 `ensureBook` 之后调 `syncReplaceRules(rules)`，然后
  `if (rules.isNotEmpty()) { book.setUseReplaceRule(true); appDb.bookDao.update(book) }`（EPUB 本地书也打开净化）。
- `syncReplaceRules(rules)`：
  ```kotlin
  val dao = appDb.replaceRuleDao()
  dao.delete(*dao.all.filter { it.group == "每日书单" }.toTypedArray())   // 只删 App 自己同步的
  rules.forEachIndexed { i, r ->
      dao.insert(ReplaceRule(
          id = 0, name = "每日书单 · " + (r["name"] ?: r["pattern"]), group = "每日书单",
          pattern = r["pattern"] as? String ?: "", replacement = r["replacement"] as? String ?: "",
          scope = null, excludeScope = null,
          scopeTitle = r["scopeTitle"] == true, scopeContent = r["scopeContent"] == true, scopeSource = false,
          isEnabled = r["enabled"] != false, isRegex = r["isRegex"] == true, order = i,
      ))
  }
  ```
  - 范围在 Dart 侧按书过滤好了，所以写进开源阅读时 `scope` / `excludeScope` 置空（开源阅读的 scope 匹配的是书名 / 来源名，对不上 App 的文件路径写法）。
  - 用户自己在开源阅读里加的规则 `group` 不是「每日书单」，不受影响。
  - 规则为空 → 只删不插，不碰书的开关。
- 线程：`openBook` 本来就在调用线程同步查 Room（`LegadoBridge.kt:73`），沿用。

### 1.4 验证

- 模拟器：设置里加规则「测试 → TEST」（全部书籍）→ 书架点开「测试书」TXT（开源阅读）→ 正文显示 TEST；删规则重开 → 恢复「测试」。
- 模拟器：加「仅本书生效」规则（作用范围填文件路径）→ 只有那本书变；其它书不变。
- 模拟器：规则里加正则去广告行 → 正文里广告行消失。

## 2. 广告屏蔽预设（AC2）

- `mobile/lib/screens/replace_rules_screen.dart`：AppBar 加一个按钮「添加广告屏蔽规则」（或空态里加一个按钮），点击后插入下面 4 条规则（可编辑、可单独关闭）：
  1. 查找 `本章未完[，,]?\s*请?点击下一页继续阅读`（正则）→ 替换为空
  2. 查找 `(天才一秒记住|请记住本书首发域名)[^\n]*`（正则）→ 替换为空
  3. 查找 `手机用户请(浏览|访问)[^\n]*`（正则）→ 替换为空
  4. 查找 `(https?://|www\.)\S+`（正则）→ 替换为空（网址行）
- 插入前若已有同名（备注名）规则则跳过，不重复添加。

## 3. 替换入口（AC3）

- 开源阅读阅读菜单已有 `fabReplaceRule` 与溢出菜单「替换管理」；模拟器上确认可见（`ReadBookActivity.kt:1075-1079` 的可见性逻辑）。
  若菜单默认不显示「替换」，把 `ReaderMenuItem.Replace` 加进默认菜单（`ReaderMenuConfig` 的默认值）。
- `settings_screen.dart:287-288` 副标题改为「把书里的广告行、乱码符号替换掉（本地书、在线书都生效）」；
  `replace_rules_screen.dart:230-234` 的说明同步。

## 4. 后台只有一个「每日书单」（AC4）

- `mobile/android/app/src/main/AndroidManifest.xml:36`：删掉 `android:taskAffinity=""`。
  - 效果：`MainActivity` 回到默认 affinity（= 包名），与 `ReadBookActivity` 一致；`NEW_TASK` 会匹配到已有任务，阅读页压在 Flutter 书架之上。
  - 副作用：从阅读页返回 → 回书架；划掉任务卡 → 阅读页一并结束；通知点击不再另起任务。应用内没有任何逻辑依赖空 affinity（全仓只有这一处设置）。
- 验证：模拟器打开本地书 → 按 Home → `adb shell dumpsys activity activities | grep -E "Task id|affinity|Hist"` 只有 1 个任务；
  `adb shell am start -n com.neo.dailybooks/.MainActivity` 不新建任务；阅读页按返回回书架。

## 5. 其他修复（AC5）

| 修什么 | 文件:行 | 怎么改 |
|---|---|---|
| 书架「书籍详情」分组 / 来源 | `bookshelf_screen.dart:428-432` | 分组读 `group_name`；来源按实际：`file_path` 非空 →「本地文件」，`source_id` 非空 →「在线书源」，否则「未下载」 |
| 「启用听书」开关 | `reader_screen.dart:644-658` | 读偏好 `tts_enabled`（`data_screen.dart:776-790` 写入的同一个键），关掉时不显示听书入口 |
| 剪贴板空提示 | `sources_screen.dart:232-237` | 空时 snack「剪贴板里没有内容」 |
| WebDAV 自动同步开关 | `data_screen.dart:852-862` | 隐藏该开关，原位置写「自动同步暂未实现」 |
| 阅读器退路开关（待确认 4） | `reader_prefs_screen.dart`（阅读体验分组） | 加 `SwitchListTile('本地书用开源阅读阅读')`，读写偏好 `reader.legado_embed`（默认 true） |
| 死字段 | `download_jobs.rs:494-505` | 删 `write_progress`（只此一处调用点），`download_progress` 不再写 |

## 6. 测试

### Flutter

- `replace_rules_test.dart` 补：`rulesForBook`（总开关关 / 单条关 / 全部书籍 / 文件路径命中 / 书名命中 / 排除范围 / 标题+正文开关 / 排序）。
- `legado_bridge_test.dart` 补：`openBook` 把 `replaceRules` 原样传给 MethodChannel；规则为空时不传。
- 新 `v312_replace_preset_test.dart`：「添加广告屏蔽规则」插入 4 条，再点不重复。
- 新 `v312_misc_fixes_test.dart`：书籍详情分组 / 来源；听书开关关闭时阅读页无听书入口；空剪贴板提示。
- `v312_task_affinity`：无法在 Dart 侧测，靠模拟器 + 读 manifest（在验收记录里贴 `dumpsys` 输出）。

### Rust

- `download_jobs.rs`：`write_progress` 删除后相关断言同步调整；其余不变。

### 模拟器验收

- 替换：设规则 → 开源阅读里正文变化 → 删规则恢复；「仅本书」规则；去广告规则。
- 阅读菜单能看到「替换」。
- 后台只有一个「每日书单」+ 返回键回书架。
- 书籍详情、听书开关、空剪贴板提示截图。

## 7. 文件清单

- `mobile/lib/reader/replace_rules.dart`、`legado_channel.dart`
- `mobile/lib/screens/bookshelf_screen.dart`、`replace_rules_screen.dart`、`settings_screen.dart`、`reader_screen.dart`、`data_screen.dart`、`sources_screen.dart`、`reader_prefs_screen.dart`（待确认 4）
- `mobile/android/app/src/main/AndroidManifest.xml`
- `mobile/android/app/src/main/kotlin/com/neo/dailybooks/LegadoBridge.kt`（+ `LegadoBridgeTest.kt` 映射函数单测，可选）
- `crates/dailybooks-service/src/download_jobs.rs`（删死写入）
- `mobile/test/`：`replace_rules_test.dart`、`legado_bridge_test.dart`、新 `v312_replace_preset_test.dart`、`v312_misc_fixes_test.dart`
- 文档：`docs/ship/2026-12-29-v312-*.md`、验收记录 `docs/ship/2026-12-29-v312-evidence/`、`CHANGELOG.md`、`README.md`

## 8. AC → 方案对应

| AC | 方案节 | 测试 / 证据 |
|---|---|---|
| AC1 | §1 | `replace_rules_test.dart`、`legado_bridge_test.dart` + 模拟器替换截图 |
| AC2 | §2 | `v312_replace_preset_test.dart` + 模拟器 |
| AC3 | §3 | 模拟器截图（阅读菜单里的替换入口） |
| AC4 | §4 | 模拟器 `dumpsys` 输出 + 返回键验证 |
| AC5 | §5 | `v312_misc_fixes_test.dart` + 模拟器截图 |
| AC6 | 文档 | CHANGELOG / README「已知限制」 |

## 9. 风险与回滚

- 同步规则写进开源阅读的数据库：只动 `group='每日书单'` 的行；回滚 = 回退代码，残留的「每日书单」规则组无害（可在开源阅读里删除）。
- 删 `taskAffinity=""`：若出现返回键行为异常，加回那一行即可回滚。
- 听书开关、WebDAV 开关：都是 UI 层小改。
- 模拟器到 Z-Library 被拦，与本版无关；本版新增验证全部在本地完成。

# v3.14 验收记录（2026-12-30）

- 基线：`main` @ `db9157a`（v3.13.0），v3.14 改动在工作区提交后打 tag `v3.14.0`。
- 环境：macOS 构建；Android 模拟器 `emulator-5554`（root adb）；arm64 release APK（99.1 MB）；
  测试机数据先用 `/tmp/v314_emulator_backup/` 备份（v3.13 状态）。
- 截图：`shots/`（按顺序编号）。

## 一、自动化测试

| 套件 | 命令 | 结果 |
|---|---|---|
| Flutter 全量 | `cd mobile && flutter test` | **441 passed, 0 failed**（新增 `v314_config_store_test` 8 例、`v314_epub_replace_test` 10 例、`v314_feed_stuck_test` 5 例） |
| Rust core | `cargo test -p dailybooks-core --lib` | **289 passed** |
| Rust store | `cargo test -p dailybooks-store --lib` + `--test bundle` | **46 + 4 passed** |
| Rust service | `cargo test -p dailybooks-service --lib` | **95 passed**（含新增 `zlib_sync::tests::attempt_and_finished_attempt_track_each_round`；既有 `download_jobs::tests::queue_skips_job_when_quota_used_up` 在并行全量偶发失败，单跑通过，非本次改动） |
| 静态检查 | `cd mobile && flutter analyze --no-pub` | 0 error（仅既有 info/warning） |

## 二、模拟器逐项验收（真实操作 + 截图）

### 1. EPUB 文字替换

**开源阅读路径**（`01-legado-animalfarm.jpg`）：
- 1984.epub（规则作用范围是文件路径）→ 开源阅读打开 → 目录里点「前言」→ 正文显示 `（ANIMALFARM）`（原文 `Animal Farm`）。
- 打开后落库核对：`replace_rules` 6 条 `group=每日书单`；书的 `durChapterIndex` 保留开源阅读里原来的第 5 节（58.4%），
  没被 App 书架的 11% 覆盖（改为只对 `durChapterIndex==0 && durChapterPos==0 && durChapterTime==0` 的未读书补进度）。

**自带阅读器路径**（`02-builtin-animalfarm.jpg`、`03-builtin-stopthink.jpg`）：
- 阅读体验里关掉「本地书用开源阅读阅读」→ 打开 1984.epub → 目录「前言」：`（ANIMALFARM）` 已替换（v3.13 之前自带路径因范围判定不含书名而不生效）。
- 书内搜索 `crimestop` 共 5 条（第 9 节 4 条 + 第 4 节 1 条大写 `Crimestop`）→ 跳到第 9 节翻页到命中：
  三处 `crimestop` 都显示为 `STOPTHINK`（`犯罪停止(STOPTHINK)`）；第 4 节的大写 `Crimestop` 按「普通查找区分大小写」不会命中（保存规则时已有提醒；第 4 节页面未单独翻到确认）。
- 书内搜索 `STOPTHINK` 显示「没搜到相关内容」——搜索仍按原文，见已知限制。

**跨标签替换**（`04-crossnode.jpg`）：
- 构造最小 EPUB（标题「跨节点测试」），正文 `<p>这里测<em>试跨</em>节点替换成功。</p>`，规则 `测试跨节点 → 已替换`、作用范围填书名「跨节点测试」。
- 自带阅读器打开显示：`这里已替换替换成功。` —— 同时验证：作用范围填书名（非文件路径）命中 + 排版前替换 + 跨 3 个文本节点整句匹配。

### 2. 开源阅读规则维护（DB 实测）

- 把 6 条 `group=每日书单` 改成 `group=每日书单,我的分组`（模拟用户把规则挪进别的分组），从 App 再开 1984：
  打开前 `select count(*), min([group]) from replace_rules where [group] like '%每日书单%'` = `6 | 每日书单,我的分组`；
  打开后 = `6 | 每日书单`（旧代码只删 `group == "每日书单"`，会变成 12 条重复规则）。
- 「手动净化规则」弹窗（`05-manual-dialog.jpg`）：把开源阅读 `manualReplaceRule` 置 true 后从书架点 1984 → 弹窗「是否关闭它并继续打开这本书？」；
  点「关闭并继续」→ 进入开源阅读阅读页，`manualReplaceRule` 变回 `false`。

### 3. 推荐页不转圈

- 自动化（`mobile/test/v314_feed_stuck_test.dart`，5 例全过）：
  1. 额度请求卡 60 秒 → 首屏卡片立刻出来；
  2. 连点 5 次推荐 → 只发 1 次 `zlib.quota`；
  3. 同步永远进行中 → 先出本地卡片，到 20 秒截止停止轮询，不再递归重开；
  4. 旧状态（`sync_done=true` + 旧 `last_at` + 本次 `attempt 3 / finished 2`）→ 不触发递归重拉；
  5. 首屏异常 → 转圈结束、显示错误、点重试可再拉。
- 模拟器（`09-feed-loaded.jpg`）：更新到 v3.14 后打开推荐页，直接显示「为你推荐」卡片列表，无转圈。

### 4. 设置配置文件

- 升级安装后首次启动即生成 `/data/data/com.neo.dailybooks/files/dailybooks-config.json`（`schema_version: 1`），
  包含 `settings`（主题 / 阅读配置 / 引擎设置 / 文字替换规则）、`legado`（开源阅读样式快照）、`meta.user_set`（哪些项是用户改过的）。
  密码 / 密钥类不在白名单内，导出文本里搜不到 `password`、`secret`。
- 迁移判定实测：首次生成时只有和默认值不同的项进了 `user_set`（`reader_page_turn=simulation`、`reader_palette_id=dark`、
  `reader_page_anim_speed=580`、`engine.tts_enabled`、`engine.zlib_hide_cbz` 等 7 项）；默认值 18 / 1.8 / serif 等未标记。
- 数据页（`06-data-config.jpg`）：「导出配置文件」→ 实际写入
  `/sdcard/Android/data/com.neo.dailybooks/files/dailybooks-config.json`（4159 字节，头几行是 `schema_version / settings`）。
- **自动读取实测**：删掉私有 `shared_prefs` 与私有配置文件（模拟新装）→ 重新打开 App → App 私有配置重新生成，
  `meta.migrated_from = external-file`，`reader.legado_embed = false`、字号 24、文字替换规则（含 `crimestop`）都从外部文件读回。
- 损坏文件：单测覆盖「非法 JSON → 改名 `dailybooks-config.json.corrupt-*.bak`，本机设置继续用，重新写出有效文件」。

### 5. App ↔ 开源阅读「谁最后改听谁的」

1. 把开源阅读 `readConfig.json` 第一项改成 `textSize=26, lineSpacingExtra=20, bgStr=#101020, pageAnim=0`（模拟用户在开源阅读里调过）。
2. 在 App「阅读体验」把正文字号设成 21（其余行距 / 字体 / 颜色没动）→ 配置里 `reader_font_size_pref=21.0`，`user_set.by=app`。
3. 从 App 打开 1984（走开源阅读）后读回 `readConfig.json`：
   `textSize=21`（App 明确改过的项推送成功），`lineSpacingExtra=20`、`bgStr=#101020`（App 没改过的默认值没有覆盖开源阅读），`pageAnim=2`（App 迁移来的翻页方式）。
4. 在开源阅读里用界面把字号从 21 加到 24 → 退出回到 App → 配置变成 `reader_font_size_pref=24.0`、`user_set.by=legado`（行距仍未动）。
5. 再从 App 重新打开 1984 → `readConfig.json` 仍是 `textSize=24, lineSpacingExtra=20, bgStr=#101020, pageAnim=2`（没有用 App 的 21 盖回去）。
- 截图：`08-reader-prefs.jpg`（改字号 21 且打开开源阅读开关）。

### 6. 听书语速统一

- 数据页（`07-data-tts-speed.jpg`）：显示「1.0 倍速」，滑杆范围 0.5–2.0。
- Rust：设置默认 `tts_rate=1.0`；保存时实测 `1.0→1.0`、`1.25→1.25`、`180→1.0`（旧词/分按 ÷180 折算）、`720→2.0`（夹紧上限）；
  引擎应用设置时按 `倍率 × 180` 换算成词/分给播放管理器。测试见 `handlers_tts.rs` 与 `crates/dailybooks-store/tests/bundle.rs`（默认值断言改为 1.0）。

### 7. 版本号

- 关于页显示「每日书单 App 3.14.0」（`10-about-314.jpg`）；`Cargo.toml`、`mobile/pubspec.yaml`（3.14.0+24）、`src-tauri/tauri.conf.json` 同步。

## 三、没验到 / 已知限制

- 推荐页只在模拟器上验证了「正常加载不转圈」；「额度卡 60 秒 / 同步 20 秒超时 / 连点单飞」由 5 个自动化用例覆盖，没在真实 Z-Library 慢网环境下复现。
- 数据页「导入配置文件」按钮（系统文件选择器选文件）没在模拟器点选验证；「导出 + 外部文件自动读取」已实测，导入逻辑由 8 个单测覆盖。
- 听书实际播放的 1.0 倍速听感没有逐档试听；只验证了设置读写的单位换算与页面显示。
- 重装后字体文件本身不在配置文件里（只记字体名），需要重新导入字体文件；未在本轮重测字体导入。
- 自带阅读器：跨标签替换只处理不含空白的普通规则；正则规则仍逐文本节点执行；书内搜索仍按原文，搜不到替换后的词。
- 开源阅读打开 EPUB 时会先转纯文本（行内标签去掉、段落换行变空格），带 HTML 实体 / 跨段落的规则可能不命中（保存规则时已有中文提醒）。
- 发版 CI 仍用调试签名，换正式签名前不要用自动更新覆盖安装；本轮未改签名配置。

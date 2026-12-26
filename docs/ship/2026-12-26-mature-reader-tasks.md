# Ship 任务清单：把「每日书单」做成成熟的阅读软件（v3.2 / v3.3）

> 用户 2026-12-26 的 8 条反馈。本文件按阶段推进，完成一条勾一条。
> 阶段 A 只读调研 → 故事 → 方案，交付后停；收到「按方案执行」才改代码。
> 2026-12-26 用户已批准执行，并追加要求：**成熟度对标开源阅读（Legado）**。

## 阶段 1 代码调研（只读）

- [x] 1.1 Z-Library「获取最新网址」卡死 + 登录 503：定位阻塞点与错误映射
- [x] 1.2 推荐页「换一批」→「继续加载」：现有分页与去重
- [x] 1.3 阅读器异形屏顶部安全区、翻页动效失灵（已复现：正文零 inset；只有点击没有滑动）
- [x] 1.4 底部胶囊栏选中高亮比例
- [x] 1.5 生涯成就：现有阅读会话 / 统计 / 书价 / 字数数据
- [x] 1.6 「越推越懂我」：口味反馈与推荐闭环
- [x] 1.7 开源阅读（Legado）功能对齐差距 + 「以 Legado 为底」的可行性

## 阶段 2 故事

- [x] 2.1 `docs/ship/2026-12-26-mature-reader-story.md`：验收标准 AC1–AC20（分 4 批）

## 检查点 1

- [x] 3.1 用户确认故事与拆分（2026-12-26：路线选 Flutter 补齐（权重 0/1/0 复算仍为 Flutter）；节约金额按豆瓣定价；推荐页不要按钮、下滑自动继续加载；阅读生涯放「我的」；外观参照多看阅读）

## 阶段 3 方案

- [x] 4.1 `docs/ship/2026-12-26-mature-reader-design.md`：数据结构 / 接口 / 前端 / 测试 / 文件清单

## 检查点 2

- [x] 5.1 用户确认方案（2026-12-26：「按方案执行」）

## 阶段 4 实现（按批准的子批次）

- [x] 6.1 批次 A：卡死 / 503 / 换一批改继续加载 / 阅读器安全区与动效 / 胶囊栏（v3.1.1 已发版）
  - [x] A1 FFI 移到后台 isolate（`mobile/lib/rust/native_bridge.dart`）
  - [x] A2 探测总预算 25 秒 + 5 秒单域名 + 地址缓存 / `force`（`door.rs`、`handlers_net.rs`）
  - [x] A3 503/403 → 人机验证提示 + 自动换入口重试一次（`zlib.rs`、`handlers_net.rs`、`zlib_screen.dart`）
  - [x] A4 `feed.start/next/reset`（`crates/dailybooks-service/src/feed.rs`）+ 推荐页无按钮自动加载
  - [x] A5 阅读器挖孔/刘海安全区（`reader_screen.dart`、`styles.xml`）
  - [x] A6 翻页：不透明页、左右滑动、动画排队、preserve、320ms 缓动、方向（`page_turn.dart`）
  - [x] A6b 多看阅读式页脚（时间 + 页码/百分比）、章节标题居中
  - [x] A7 胶囊栏改版（高亮占满整格、图标 24、字号 11）+ 列表底部留白
  - [x] A 批次模拟器截图验收（`docs/ship/2026-12-26-mature-reader-evidence/`）
- [x] 6.2 批次 B：生涯成就（时长 / 字数 / 书籍量 / 节约金额）+ 用户追加的四条（设置拉到底、检测更新与 Star、Z-Library 输入框、大模型输入框、搜索 503 自动换入口）（v3.2.0 已发版）
  - [x] B1 数据结构：`bookshelf.word_count/price/price_source`、`reading_sessions.words/percent_start/percent_end`、`achievements` 表（`schema.rs`）
  - [x] B2 统计与徽章：`lifetime()`、17 枚徽章、会话字数折算、旧书字数补算（`bookshelf.rs`、`handlers_bookshelf.rs`）
  - [x] B3 阅读生涯页 + 书架小卡片（`achievements_screen.dart`、`bookshelf_screen.dart`）
  - [x] B4 书价：下载加入书架时带豆瓣/当当价；「补全书价」（`book_detail_screen.dart`、`bookshelf.fill_price`）
  - [x] B5 设置页底部留白 + 「更新与支持」分组：检测更新（GitHub 最新版本）、给作者点个 Star（`settings_screen.dart`、`app.check_update`）
  - [x] B6 输入框浮动标签压边框修复（`zlib_screen.dart`、`llm_screen.dart`）
  - [x] B7 搜索遇到 403/503 自动换入口重试一次（`handlers_net.rs` `zlib_search`）
  - [x] B 批次模拟器截图验收（`docs/ship/2026-12-26-mature-reader-evidence/shots/12-…20-…png`）
- [x] 6.2b Z-Library 503 根治：解「Checking your browser」算力挑战 + 保住 eapi 官方域名列表（v3.2.1 已发版）
- [ ] 6.3 批次 C：推荐闭环（越推越懂我）
- [ ] 6.4 批次 D：开源阅读功能对齐（按批准的清单）

## 阶段 5 验收

- [ ] 7.1 每条 AC 的测试或截图证据（批次 A、B 已完成：模拟器截图 + Rust/Flutter 单测；C/D 待做）

## 阶段 9 收尾

- [x] 8.1 批次 A 版本号 3.1.1、CHANGELOG、README 截图、发版（2026-12-26）
- [x] 8.2 批次 B 版本号 3.2.0、CHANGELOG、README 截图、发版（2026-12-26）
- [x] 8.3 v3.2.1 热修：Z-Library 503（2026-12-26）

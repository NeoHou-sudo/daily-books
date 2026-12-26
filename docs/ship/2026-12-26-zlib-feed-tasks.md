# v3.3 批次 A 任务清单：Z-Library 抓取 → 推荐页有书 → 授权与过滤

> 故事：`docs/ship/2026-12-26-zlib-feed-story.md`（检查点 1 已确认）
> 方案：`docs/ship/2026-12-26-zlib-feed-design.md`

## 阶段 1 代码调研（只读）

- [x] 1.1 推荐页空白原因（`feed.rs` 数据源 / 手机端无写入方 / 豆瓣死循环）
- [x] 1.2 Z-Library 公开推荐数据源实测（首页种子 id、`/papi/book/recommended/mosaic/30`、`/popular`）
- [x] 1.3 个人书库 / 下载历史入口与登录判定（需真实账号，结构未实测）
- [x] 1.4 线程模型核对（Dart 单 isolate 串行；Rust dispatch 同步 → 必须 `thread::spawn`）
- [x] 1.5 现有成人过滤（`taxonomy::ADULT_WORDS`）与推荐算法调用点
- [x] 1.6 设置白名单、备份导出白名单、`door_state` 快照结构
- [x] 1.7 2.1.x 分支（另一份检出）的简介 + 短评、下载后台化实现

## 阶段 2 故事

- [x] 2.1 `docs/ship/2026-12-26-zlib-feed-story.md`：目标 + AC1–AC9 + 不做 + 边界 + Q1–Q7

## 检查点 1

- [x] 3.1 用户确认故事（Q1 三开关；Q2 首次登录弹一次；Q3 中文优先中英文都显示；Q4 关键词表 + CBZ 开关；Q5 推荐页显示额度、剩 2 本提醒；Q6 第二批 7 项全做；Q7 Z-Recommend 板块）

## 阶段 3 方案

- [x] 4.1 `docs/ship/2026-12-26-zlib-feed-design.md`：时序 / 数据落点 / 接口 / 抓取 / 同步线程 / 推荐流 / 前端 / 过滤 / 测试 / AC 覆盖 / 文件清单 / 风险

## 检查点 2

- [x] 5.1 用户确认方案（§15 的 5 个拍板点已由用户选定：三开关默认开 / 记录搜索词真记 / 30 页 3 分钟封顶 / CBZ 默认关 / 豆瓣简介短评并入本批）

## 阶段 4 实现（仅在用户说「按方案执行」后）

- [x] 6.1 抓取层：`zlib.rs` JSON 通道 + 4 个抓取函数 + 2 个解析器 + 测试
- [x] 6.2 核心：`taxonomy` 英文词表 + `is_adult_title`；`BuildOptions.hide_adult`；6 个设置键；`search_history` 表与 store 函数
- [x] 6.3 同步线程：`zlib_sync.rs` + `AppService.zlib_sync` + `zlib.sync` / `zlib.sync_status`
- [x] 6.4 推荐流：`Phase::Online`、起点规则、中文优先、过滤、剔除已拥有
- [x] 6.5 隐私：`privacy.clear_history`；`zlib.logout` 清除；`zlib.search` 过滤与搜索词
- [x] 6.6 前端：推荐页自动同步 / 额度条 / 段落标题 / 空状态；`home_shell` `_feedKey`；Z-Library 页首次弹窗与授权与隐私卡片；卡片来源标识
- [x] 6.7 版本号 3.3.0、CHANGELOG、API 文档

## 阶段 5 验收

- [x] 7.1 Rust 单测（测试 1–23）：core 256 / net 121 / store 81 / service 41 + 派发 9 + 流程 14 + v3.3 集成 7 全部通过
- [x] 7.2 Flutter 单测（测试 24–28）：128 项通过
- [x] 7.3 实机（模拟器）截图：公开推荐、授权与隐私开关（含持久化）、清除历史；**登录弹窗 / 为你推荐 / 过滤 / 退出登录需真实账号，未实机验证**（见 `docs/ship/2026-12-26-zlib-feed-evidence/README.md`）
- [ ] 7.4 真机核对：个人书库 / 下载历史页面结构（需真实账号）—— 只用模拟服务器验证了登录→书库→下载历史全链路

## 阶段 6–8 校验与评审

- [x] 8.1 只读校验：AC 全覆盖 / 不越界 / 无密钥泄漏（Rust + Flutter 两轮只读审查，真实缺陷已修）
- [x] 8.2 代码质量评审（Rust 审查 6 条：4 条修、2 条核对后不成立；Flutter 审查 3 条：2 条修、1 条为旧引擎边界保持原样）

## 阶段 9 收尾

- [x] 9.1 提交、推送、打 tag、发版；README 嵌验收截图；任务清单勾选
- [x] 9.2 批次 B（阅读/听书 7 项）与批次 C（2.1.x 对齐）：用户「把所有批次都完成」后同批完成，随 v3.3.0 一起发版

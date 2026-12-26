# Daily Books v3 开发计划（重建版）

> 依据 2026-12-25 远端工作区汇总重建。原汇总写「总计 32」，按各阶段任务数逐项展开为
> 3 + 4 + 3 + 7 + 9 + 6 + 3 = **35** 个任务（原表各阶段相加即 35）。编号规则：`阶段.序号`。

## 阶段 0：骨架（3）

- [ ] 0.1 **Rust Workspace**：根 `Cargo.toml`、crates 布局、共享依赖、`rust-toolchain.toml`
- [ ] 0.2 **数据库**：`dailybooks-store` SQLite schema（含 v3 新增表）、迁移、加密密钥、设置读写
- [ ] 0.3 **配置**：跨平台数据目录、默认设置、可写设置白名单

## 阶段 A：核心算法（4）— `dailybooks-core`

- [ ] A.1 **taxonomy**：分类规则、归一化、过滤词、家族权重、作者提示
- [ ] A.2 **tags**：6 维度 40+ 标签规则、兜底策略、最多 10 个标签
- [ ] A.3 **taste**：Beta Thompson Sampling、先验、更新、衰减、综合分
- [ ] A.4 **catalog**：快照导入去重、标签/格式聚合、分页检索、统计

## 阶段 B：推荐引擎（3）— `dailybooks-core`

- [ ] B.1 **candidates**：Z-推荐 / Z-热门 / 定向搜索 / 豆瓣候选、豆瓣 HTML 解析
- [ ] B.2 **quota/choose**：家族配额 + 探索位、豆瓣限流、轮换惩罚、跨家族补满
- [ ] B.3 **recommender**：候选池、生成/今日/换一批/补位/历史、口味打分、推荐理由

## 阶段 C：网络服务（7）— `dailybooks-net` / `store` / `scraper` / `tts`

- [ ] C.1 **Z-Library**：入口发现（eapi/mirror/mail 缓存）、登录、额度、搜索、下载、格式优先级
- [ ] C.2 **LLM**：OpenAI 兼容 + Anthropic、provider CRUD、测试、批量推荐语
- [ ] C.3 **邮件/豆瓣**：SMTP 发 Magic Email + IMAP 收入口；豆瓣榜单抓取解析；多源评分（豆瓣/起点/QQ/Z-Lib）
- [ ] C.4 **书源规则引擎**：JSON 声明式规则（CSS + 正则 + JSON），搜索/详情/目录/正文，编码与缓存，可选 JS 扩展
- [ ] C.5 **书架/进度**：分组/筛选/排序/批量、阅读进度与会话、统计
- [ ] C.6 **TTS**：平台原生引擎（macOS AVSpeech / Win SAPI / Linux）、播放队列与状态机
- [ ] C.7 **WebDAV/本地备份**：`.dailybooks-backup.zip`、7 天保留、WebDAV 上传/下载/列目录

## 阶段 D：桌面端（9）— Tauri 2 + `desktop/`

- [ ] D.1 **Tauri 壳**：配置、统一 `api` 命令、状态管理
- [ ] D.2 **今日书单页**
- [ ] D.3 **书库目录页**
- [ ] D.4 **书架页**
- [ ] D.5 **阅读器**：EPUB.js + PDF.js + TXT 自绘分页 + 书源在线章节 + 进度保存
- [ ] D.6 **书源管理页**：列表/导入/编辑/校验/启停/在线搜索
- [ ] D.7 **设置页**：Z-Library / LLM / 邮箱 / 下载 / 推荐 / 阅读 / TTS / WebDAV / 备份
- [ ] D.8 **托盘保活**：关闭隐藏、托盘菜单、自动备份
- [ ] D.9 **前端桥接与打包**：静态资源、epub.js/pdf.js 本地化、开发 mock 模式

## 阶段 E：安卓端（6）— Flutter + Rust `.so`

- [ ] E.1 **Rust `.so`**：`dailybooks-ffi` C ABI、NDK 构建脚本、host 目标自测
- [ ] E.2 **Flutter 集成**：Dart FFI 桥、初始化数据库、方法分发
- [ ] E.3 **设置页**：TTS、WebDAV、备份/恢复
- [ ] E.4 **阅读器/TTS**：TXT 分页、章节阅读、`flutter_tts` 工具栏与后台播放
- [ ] E.5 **书架/书源**：书架管理页、书源管理与在线搜索
- [ ] E.6 **数据兼容**：v2 离线 bundle 导入映射到新存储

## 阶段 F：收尾（3）

- [ ] F.1 **图标**：应用图标（桌面 icon.png/ico/icns、安卓 mipmap）
- [ ] F.2 **CI/CD**：Rust/桌面 workflow、安卓构建加 Rust NDK 步骤
- [ ] F.3 **文档**：README、CHANGELOG、docs/DESIGN.md、docs/PLAN.md、docs/API.md（v3）

## 验证门槛

1. `cargo test --workspace` 全绿；核心算法行为与 `backend/tests/` 旧用例一致。
2. `cargo check -p dailybooks-desktop` 通过（Tauri 后端）。
3. 桌面端可启动并完成：书单 → 书架 → 打开阅读器 → TTS 控制条（无 TTS/无书源时优雅降级）。
4. 书源引擎对本地 fixture 页面（搜索/目录/正文/分页/GBK）测试通过。
5. 备份 zip 可生成、可恢复；WebDAV 对本地 mock server 上传/下载通过。
6. 安卓：本机无法编 APK 时，必须如实标注；Rust FFI 在 host 上跑通方法分发测试。

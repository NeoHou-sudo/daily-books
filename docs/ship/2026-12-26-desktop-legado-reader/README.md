# 桌面端验收记录：开源阅读样式书架与阅读器

日期：2026-12-26
环境：桌面静态前端 `desktop/`，浏览器演示模式（`index.html?mock=1`），Playwright Chromium 1280×900

## 本次验了什么

| # | 验收点 | 结果 | 截图 |
|---|---|---|---|
| 1 | 书架改成开源阅读样式（网格：3:4 封面 + 书名 + 进度；列表模式） | 通过 | `shots/01-shelf-grid.png`、`shots/02-shelf-list.png` |
| 2 | 阅读器点中间出菜单（顶部返回 / 书名 / 更多；底部 目录 / 进度 / 听书 / 夜间 / 设置） | 通过 | `shots/03-reader-menu.png` |
| 3 | 阅读设置（字号 / 行距 / 段距 / 页边距 / 首行缩进 / 对齐 / 背景 / 文字颜色 / 亮度 / 翻页方式 / 自动阅读 / 书签） | 通过 | `shots/04-reader-settings.png` |
| 4 | 目录面板（搜索框、章节列表、当前章高亮） | 通过 | `shots/05-reader-toc.png` |
| 5 | 进度面板（位置 / 全书进度 / 本次阅读时长） | 通过 | `shots/06-reader-progress.png` |
| 6 | 书签添加与列表 | 通过 | — |
| 7 | 六条路由（书架网格 / 书架列表 / 阅读 TXT / 阅读在线 / 阅读空态 / 书架空搜索）无报错 | 通过 | — |
| 8 | 在线章节「下一章」能切到第 2 章 | 通过 | — |

## 验证命令与结果

- `node --check desktop/app.js desktop/lib/*.js desktop/pages/*.js`：全部通过。
- `python3 /tmp/dailybooks-verify/regression.py`：6 条路由全部 `[OK]`，`ALL CLEAN`。
- `python3 /tmp/dailybooks-verify/reader_full.py`：菜单 / 设置 / 目录 / 进度 / 书签均正常，`ERRORS (none)`。
- `python3 /tmp/dailybooks-verify/pageturn_anim.py`：无报错。
- `python3 /tmp/dailybooks-verify/toc_active2.py`：打开目录时第 1 章高亮；点第 2 章后再开目录，第 2 章高亮。

## 验收时补修的问题

- **目录当前章高亮**：本地 TXT 的目录项原来是写死不高亮的。补了
  `getCurrentChapterIndex()`（`desktop/lib/reader.js`）并在 `desktop/pages/reader.js` 的目录里用上。
  跳到某章时该章常从页中间开始，所以「跳转后以目标章为准」，普通翻页按当前页起始位置算。
- 桌面端版本号显示从 `v3.0.0` 改为 `v3.1.0`（`app.js` / `index.html` / `mock.js`）。

## 没验到 / 需要注意

- EPUB、PDF 阅读与在线章节的界面，这次只跑了路由无报错，没有逐项重新截图。
- 桌面端仍不提供安装包（源码运行 `cargo tauri dev`）。
- 浏览器演示模式用的是假数据，不代表真实书库效果。

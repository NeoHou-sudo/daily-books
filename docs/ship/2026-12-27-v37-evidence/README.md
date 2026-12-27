# v3.7 验收记录（2026-12-27）

验收环境：安卓 14 模拟器（1080×2400，系统深色主题开着），装的是 3.7.0 正式包（`flutter build apk --release`）。
截图都在 `shots/` 里。

## 按验收标准逐条对照

| AC | 结果 | 证据 |
|---|---|---|
| AC1 线上书库详情直接下载 | 通过 | `30-catalog-detail.jpg` 详情弹窗里有「下载」；`31-download-start.jpg` 正在下载；`32-download-done.jpg` 提示「已下载并加入书架：《安定此心:我当精神科医生的12000天》」；`33-shelf.jpg` 书架多出这本书（共 5 本），额度 5 → 4 |
| AC2 搜索框占满 + 额度悬浮条 | 通过 | `39-feed-search-quota.jpg`：搜索框占满整行；「还剩 4 本」变成右侧悬浮的浮条 |
| AC3 进入推荐页刷新额度 | 通过 | 把本地同步时间改成过期后进推荐页 → App 自动同步并联网刷新额度，数据库 `zlib_quota.checked_at` 从 15:41:01 变成 20:06:54（UTC），浮条随即显示「还剩 0 本」并用红色（`43-feed-quota-refreshed.jpg`）。单元测试 `feed_sync_test.dart` 新增 2 条（刷新成功用新数、刷新失败保留缓存） |
| AC4 翻页动画跟随设置 | 通过 | 设置页 `07-settings-page-turn.jpg` / `08-settings-disabled.jpg`：EPUB 只置灰「上下滚动」，「仿真 / 覆盖」可选；录屏抽帧：`anim-simulation.jpg`（页面变窄侧立再展开 = 3D 翻页）、`anim-swipe.jpg`（旧页左滑、新页从右进）、`anim-cover.jpg`（新页从右盖上来） |
| AC5 深色自适应 | 通过 | 系统深色下打开《1984》：`02-epub-cover.jpg`、`12-toc-jump.jpg` 黑底浅字；PDF `24-pdf-open.jpg` 白底反色成黑底；设置页背景色第一个是「跟随系统」 |
| AC6 EPUB 首屏封面 | 通过 | `02-epub-cover.jpg`：第一屏就是《1984》真封皮，不裂图 |
| AC7 EPUB 目录显示与跳转 | 通过 | `04-epub-toc.jpg` 目录列出前言 / 第一部 / 第1节…；`12-toc-jump.jpg` 点「第1节」跳到对应章节 |
| AC8 EPUB/PDF 进度条拖动 | 通过 | `19-progress-drag.jpg` 第 118/179 页 → 拖到 61% → `20-progress-jumped.jpg` 第 110/179 页 |
| AC9 MOBI / AZW3 能打开 | 部分通过（见下） | `27-mobi-picker.jpg` 文件选择器能选 .mobi；`37-mobi-open.jpg` 公版《Alice》MOBI 打开成功（深色底、正文、页脚 1/138）；`38-mobi-page2.jpg` 翻到第 2 页（`<mbp:pagebreak>` 渲染成分隔线）。KF8 专用 / DRM 加密文件**没有实测**（手头没有 KF8 专用样例），代码里会返回中文提示 |
| AC10 PDF 重排 | 通过 | `24-pdf-open.jpg` 原版式 → `26-pdf-reflow.jpg` 重排后按段落上下滚动 |
| AC11 推荐更准 | 通过 | 重新同步后书单（数据库 `booklists`）：无限流惊悚 5 本（`我在无限游戏里封神`、`无限流玩家退休以后`、`地球上线`、`欢迎进入梦魇直播间`、`尸人说梦`）、男频网文 1、悬疑 1、历史 1、心理 1、文学 1，不再是清一色官场；推荐页截图 `42-feed-new-pool.jpg`。单元测试 `recommender::tests::build_search_candidates_uses_bracket_type_tag` |
| AC12 提示文案与实际格式一致 | 通过 | `handlers_bookshelf.rs` 错误文案改为「支持 epub / pdf / txt / mobi / azw3」；导入选择器、阅读页都放开这些格式 |

## 测试

- `cargo test --workspace`：全部通过（含 `mobi_convert` 7 条、`recommender` 新增 1 条）。
- `flutter test`：296 条全部通过。
- `flutter analyze`：0 error、0 warning（剩下的都是仓库里原有的 info 级提示，比如 `print` 用法）。

## 没做完 / 做不到的

- **简繁转换**没有做（需要一份完整的简繁字对照表）。
- **KF8 专用 AZW3** 不能读：会提示「正文为空（可能是只含 KF8 的版本），暂不支持」；带 MOBI 6 正文的 AZW3 / MOBI 可以读。
- 扫描版 PDF 没有文字层，重排出来是空的。
- 「仿真」在 EPUB / PDF 上是 3D 整页翻（不是 TXT 那种纸页折角）。
- 只在一台模拟器（安卓 14，WebView 113）上验过，没在真机上验。
- 额度说明：验证时 App 内下载了 2 本（《1984》《安定此心》）。刷新额度时显示今天已用满 10 本，Z-Library 下载记录在 19:57→20:03 之间多了 6 条，除《安定此心》外的几条不是这台模拟器下的，来源看不到；额度会在 21:00 UTC（北京时间次日 05:00）重置。

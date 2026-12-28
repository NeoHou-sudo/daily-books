# v3.9 验收记录：开源阅读（Legado）整包嵌入

基线：`main` @ `67fdfd2`（v3.8.0 之后的 v3.10 提交已先合入）
验收设备：安卓模拟器 `emulator-5554`（1080×2400，深色主题）。验收包为 `v39-ocr` 分支（v3.9 + OCR + v3.10）的 release 包，**98.8 MB**（18:27 重打包（加了 R8 保留规则）；比 v3.9 验收包 66.9 MB 大约大 32 MB，主要是 ML Kit 中文识别原生库与内置模型，三个 ABI（arm64-v8a / armeabi-v7a / x86_64）合计约 30 MB；本包已重建 Rust 库）。

- 引擎测试：v3.9 没改 Rust 代码；合入 main（含 v3.10 的 Rust 改动）后 `cargo test --workspace` 通过 756 条、失败 0 条（4 条按设计忽略）。
- 界面测试（v3.9 工作区）：`flutter test` 通过 325 条、失败 0 条（含新增 `legado_bridge_test.dart`：本地书走桥接 / 在线书走自带）。
- 截图：本目录 `shots/`，全部来自模拟器实机截屏（缩放为 360×800 JPEG）。

## 逐条对照

| AC | 结果 | 证据（截图 / 测试） | 说明 / 没做到的 |
|---|---|---|---|
| AC1 本地书走开源阅读 | 通过（TXT / EPUB / PDF；MOBI 仅导入） | `shots/01-shelf-under-legado-app.jpg`（书架在开源阅读的 Application 下正常）、`shots/02-txt-reader.jpg`（测试书 TXT → 开源阅读原生阅读器「第4章 测试章节4」）、`shots/03-txt-page2.jpg`（翻页到 2/5）、`shots/04-epub-1984-reader.jpg`（1984 EPUB → 开源阅读「第5节」）、`shots/12-pdf-open.jpg`（test-reflow PDF 整页图片）、`shots/15-pdf-duopage-open.jpg`（10 页 PDF）、`shots/18-mobi-import-merged.jpg`（Alice.mobi 导入时解析出书名/作者，与已有同名 EPUB 合并） | **MOBI 正文没单独打开验证**：导入后与同名 EPUB 合并成一条记录，打开的是 EPUB 文件。**AZW3（KF8）没有测试文件**（本机没有 Calibre / kindlegen），没验。PDF 在开源阅读里是整页图片（不是可重排文字）。 |
| AC2 翻页动画与排版由开源阅读提供 | 通过 | `shots/07-style-dialog-jf-anim.jpg`（界面面板：字号/字距/行距/段距滑杆 + 翻页方式 Cover / Slide / Simulation / Scroll / None / E-Ink）、`shots/10-anim-simulation-selected.jpg`（选中 Simulation）、`shots/11-anim-simulation-mid-swipe.jpg`（TXT 仿真卷曲拖动中）、`shots/17-epub-simulation-mid-swipe.jpg`（EPUB 仿真卷曲拖动中）、`shots/16-pdf-simulation-mid-swipe.jpg`（PDF 仿真卷曲拖动中）、`shots/06-reader-settings-sheet.jpg`（开源阅读新版设置面板：屏幕与系统栏 / 页面排版 / 翻页与按键 / 手势与划词） | 六种翻页方式里只对「仿真」做了拖到一半的截图；其余五种（覆盖 / 滑动 / 滚动 / 无 / 墨水屏）只确认选项存在，没有逐一截图。 |
| AC3 简繁转换可用 | 通过 | `shots/08-jf-chooser.jpg`（「简/繁」弹出：Off / Traditional to Simplified / Simplified to Traditional）、`shots/09-jf-traditional.jpg`（选「简→繁」后正文立刻变成「第4章 測試章節4…這是用於驗證閱讀器分頁、翻頁動畫與目錄的正文內容」） | 测的是简体 TXT → 繁体；`shots/20-jf-restored-off.jpg`（切回 Off 后正文恢复简体）。PDF 位图无变化（预期）。 |
| AC4 KF8 专用 AZW3 能打开 | **无法测** | 无 | 本机没有 AZW3 / KF8 测试文件，也没装 Calibre / kindlegen 来转换。开源阅读自带 KF8 解析器（`modules:book` 里 `mobi` 解析含 KF8），但没有实测证据，不宣称通过。 |
| AC5 扫描版 PDF 可识别后重排 | 通过 | `shots/21-ocr-menu.jpg`（长按 `scan_sample` 弹出「OCR 重排」菜单）、`shots/22-ocr-progress.jpg`（进度对话框「OCR 重排 / 正在准备识别…」+ 进度条 + 取消）、`shots/23-ocr-reader-reflowed.jpg`（识别完自动用开源阅读打开：第1章(1)「第一回扫描测试 / 这是一份没有文字层的扫描版文档…」重排成可读文字）、`shots/24-ocr-reopen-cached.jpg`（返回书架再点一次「OCR 重排」，约 1.4 秒重新打开，走缓存）；缓存目录 `…/app_flutter/ocr/<hash>/pages/` 里 5 页 `0.txt`–`4.txt` 都在；`mobile/test/ocr_channel_test.dart` 9 条 | 测试件 `scan_sample.pdf` 是 5 页纯图片无文字层的 PDF。**抽样对照原页**（`/tmp/ocr_fixture/p0.jpg`–`p4.jpg`）：第 1 页 64 字里认对 61 字（约 95%，错 3 处：测→測、来→來、页码 1→]）；第 4 页文字与数字全部认对（标点宽度由全角变半角）。识别是「顺序识别 + 断点续跑（取消后已识别页保留），没做后台预取 N+1/N+2」。**踩过一个坑并已修复**：release 包默认开 R8，把 ML Kit 组件注册器（`TextRegistrar` 等）的默认构造器当无用代码删了 → 注册器实例化失败被静默跳过 → `TextRecognition.getClient()` 返回 null → OCR 线程空指针崩溃；在 `mobile/android/app/proguard-rules.pro` 加 `-keep class * implements com.google.firebase.components.ComponentRegistrar { public <init>(); }` 后重打包，模拟器实测通过。 |
| AC6 阅读进度双向同步 | 通过 | `shots/13-shelf-progress-synced.jpg`（读完测试书返回书架：已读 75%）、`shots/14-shelf-after-back.jpg`；`shots/04-epub-1984-reader.jpg`（1984 书架 60% → 打开后定位到第 5 节 index 18） | **首次打开一本全新的书带不过去进度**：开源阅读要先解析完才知道总章节数，桥接层拿不到 `totalChapterNum`；第二次起就按章节定位。返回时走 `bookshelf.progress` 写库（`bookshelf.update` 不认进度字段）。 |
| AC7 在线书继续用自带阅读器 | 通过（逻辑 + 单测） | `mobile/test/legado_bridge_test.dart`（在线书走自带、本地书走桥接、开关关掉回退自带） | 模拟器当前网络访问 Z-Library 被拦，没能在模拟器上打开一本在线书点进阅读器（v3.8 已验过同一路径，本次未改在线分支）。 |
| AC8 协议合规 | 通过 | `NOTICE`（仓库地址 `LegadoTeam/legado`、提交号 `0474e7f9336f51275e99b33ec38bd670529f4554`、GPL-3.0、源码位置 `mobile/android/legado/`、上游改动清单 1–6）；`LICENSE` 为 GPL-3.0 全文 | ML Kit 声明已补（见 `NOTICE` 二：依赖 `com.google.mlkit:text-recognition-chinese:16.0.1`，预编译二进制、离线中文模型内置，受 ML Kit 服务条款约束，非 GPL 兼容自由软件，本仓库不改其源码）。 |
| AC9 验收 | 通过 | 本文件 + `shots/`；`LegadoBridgeTest.kt`（Book 行写入、进度换算）；`flutter test` 全过 | Kotlin 单测在本次验收里没有单独跑（本机 Gradle 测试任务需要 JDK 21，且磁盘很紧）；桥接行为靠模拟器实测覆盖。 |

## 没做 / 没验到的（如实列出）

1. ~~OCR 重排（AC5）在模拟器上失败~~ —— 已修复：原因是 release 包的 R8 删掉了 ML Kit 组件注册器的默认构造器（详见 AC5 行）。修复后模拟器实测通过。
2. **AZW3 / KF8 没验**（没有测试文件）。
3. **MOBI 只验到导入解析**，没打开正文。
4. **首次打开全新书带不过进度**（见 AC6）。
5. **在线书在模拟器上没打开验证**（网络被拦），只有单测。
6. **真机没装过**（用户说真机验证等他有空；模拟器是 arm64，不是 x86 镜像）。
7. 安装包 98.8 MB（`v39-ocr` 分支 release 包），比 v3.9 验收包 66.9 MB 大约大了 32 MB，主要是 ML Kit 中文识别原生库与内置模型（三个 ABI 合计约 30 MB；本包已重建 Rust 库）。

## 已知代价（方案里已确认）

- `minSdk` 24 → **26**（Android 8.0 以下装不上）。
- 构建需要 **JDK 21**，Gradle 9.9.4 / AGP 9.5.3 / Kotlin 2.4.21。

## 回滚

- 本地书回退自带阅读器：把偏好项 `reader.legado_embed` 设为 `false`（默认开）。
- 整包回退：`git revert` v3.9 那一个提交即可回到 v3.8 的状态。

# v3.12 验收记录：文字替换 / 广告屏蔽对本地书生效 + 替换入口 + 后台单任务 + 杂项修复

日期：2026-12-29　提交：`9de5d44`　模拟器：Android 13（arm64，1080×2400，360dp 宽）
截图在 `shots/`（360×800 JPEG，原图 1080×2400）。

说明：v3.12 的代码是在 v3.11（`a901bd4`）之后开发的，验收时装的是 **v3.12 的安装包**（同时包含 v3.11 的改动）。
v3.11 的验收记录见 `../2026-12-29-v311-evidence/`。

## 逐条结果

| AC | 结果 | 证据 |
|---|---|---|
| AC1 文字替换对本地书生效 | **通过** | 模拟器：导入测试书《替换测试》（TXT），「文字替换」里有「测试 → T」和 4 条广告屏蔽规则时，用开源阅读打开——正文变成「T T T，这里是正文第一段。」，广告行「本章未完，请点击下一页继续阅读」「天才一秒记住本站地址…」和网址行都被删掉——`shots/14-reader-master-on-replaced.jpg`、`shots/27-final-reader-replaced.jpg`；**总开关关掉后**再打开，正文恢复原文（「测试 测试 测试…」+ 广告行都在）——`shots/13-reader-master-off-original.jpg`；再打开总开关，同一进程里不用重启 App 也立刻生效——`shots/14-reader-master-on-replaced.jpg`；**仅本书生效**：把一条「正文 → 正文X」规则限定到《替换测试》后，《替换测试》正文变成「正文X」——`shots/16-reader-scoped-rule-applies.jpg`，同一时间打开《测试书》正文仍是「正文内容」——`shots/17-reader-scoped-rule-excluded.jpg` |
| AC2 广告屏蔽预设 | **通过** | 模拟器：「文字替换」页有「添加广告屏蔽规则」按钮，点一下提示「已添加 4 条广告屏蔽规则」，列表里多出 4 条正则规则（本章未完 / 天才一秒记住 / 手机用户 / 网址行，都能单独编辑、关闭）——`shots/02-ad-rules-added.jpg`、`shots/25-rules-list-final.jpg`；重复点击不会重复添加，由 `mobile/test/v312_replace_preset_test.dart` 覆盖 |
| AC3 替换入口看得见 | **通过** | 模拟器：开源阅读阅读页点中间打开菜单，有「Replacement（替换）」按钮——`shots/18-reader-menu.jpg`；点进去能看到 App 同步过去的 4 条规则（分组「每日书单」）——`shots/19-reader-replace-entry.jpg` |
| AC4 后台只有一个「每日书单」 | **通过** | 模拟器：从书架点开本地书阅读 → 按 Home → 最近任务里只有一张「每日书单」卡片——`shots/20-recents-single-task.jpg`；`dumpsys activity activities` 里 `com.neo.dailybooks` 只有一个任务（`Task{… #137 A=10150:com.neo.dailybooks}`），里面是 `MainActivity` → `ReadBookActivity` → `ReplaceRuleActivity` 三层 |
| AC5 排查出的问题修掉 | **通过** | ①「启用听书」关掉后，自带阅读器的菜单里不再有「听书」——`shots/23-reader-no-tts.jpg`（开着时 18-reader-menu 那种菜单里有）；②WebDAV 卡片不再有「自动同步」开关，改成「自动同步暂未实现」——`shots/22-webdav-note.jpg`；③书籍详情「分组：默认」「来源：本地文件」不再是空白——`shots/21-book-info.jpg`；④书源页「粘贴 JSON → 从剪贴板粘贴」在剪贴板为空时提示「剪贴板里没有内容」——`shots/24-clipboard-empty.jpg`；⑤「本地书用开源阅读阅读」开关放进「阅读体验」页，关掉后本地书改用自带阅读器打开——`shots/26-reader-prefs-embed-off.jpg`。以上另有 `mobile/test/v312_misc_fixes_test.dart` 覆盖 |
| AC6 如实说明本地书在开源阅读里用不到的功能 | **文档** | CHANGELOG v3.12.0「已知没验到 / 限制」与 README 已写明：本地书的听书、阅读生涯时长统计、书内搜索、自定义字体在开源阅读里不生效 |

## 验收中发现问题并已修掉的（都在最终安装包里）

1. **总开关关掉后，之前打开过的书还是替换后的文字** → 打开书时开源阅读的书级净化开关只在「有规则」时被打开、规则清空时没关掉。
   改成开关跟着规则走：有适用规则就开、没有就关（`LegadoBridge.kt`）。
2. **改完规则再打开同一本书，正文没变（要杀掉 App 重开才生效）** → 开源阅读在同一进程里会复用内存里已经渲染好的章节。
   打开书时先让规则缓存重新加载并清掉已渲染的章节，再进阅读页（`LegadoBridge.kt`）。
3. **v3.11 遗留**：下载队列面板里失败原因是笼统的「请检查网络或稍后重试」→ 改成引擎给的具体错误（`shots/../2026-12-29-v311-evidence/shots/10-queue-sheet.jpg` 是修好后的）。

## 没做 / 没验到的（如实列出）

1. **EPUB 本地书的替换**没有在模拟器上单独打开验证（只用了 TXT 测试书；EPUB 本地书默认关闭净化、由桥接层显式打开，逻辑同 TXT）。
2. **替换对在线书（书源）**：在线书走 App 自带阅读器，本次没在模拟器上打开在线章节验证。
3. 验收过程中改规则作用范围、改规则内容是**直接改模拟器上的 App 设置文件**（`adb input text` 打不了中文），不是在界面上逐字输入的；
   界面上的新增 / 编辑 / 删除规则由 `v36_replace_rules_test.dart` 与截图 `02`、`03` 覆盖。
4. 真机安装验证还没做。

## 复现方式

```bash
# Flutter 单测（406 条）
cd mobile && flutter test
# Rust 服务层测试（94 条）
cargo test -p dailybooks-service --lib
# 装包（模拟器）
adb install -r app-release.apk
```

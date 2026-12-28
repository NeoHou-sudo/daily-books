# v3.10 验收记录：书籍详情补全 + 评分系统 + 搜推修正

日期：2026-12-28　安装包：`app-release.apk`（98.8 MB，arm64，release）　模拟器：Android 13（arm64，1080×2400，360dp 宽）
截图在 `shots/`（360×800 JPEG，原图 1080×2400）。

说明：v3.10 的代码先于 v3.9（整包嵌入开源阅读）合进 `main`，所以本轮验收装在**最终合并后的安装包**上
（同时包含 v3.9 的阅读器 + OCR）。v3.9 的验收见 `../2026-12-28-v39-evidence/`。

## 逐条结果

| AC | 结果 | 证据 |
|---|---|---|
| AC1 下拉只转一个圈 | **通过** | 下拉刷新逐帧截图（`/tmp/v310_shots/ac1_f1..f10.png` 与 `ac1b_f1..f8.png`）任何一帧都只有一个转圈；`shots/01-pull-refresh-one-spinner.jpg`（f3 帧）→ `shots/02-pull-refresh-after.jpg`（f10：刷新后换成了津巴多普通心理学 9.2 / 恐惧 8.7 / 万王之王 9.2 / 地球上线 6.9）。探针 `mobile/test/spin_probe_test.dart` 用例 F 逐帧断言通过 |
| AC2 Z-Library 兜底简介与评论 | **单测通过；模拟器没验到** | 本机到 Z-Library 被拦（`z-lib.by` 503、`reader.z-lib.by` 403，App 内搜索返回 HTTP 517），模拟器上拿不到 Z-Library 简介 / 评论 / 试读链接。已由 Rust fixture 测试（`v310_zlib_info.rs`：无 `#bookDescriptionBox` 分支、`/papi/comments/book/{id}` 取前 20 条）与 Dart 侧解析测试覆盖 |
| AC3 豆瓣短评解析 | **通过** | 模拟器：推荐书「早安，怪物」详情页的「豆瓣短评」显示了 5 条带用户名 / 推荐度 / 有用数 / 日期的短评（UI 层级 dump 核对，未单独截图） |
| AC4 Z-Library 在线试读 | **部分通过** | 详情页有「在线试读」按钮，点了给出兜底提示「没有拿到试读链接（这本书可能不支持在线试读）」——`shots/03-detail-online-preview.jpg`。**WebView 打开 LITERA 阅读器没能在模拟器验证**（Z-Library 被拦） |
| AC5 评分系统 | **通过** | 模拟器：1984 长按 → 改评分 → 打 0 分 → 列表卡片显示「☆☆☆☆☆ 我给了 0 星」，其它书显示「未评分」——`shots/04-shelf-list-rating.jpg`；「清除」后回到「未评分」。Rust 侧 `user_rating` / `rating_set` 两列与 `books.rate`、推荐质量分加权由 `cargo test` 覆盖 |
| AC6 搜推修正 | **大部分通过；搜索栏模拟器没验到** | 模拟器：「换一批」4 本换了 3 本（≥ 一半）；`zsearch` 卡片来源显示「Z-Library 搜索」；Z-Library 的 5.0 分显示「5.0 zlib」不再是「10.0 zlib」——`shots/13-feed-zlib-5.jpg`。搜索（zlib.search 补封面/评分、同名《茶馆》按作者匹配、`is_owned` 整词等）由 Rust 测试覆盖；模拟器上搜索请求被拦（HTTP 517），**搜索结果没能在模拟器上验到** |
| AC7 补齐 v3.8 验证缺口 | **单测通过；真机未做** | `cargo test --workspace` 全过：fixture 测试（`douban_disha.html` / `zl_disha.html` / `zl_disha_comments.json`）、《茶馆》老舍 `1036613` vs 王笛 `37393903`、下载换入口成功路径的两个 Mock 服务端集成测试。**真机安装验证待用户手机连电脑** |
| AC8 评分显示与编辑入口 | **通过** | 仿真书架封面右下角角标：`shots/05-board-rating-badge.jpg`（5 星）→ `shots/08-board-badge-zero.jpg`（0 星）→ `shots/10-board-badge-gone.jpg`（清除后没有角标）；评分对话框：`shots/06-rating-dialog.jpg` → `shots/07-rating-zero.jpg` → `shots/09-rating-cleared.jpg`；列表卡片评分行：`shots/04-shelf-list-rating.jpg`、`shots/12-shelf-list-four.jpg`；详情页：已入架显示星级控件、未入架提示「这本书还没加入书架，加入书架后才能评分。」——`shots/14-detail-zlib-5-hint.jpg`、`shots/15-detail-douban-only.jpg` |

## 验收中发现问题并已修掉的（都在最终安装包里）

1. **评分对话框的「清除」按钮溢出到卡片外、点不到**（点了只会关掉对话框）→ 星星按钮按 Material 3 默认会撑到 48dp，
   5 颗就 240dp，超过手机对话框约 232dp 的内容宽度。改成 32dp 并把星星和「打 0 分 / 清除」放进可换行的 `Wrap`。
   新增测试：360dp 宽对话框里「清除」整个在卡片内、点得到（`mobile/test/book_rating_test.dart`）。
2. **仿真书架封面没有评分角标**（角标函数写了但没接到 `ShelfBoard.overlayOf`）→ 接上。新增测试
   （`mobile/test/v310_shelf_rating_test.dart`「仿真书架：封面右下角显示评分角标」）。
3. **给没入架的书打分报「书架里没有 id=0 的书」** → 详情页对未入架的书不再显示打分按钮，改为提示「加入书架后才能评分」。
   新增测试（`v310_shelf_rating_test.dart`「详情页：没入架的书不打分」）。
4. **「10.0 zlib」毛刺仍在**（Z-Library 5 分制被 ×2 成 10 分制：5.0 分显示 10.0）→ 改成按 Z-Library 自己的 5 分制原样显示
   （「5.0 zlib」），与详情页的「zlib 5.0」一致；书库栏 / 下载记录栏后端同步改回 5 分制下发（`feed.rs`）。
   顺带修了详情页把豆瓣来源的 9.0 误标成「zlib 9.0」的问题。新增 / 更新测试
   （`mobile/test/v34_rating_source_test.dart`、`v310_shelf_rating_test.dart`、`crates/dailybooks-service/src/feed.rs`）。

## 没做 / 没验到的（如实列出）

1. **真机安装验证**：需要你的手机连电脑（阻塞项）。
2. **Z-Library 相关**：兜底简介 / 评论（AC2）、在线试读 WebView（AC4）、搜索结果（AC6 一部分）——模拟器网络到 Z-Library 被拦（503 / 517 / 403），
   只靠单测覆盖；没有在模拟器上看到真实 Z-Library 返回。
3. **在线试读**打开后的阅读器页面没看过。
4. v3.9 遗留未验项：AZW3 / KF8、MOBI 正文阅读、在线书的阅读器（见 v3.9 验收记录）。

## 复现方式

```bash
# Flutter 单测（363 条）
cd mobile && flutter test
# Rust 全量测试
cargo test --workspace
# 装包（模拟器）
adb install -r app-release.apk
```

# v3.8.0 验收记录（2026-12-28）

基线：`main` @ `78b1826`（v3.7.0）　交付版本：v3.8.0（安卓 arm64 安装包 `app-release-arm64-v3.8.0.apk`）
验收设备：安卓模拟器 `emulator-5554`（1080×2400，深色主题），App 版本号 3.8.0。

- 引擎测试：`cargo test --workspace` 通过 723 条、失败 0 条（`dailybooks-net` 3 条联网测试按设计忽略）。
- 界面测试：`flutter test` 通过 307 条、失败 0 条（含新增的 Legado 卷曲 14 条、栏目标签切换、刷新单转圈、搜索结果进详情、豆瓣「喜欢读的人也喜欢」解析等）。
- 截图：本目录 `shots/`。编号 01–22 来自模拟器上的第 2 次安装包，23–31 来自最终安装包（修完搜索进详情的豆瓣查询、相似书籍兜底、下载提示之后）。

## 逐条对照

| AC | 结果 | 证据（截图 / 测试） | 说明 / 没做到的 |
|---|---|---|---|
| AC1 刷新只转一个圈 | 通过 | `shots/01-feed-tabs.jpg`、`shots/04-feed-new-algo.jpg`、`shots/23-feed-single-spinner.jpg`（整屏只有一个转圈 +「正在加载推荐…」）；`test/feed_sync_test.dart`「v3.8 AC1：没书时刷新只出现一个转圈」「v3.8 AC1：有书时刷新也只出现一个转圈，刷新完恢复」 | 右上角按钮转圈、遮罩转圈、「正在换一批…」都去掉了；下拉手势的系统转圈保留 |
| AC2 卡片真封面 | 通过 | `shots/12-feed-douban-rating.jpg`、`shots/24-feed-tabs-douban.jpg`（为你推荐 / Z-Library 推荐 / 豆瓣榜单三栏都是真封皮）；`shots/31-zrec-chinese-only.jpg`（Z-Library 推荐栏真封面）；`card_enrich.rs` 单元测试 | 对照 `shots/02-feed-tabs.jpg` 是修复前（设计封面 + 无限流）。Z-Library 的「COVER NOT AVAILABLE」占位图会被豆瓣封面替换；查不到真封面仍用设计封面 |
| AC3 豆瓣评分优先 | 通过 | `shots/12-feed-douban-rating.jpg`「9.5 豆瓣」「9.3 豆瓣」「8.8 豆瓣」；`card_enrich.rs::enrich_cards_uses_local_pool_without_network`（豆瓣榜单卡片不再显示「10.0 zlib」） | `shots/06-feed-new-booklist.jpg` 是补评分之前（还是「10.0 zlib」）的对照；没豆瓣分才显示 zlib 分 |
| AC4 同名书按作者匹配 | 通过（单元测试） | `card_enrich.rs::pool_item_matches_author_when_titles_repeat`；`ratings.rs::douban_from_pool_uses_author_when_titles_repeat`；`taxonomy.rs::authors_match_handles_nationality_and_aliases` | 模拟器上没找到「书名相同、作者不同」的真实两本书来肉眼看 |
| AC5 没简介但有条目 | 通过（逻辑 + 单元测试） | `test/book_detail_parse_test.dart`（多个 intro div 取最长）；`book_detail.rs::intro_picks_the_longest_non_empty_block`；`shots/16-detail-pool-book.jpg`（豆瓣 8.1 + 简介 + 短评） | 用户截图那本《地煞七十二变》没能在模拟器上复现（模拟器无法用命令输入中文书名），按同一条逻辑的测试与池内书详情替代验证 |
| AC6 没价格默认 30 元 | 通过 | `shots/03-feed-new-algo.jpg`（书架 5 本都没有价格：30 × 5 = 150.0）；`bookshelf.rs::lifetime_money_saved_and_achievement_idempotent`（0 元的书按 30 元计） | 后来详情页补齐了 1984 的 28 元定价，数据库里金额会按真实价格重算（不是丢数据） |
| AC7 搜索结果能点进详情 | 通过 | `shots/25-search-1984-results.jpg`（结果行带箭头）；`shots/26-search-detail-douban.jpg`（豆瓣 9.4、317638 人评价、简介、豆瓣短评、出版信息）；`test/v34_feed_search_test.dart`「v3.8 AC7：点搜索结果整行进书籍详情页」 | 搜索结果的「下载」按钮保留，点整行进详情 |
| AC8 详情页底部相似书籍 | 通过 | `shots/27-search-detail-related.jpg`（搜索结果《1984》底部 10 本相似书，带封面 / 豆瓣分 / 「喜欢读这本书的人也喜欢」）；`shots/17-detail-related.jpg`（豆瓣池里的书显示 10 本，标「题材相近」）；`handlers_core.rs::books_related_ranks_same_author_then_tags_and_excludes_self_and_owned`；`test/book_detail_parse_test.dart`「parseDoubanHtml picks up 喜欢读的人也喜欢 as related books」 | 本地豆瓣池里没有的书（如搜索结果）改用豆瓣条目页自带的「喜欢读“X”的人也喜欢」；两边都没有时显示「暂时没有找到相似的书」 |
| AC9 多维口味 + 图传播推荐 | 通过（算法 + 模拟器） | `shots/12-feed-douban-rating.jpg`、`shots/24-feed-tabs-douban.jpg`（为你推荐首屏：存在主义心理治疗 / 清代地方政府 / 祥瑞 / 真事隐）；对照 `shots/02-feed-tabs.jpg`（修复前：无限流 + 传统文学）；`taste_graph.rs` 4 条测试；`recommender.rs::choose_books_caps_same_author_and_subcategory`、`apply_graph_scores_prefers_same_author`、`taste_search_keywords_use_library_genre_tags_not_hardcoded_words` | 不训练真正的图神经网络（没有训练数据），用的是「书—标签—作者—类型」图上的个性化传播（Personalized PageRank）；口味维度有题材 / 基调 / 时代 / 受众 / 节奏 / 作者 / 类型 / 家族 |
| AC10 翻页动画按 Legado 重做 | **部分通过** | `shots/07-reader-txt-open.jpg`、`shots/08-curl-drag-mid.jpg`、`shots/09-curl-drag-mid2.jpg`、`shots/10-curl-after.jpg`（手指拖动时纸页卷起、露出背面）；`test/legado_curl_test.dart` 14 条移植测试；`test/v36_replace_rules_reader_test.dart` 仿真翻页 widget 测试 | **只覆盖了 TXT 和在线书的仿真翻页**。覆盖 / 滑动 / 无动画 / 淡入淡出沿用原有实现；**EPUB / PDF 的网页阅读器没有换**（它们的「仿真」仍是 v3.7 的 3D 变换，不是 Legado 卷曲）。Legado 源码只移植了卷曲几何与绘制（GPL-3.0，已改协议并在 `NOTICE` 注明） |
| AC11 下载不再一直转圈 | 部分通过（失败路径已验证） | `shots/28-download-start.jpg`（「正在下载《1984》…（第 1 / 1 本）」）；`shots/29-download-retry-note.jpg`（「当前入口被拦截或连不上，正在换入口重试…」）；`shots/30-download-failed-timeout.jpg`（「下载失败：网络请求失败：连接超时」）；`download_jobs.rs` 测试 11 条 | 模拟器所在网络访问 Z-Library 被拦（HTTP 503 / 超时），所以**没能在模拟器上验证「换入口后下载成功」**，只验证了「提示原因 + 约 2 分钟给出失败结果，不再无限转圈」。单次请求超时从 60 秒缩到 20 秒（下载 600 → 300 秒）；换入口成功后的下载路径靠单元测试保证 |
| AC12 Z-Library 推荐栏只留中文书 | 通过 | `shots/31-zrec-chinese-only.jpg`（Z-Library 推荐栏：我吃西红柿玄幻小说合集 / 天蚕土豆玄幻小说集 / 格非先锋文学精选，全中文）；`feed.rs::column_zrec_keeps_only_chinese_books`；`v33_privacy_sync.rs` 期望只剩中文书 | 只按「书名是否含中文」判断，英文原版书整栏不显示；没做英文书翻译后入库 |
| AC13 栏目改成横向二级类目 | 通过 | `shots/12-feed-douban-rating.jpg`、`shots/24-feed-tabs-douban.jpg`、`shots/31-zrec-chinese-only.jpg`（为你推荐 / Z-Library 推荐 / 豆瓣榜单 / Z-Library 全本 横着排）；`test/v35_feed_columns_test.dart` 4 条；`test/feed_sync_test.dart`「v3.8：三个栏目横着排成标签，点标签只显示那一栏」 | 点标签只显示那一栏；没点过的栏在点开时才加载 |

## 没做 / 没验到的（如实列出）

1. **EPUB / PDF 的翻页动画没换成 Legado 卷曲**。原因：EPUB / PDF 走网页渲染，卷曲需要整页截图 + 自绘，工作量是 TXT 的数倍；本次先把 TXT / 在线书做完。
2. **换入口后下载成功**没在模拟器上验证（当前网络到 Z-Library 被 503 拦住）。
3. 《地煞七十二变》「没简介但有条目」的提示没能在模拟器复现（中文书名无法用 adb 输入）。
4. 同名不同作者的真实两本书没在模拟器上肉眼验证，只有单元测试。
5. 简繁转换、KF8 专用 AZW3、扫描版 PDF 重排仍然不做。
6. 只在安卓模拟器上验过，没有在真机上装过。

## 协议

移植 Legado 的卷曲翻页算法后，仓库协议改为 GPL-3.0（`LICENSE`），移植来源记在 `NOTICE`。

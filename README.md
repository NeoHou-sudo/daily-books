# 每日书单 Daily Books

> 按你的阅读口味，每天挑几本书；点标签逛自己的线上书库；勾选一键下载到本地。

一套自带后台的书单工具：后端负责登录 Z-Library、抓候选、算推荐、下载电子书，
前台是网页和安卓 App。

**v3.8.0（2026-12-28）**：推荐和详情页的信息更靠谱——卡片有真封面、豆瓣评分优先、同名书按作者匹配、搜索结果的书写能点进详情看豆瓣简介和相似书籍；
推荐改成「书—标签—作者—类型」图上的个性化传播，首屏不再清一色无限流和传统文学；栏目改成横向标签；
TXT / 在线书的仿真翻页换成移植自开源阅读（Legado）的卷曲算法；Z-Library 下载入口被拦时自动换入口并说明原因；
没价格的书按 30 元计。**仓库协议改为 GPL-3.0**（见文末「许可」）。

**v3.7.0（2026-12-27）**：EPUB / PDF 翻页动画按设置真的动（仿真 = 3D 翻页，滑动 = 两页一起动，覆盖 = 新页盖上来）；
阅读页背景默认跟随手机深浅色，深色下文字看得清、PDF 反色；EPUB 封面 / 目录 / 进度条修好；
MOBI / AZW3 能打开，PDF 能重排；线上书库详情直接下载；推荐页搜索框占满、额度变右侧悬浮条并在进入时联网刷新；
推荐池按家族配比，类型写在括号里的书也能归类。

**v3.6.0（含 v3.5 推荐页改造）**：推荐按你的书库口味出书，首屏是男频网文；推荐页分成六个栏目
（为你推荐 / Z-Library 推荐 / 豆瓣榜单 / 全本 / 书库 / 下载记录），每栏可单独刷新；「我的 → 线上书库」实时显示 Z-Library
个人书库并按标签、格式分类；点「加入书架」即后台下载，额度立刻减一，下载的书带真封皮；搜索框摆正；
翻页动效真的区分开（覆盖 / 滑动 / 仿真 / 无动画 / 淡入淡出）；阅读页支持文字替换（全部书籍生效 / 仅本书生效）。

**v3.4.0（2026-12-27）**：推荐按你的书库口味出书（书库和下载都自动算「喜欢」）；页面最顶部下拉、右上角按钮都能换一批，
滑到离底部约一屏半自动预载下一批；书库与下载记录的书有真封皮；卡片评分豆瓣优先（标来源），后台限速补齐豆瓣评分；
阅读页新增「仿真」翻页与翻页速度、页眉页脚、九宫格点击区域，在线书翻章有过渡，EPUB / PDF 排版设置即时生效；
听书按段落朗读整章、当前段换强调色、底部播放器面板（上一段 / 下一段 / 倍速 / 定时）；推荐页额度旁加搜索框；
移除「隐藏 18+」开关与词表。

**v3.3.0（2026-12-26）**：推荐页不再空白（自动同步 Z-Library 公开推荐 / 个人书库 / 下载历史，登录后换成「为你推荐」）；
新增授权与隐私开关、18+ 与 CBZ 过滤、豆瓣简介与高赞短评；下载后台化并加反爬诱饵页检测与换入口重试；
阅读与听书补齐书内搜索、EPUB / PDF 听书、音色 / 引擎、定时关闭、锁屏控制、换源、自定义字体。

**v3.2.1（2026-12-26 修复）**：Z-Library 给网页加了「浏览器检查」（不跑网页脚本的客户端一律 503），
导致登录 / 搜索一直报「当前入口被人机验证拦截」、换了最新网址也没用。现在 App 会自己按网页脚本的规则解出这道题再请求，
并补上之前没存下来的官方备用域名列表。

**v3.2.0（2026-12-26）**：新增「阅读生涯」——累计阅读时长、累计字数、读完本数、连续天数、已节约金额与 17 枚徽章；
设置页能拉到底，「关于」下面新增「检测更新」（从 GitHub 查新版）和「给作者点个 Star」；
修掉大模型 / Z-Library 输入框文字压边框；Z-Library 搜索遇到人机验证时自动换入口重试。

**v3.1.2（2026-12-26 热修）**：修复 v3.1.1 后台线程启动失败导致「获取最新网址」闪退的问题。

**v3.1.1（2026-12-26）**：修掉「获取最新网址」卡死与登录 503 只报错不换入口；推荐页去掉所有按钮、
向下滑自动继续加载；阅读器按挖孔/刘海让开顶部，翻页有动画、左右滑动可翻、不再出现重影字；
底部胶囊栏选中高亮占满整格。v3.1.0 补齐的 Z-Library / 大模型入口、开源阅读式书架与阅读器、
书籍详情页（豆瓣简介、当当价格、一键下载）保持不变。
推荐 / 书库 / 书源 / 听书 / 备份都在一套 Rust 核心（`crates/`），安卓是 Flutter 三栏原生界面，
桌面是 Tauri 2 壳。安卓装 APK 后完全本地离线运行。

<p align="center">
  <img src="docs/ship/2026-12-25-android-acceptance/11-release-feed-light.jpg" width="300" alt="安卓推荐页">
</p>

## v3.14.0 新增（2026-12-30）：EPUB 替换补齐 + 推荐页不转圈 + 设置配置文件

- **EPUB 替换**：自带阅读器「仅本书」规则和开源阅读同一口径（书名带冒号、旧路径都能对上）；改成排版前替换 + 支持一句话被标签拆开也能整句替换；
  开源阅读路径不再重复叠加规则、不再强行关掉书的替换开关、开着「手动净化规则」可一键关闭并继续；打开已读的书不再被书架进度拉回旧章节；
  保存规则时对 HTML 转义 / 标签 / 换行 / 大小写给出中文提醒。
- **推荐页不再一直转圈**：额度请求不挡首屏，同步状态按本次序号判断结束，20 秒兜底，异常会出可重试的错误而不是无限转圈。
- **统一配置文件**：`dailybooks-config.json` 自动保存所有非机密设置（含文字替换规则）；数据页可导出 / 导入；
  放 `Android/data/com.neo.dailybooks/files/` 里，重装第一次启动自动读回。
- **设置谁最后改听谁的**：App 只推自己明确改过的项给开源阅读，没改过的默认值不再覆盖；在开源阅读里改的字号 / 行距 / 翻页 / 颜色 / 字体 / 语速会同步回 App。
- **听书语速统一 0.5–2.0 倍速**（数据页显示「1.0 倍速」）；「阅读体验」页的字号 / 行距 / 字体和阅读器、开源阅读三处一致。

> 已知限制：跨标签替换只处理不含空白的普通规则；自带阅读器搜「替换后的词」搜不到；开源阅读的 EPUB 替换在转纯文字后进行；
> 重装后字体文件需重新导入；发版 CI 仍是调试签名。明细见验收记录。

验收记录：[v3.14](docs/ship/2026-12-30-v314-evidence/)

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-30-v314-evidence/shots/02-builtin-animalfarm.jpg" width="230"><br>自带阅读器 EPUB：前言 Animal Farm → ANIMALFARM</td>
    <td align="center"><img src="docs/ship/2026-12-30-v314-evidence/shots/03-builtin-stopthink.jpg" width="230"><br>自带阅读器 EPUB：crimestop → STOPTHINK</td>
    <td align="center"><img src="docs/ship/2026-12-30-v314-evidence/shots/04-crossnode.jpg" width="230"><br>一句话被标签拆开也能整句替换</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-30-v314-evidence/shots/05-manual-dialog.jpg" width="230"><br>开源阅读开着「手动净化规则」：可一键关闭并继续</td>
    <td align="center"><img src="docs/ship/2026-12-30-v314-evidence/shots/06-data-config.jpg" width="230"><br>数据页新增「导出 / 导入配置文件」</td>
    <td align="center"><img src="docs/ship/2026-12-30-v314-evidence/shots/07-data-tts-speed.jpg" width="230"><br>听书语速统一为 1.0 倍速（0.5–2.0）</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-30-v314-evidence/shots/08-reader-prefs.jpg" width="230"><br>阅读体验页：改字号同时写进阅读器 / 开源阅读 / 配置</td>
    <td align="center"><img src="docs/ship/2026-12-30-v314-evidence/shots/09-feed-loaded.jpg" width="230"><br>推荐页正常出卡片，不再一直转圈</td>
    <td align="center"><img src="docs/ship/2026-12-30-v314-evidence/shots/10-about-314.jpg" width="230"><br>关于页显示 3.14.0</td>
  </tr>
</table>

## v3.13.0 新增（2026-12-29）：替换根因修复 + 阅读时长 / 书内搜索 / 自定义字体（双向）打通 + 阅读设置同步进开源阅读

- **替换「还是不好使」的根因修掉**：OCR 重排入口不再把替换规则清掉；「仅本书」规则填书名、旧路径、开源阅读拷贝路径都能对上；
  打开 PDF 前提示「PDF 页面是图片，替换只作用于听书/搜索文本」；开源阅读开着「手动净化规则」时提醒去关掉。
- **阅读时长（含徽章）**：用开源阅读读的本地书，时长按增量并入阅读生涯——累计时长、今日阅读、连续阅读天数徽章都算；退出不翻页也补记。
- **自定义字体双向同步**：App 的字体同步进开源阅读；开源阅读里选的字体启动时复制回 App 并设为当前字体（App 已有别的自定义字体不覆盖）；系统衬线/无衬线也跟着映射；修掉重启后自定义字体失效。
- **阅读设置同步**：字号、行距、翻页动画、文字色、背景色、听书语速、听书引擎写进开源阅读配置（没设的项不覆盖）。
- **书内搜索**：第一次从开源阅读返回时提示搜索入口；自带阅读器长按选字「搜索」改为「书中搜索」（在线书另留「书源搜索」）；
  EPUB 逐节整本搜索（带节标题、可跳转）、PDF 全书搜索（带页码、可跳页）、在线书逐章加载搜整本；修掉长按选字被点击层挡掉的问题。

> 已知限制：PDF 页面文字没有文本可替换、字体无效（已提示），扫描版 PDF 无文字层搜不到；EPUB/MOBI 的替换可能被 HTML 标签打断；
> 在线书全本搜索与 OCR 重排入口没在模拟器实测；真机安装还没验到，明细见验收记录。

验收记录：[v3.13](docs/ship/2026-12-29-v313-evidence/)

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-29-v313-evidence/shots/01-pdf-hint.jpg" width="230"><br>打开 PDF 前提示：页面文字不会被替换</td>
    <td align="center"><img src="docs/ship/2026-12-29-v313-evidence/shots/03-manual-replace-notice.jpg" width="230"><br>开源阅读开着「手动净化规则」时提醒去关掉</td>
    <td align="center"><img src="docs/ship/2026-12-29-v313-evidence/shots/04-search-hint.jpg" width="230"><br>读完开源阅读回到书架：提示书内搜索在哪（顶部时长已增加）</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-29-v313-evidence/shots/05-epub-search.jpg" width="230"><br>EPUB 整本搜索：共 21 条，带各节标题</td>
    <td align="center"><img src="docs/ship/2026-12-29-v313-evidence/shots/06-epub-search-jump.jpg" width="230"><br>点「第3节」命中：跳到第 20/179 页「第3节」</td>
    <td align="center"><img src="docs/ship/2026-12-29-v313-evidence/shots/07-pdf-search.jpg" width="230"><br>PDF 全书搜索：共 8 条，带页码</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-29-v313-evidence/shots/08-pdf-search-jump.jpg" width="230"><br>点「第 12 页」命中：跳到 12/20 页</td>
    <td align="center"><img src="docs/ship/2026-12-29-v313-evidence/shots/10-selection-menu.jpg" width="230"><br>长按选字：「加入书签 / 书中搜索」</td>
    <td align="center"><img src="docs/ship/2026-12-29-v313-evidence/shots/11-selection-search-results.jpg" width="230"><br>选字「书中搜索」：TXT 搜整本 200 条</td>
  </tr>
</table>

## v3.12.0 新增（2026-12-29）：文字替换 / 广告屏蔽对本地书生效 + 书架找书出口 + 下载队列 + 刷新额度 + 注册链接

- **文字替换 / 广告屏蔽真正生效**：用开源阅读打开本地书时，把「我的 → 文字替换」里适用于这本书的规则同步过去，正文里的广告行、乱码符号会被替换掉；
  总开关关掉后恢复原文；规则可以限定「仅某本书生效」。在阅读页改完规则再回来也会立刻生效。
- **一键添加广告屏蔽规则**：「文字替换」页的「添加广告屏蔽规则」插入 4 条可编辑、可关闭的正则规则（本章未完 / 天才一秒记住 / 手机用户 / 网址行）。
- **替换入口看得见**：开源阅读阅读页菜单里有「替换」（Replacement），点进去能看到从 App 同步过去的规则。
- **后台只有一个「每日书单」**：从书架打开本地书阅读、按 Home，最近任务里只有一张卡片。
- **书架缺文件的找书出口**：点开「加入了书架但没下载到本地」的书，弹出对话框说明原因，可以「去搜书」（推荐页填好书名直接搜）或「去详情页下载」。
- **下载队列**：同一时间只下一本，后面的排队；Z-Library 页有「下载队列」面板（进度、排队位置、失败原因、取消）；书架里没下载的书显示「下载中 / 排队第 N / 待下载」；App 重启后排队中的任务自动继续。
- **下拉刷新同时刷新额度**：推荐页下拉刷新、「换一批」、「刷新本栏」都会刷新 Z-Library 额度。
- **Z-Library 注册链接**：账号卡旁边「注册新账号」，用系统浏览器打开注册页。
- **其他小修**：关于页版本读引擎、许可证写 GPL-3.0；「启用听书」开关真正控制听书入口；WebDAV「自动同步」换成「自动同步暂未实现」说明；书籍详情「分组 / 来源」不再空白；书源页空剪贴板给提示。

> 已知限制：本地书用开源阅读阅读时，**听书、阅读生涯时长统计、书内搜索、自定义字体不生效**（这些是 App 自带阅读器的功能）。
> 替换只在模拟器上用 TXT 测试书验过；真实下载成功、注册链接跳浏览器、真机安装还没验到，明细见下面的验收记录。

验收记录：[v3.11](docs/ship/2026-12-29-v311-evidence/) · [v3.12](docs/ship/2026-12-29-v312-evidence/)

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-29-v312-evidence/shots/02-ad-rules-added.jpg" width="230"><br>「文字替换」页：一键添加 4 条广告屏蔽规则</td>
    <td align="center"><img src="docs/ship/2026-12-29-v312-evidence/shots/14-reader-master-on-replaced.jpg" width="230"><br>开源阅读打开本地书：正文按规则替换、广告行删掉</td>
    <td align="center"><img src="docs/ship/2026-12-29-v312-evidence/shots/13-reader-master-off-original.jpg" width="230"><br>总开关关掉后再打开：恢复原文</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-29-v312-evidence/shots/19-reader-replace-entry.jpg" width="230"><br>阅读页菜单里的「替换」能看到同步过去的规则</td>
    <td align="center"><img src="docs/ship/2026-12-29-v312-evidence/shots/20-recents-single-task.jpg" width="230"><br>最近任务只有一张「每日书单」卡片</td>
    <td align="center"><img src="docs/ship/2026-12-29-v312-evidence/shots/25-rules-list-final.jpg" width="230"><br>替换规则列表：可限定仅某本书 / 全部书籍</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-29-v311-evidence/shots/04-not-downloaded-dialog.jpg" width="230"><br>书架里没下载的书：去搜书 / 去详情页下载</td>
    <td align="center"><img src="docs/ship/2026-12-29-v311-evidence/shots/10-queue-sheet.jpg" width="230"><br>下载队列面板：进度、排队、失败原因、取消</td>
    <td align="center"><img src="docs/ship/2026-12-29-v311-evidence/shots/02-zlib-page.jpg" width="230"><br>Z-Library 页：注册新账号 + 下载队列入口</td>
  </tr>
</table>

## v3.10.0 新增（2026-12-28）：本地书改用开源阅读阅读 + 扫描版 PDF 识别重排 + 评分 + Z-Library 兜底 + 搜推修正

- **本地书用开源阅读（Legado）原生阅读器读**：TXT / EPUB / MOBI / PDF 整包嵌入开源阅读，翻页动画、排版、简繁转换都是原版功能（源码在 `mobile/android/legado/`，GPL-3.0，见 `NOTICE`）。
- **扫描版 PDF「OCR 重排」**：长按 PDF →「OCR 重排」，内置离线中文识别模型把图片里的字读出来，拼成 TXT 用开源阅读打开；已识别的页会缓存。
- **阅读进度双向同步**：书架进度带进开源阅读，读完返回自动更新书架。
- **下拉刷新只转一个圈**；「换一批」真的换掉一半以上；Z-Library 的 5.0 分显示「5.0 zlib」，不再变成「10.0 zlib」。
- **Z-Library 兜底**：豆瓣没有简介 / 短评时显示 Z-Library 的简介和评论；详情页新增「在线试读」（App 内打开 LITERA Reader）。
- **评分**：0–5 星，可以明确打 0 分、可以清除；列表卡片有评分行、仿真书架封面有角标、长按菜单「改评分」、详情页也能打分；评分影响推荐。
- 安装包 98.8 MB（比 v3.8 大 32 MB 左右，主要是开源阅读 + 离线中文识别模型）。

验收记录：[v3.9](docs/ship/2026-12-28-v39-evidence/) · [v3.10](docs/ship/2026-12-28-v310-evidence/)
（真机安装还没验；Z-Library 的兜底简介 / 评论、在线试读、搜索在模拟器上因 Z-Library 被拦没验到，只靠自动化测试覆盖；AZW3 / KF8 没有测试文件。明细见两个目录的 README）。

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-28-v39-evidence/shots/02-txt-reader.jpg" width="230"><br>本地 TXT 用开源阅读原生阅读器打开</td>
    <td align="center"><img src="docs/ship/2026-12-28-v39-evidence/shots/07-style-dialog-jf-anim.jpg" width="230"><br>开源阅读的界面面板：简繁 + 6 种翻页方式</td>
    <td align="center"><img src="docs/ship/2026-12-28-v39-evidence/shots/23-ocr-reader-reflowed.jpg" width="230"><br>扫描版 PDF：OCR 重排成文字后用开源阅读阅读</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-28-v310-evidence/shots/01-pull-refresh-one-spinner.jpg" width="230"><br>下拉刷新只有一个转圈</td>
    <td align="center"><img src="docs/ship/2026-12-28-v310-evidence/shots/13-feed-zlib-5.jpg" width="230"><br>Z-Library 5.0 分显示「5.0 zlib」</td>
    <td align="center"><img src="docs/ship/2026-12-28-v310-evidence/shots/06-rating-dialog.jpg" width="230"><br>评分对话框：打 0 分 / 清除 都在卡片内</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-28-v310-evidence/shots/08-board-badge-zero.jpg" width="230"><br>仿真书架封面角标：0 星</td>
    <td align="center"><img src="docs/ship/2026-12-28-v310-evidence/shots/04-shelf-list-rating.jpg" width="230"><br>列表卡片：我给了 0 星 vs 未评分</td>
    <td align="center"><img src="docs/ship/2026-12-28-v310-evidence/shots/14-detail-zlib-5-hint.jpg" width="230"><br>详情页：zlib 5.0 + 未入架提示「加入书架后才能评分」</td>
  </tr>
</table>

## v3.8.0 新增（2026-12-28）：推荐与详情页修复 + 图传播推荐 + 横向栏目 + Legado 卷曲翻页

- **刷新只转一个圈**：点「换一批」/ 下拉刷新时整屏只有一个加载提示，右上角按钮转圈、遮罩转圈、「正在换一批…」都去掉了。
- **卡片真封面 + 豆瓣评分优先**：Z-Library 的「COVER NOT AVAILABLE」占位图换成豆瓣真封皮；只要查到豆瓣评分就显示「x.x 豆瓣」。
- **同名书按作者匹配**：书名相同、作者不同的书，封面 / 评分 / 简介不会张冠李戴。
- **推荐算法**：不再用写死的 6 个搜索词，改成「书—标签—作者—类型」图上的个性化传播打分（不训练的图算法）+ 多样性限制；
  「为你推荐」首屏变成存在主义心理治疗 / 清代地方政府 / 祥瑞 / 真事隐这类书，不再清一色无限流和传统文学。
- **栏目横着排成标签**：为你推荐 / Z-Library 推荐 / 豆瓣榜单 / Z-Library 全本…，点哪个只显示哪一栏；Z-Library 推荐栏只留中文书。
- **搜索结果能点进详情**：豆瓣评分、简介、短评、出版信息、当当价格、下载都在；底部多了「相似书籍」10 本。
- **没价格按 30 元计**：「阅读生涯」的已节约金额里，查不到价格的书按 30 元算。
- **仿真翻页按 Legado 重做（TXT / 在线书）**：手指拖动时纸页卷起、露出背面；算法移植自开源阅读分支 `HapeLee/legado-with-MD3`（GPL-3.0）。
- **下载不再一直转圈**：入口被拦（HTTP 503 / 403）自动换备用入口，界面写「当前入口被拦截或连不上，正在换入口重试…」，约 2 分钟给出失败结果。

验收记录：[`docs/ship/2026-12-28-v38-evidence/`](docs/ship/2026-12-28-v38-evidence/)
（**EPUB / PDF 的网页阅读器没有换成 Legado 卷曲**；换入口后下载成功没能在模拟器上验证；《地煞七十二变》没能在模拟器复现；明细见该目录 README）。

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-28-v38-evidence/shots/01-feed-tabs.jpg" width="230"><br>刷新时整屏只有一个转圈</td>
    <td align="center"><img src="docs/ship/2026-12-28-v38-evidence/shots/12-feed-douban-rating.jpg" width="230"><br>为你推荐：真封面 + 豆瓣分优先</td>
    <td align="center"><img src="docs/ship/2026-12-28-v38-evidence/shots/31-zrec-chinese-only.jpg" width="230"><br>Z-Library 推荐栏只留中文书</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-28-v38-evidence/shots/26-search-detail-douban.jpg" width="230"><br>搜索结果点进去：豆瓣 9.4 + 简介 + 短评</td>
    <td align="center"><img src="docs/ship/2026-12-28-v38-evidence/shots/27-search-detail-related.jpg" width="230"><br>详情页底部相似书籍 10 本</td>
    <td align="center"><img src="docs/ship/2026-12-28-v38-evidence/shots/08-curl-drag-mid.jpg" width="230"><br>仿真翻页：手指拖动纸页卷起</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-28-v38-evidence/shots/29-download-retry-note.jpg" width="230"><br>入口被拦：说明正在换入口重试</td>
    <td align="center"><img src="docs/ship/2026-12-28-v38-evidence/shots/30-download-failed-timeout.jpg" width="230"><br>约 2 分钟给出失败结果</td>
    <td align="center"><img src="docs/ship/2026-12-28-v38-evidence/shots/03-feed-new-algo.jpg" width="230"><br>没价格的书按 30 元计</td>
  </tr>
</table>

## v3.7.0 新增（2026-12-27）：阅读器动画与深色自适应 + EPUB 修复 + MOBI/AZW3 + PDF 重排 + 推荐更准

- **翻页动画跟随设置**：EPUB / PDF 以前选什么都只是滑一下。现在覆盖 / 滑动 / 仿真（3D 翻页）/ 无动画 / 淡入淡出都按设置动，设置页只置灰「上下滚动」。
- **深色自适应**：背景默认跟随手机深浅色；运行中换背景色正文立刻跟着变；深色下书里自带的深色字被覆盖成浅色；PDF 反色。
- **EPUB 封面 / 目录 / 进度条**：首屏封面不再裂图；目录能显示、能跳；进度条能拖。
- **MOBI / AZW3**：导入和阅读放开 `.mobi` / `.azw3` / `.azw` / `.prc`；MOBI 6 和「MOBI 6 + KF8 双格式」打开时现场转成 EPUB；KF8 专用或 DRM 文件给中文原因。
- **PDF 重排**：底栏「重排」按钮，把文字按段落重排成可上下滚动的正文，再点一次回到原版式。
- **线上书库直接下载**：详情弹窗里的「下载」按钮，点了在 App 里下载并加入书架。
- **推荐页**：搜索框占满整行；剩余额度变右侧悬浮浮条；进入推荐页 / 搜索时联网刷新额度；候选池按家族配比，括号里的类型标签也能归类。
- **对标开源阅读**：查了官方和主流分支（`HapeLee/legado-with-MD3`，7958★）的功能清单，按清单逐项补齐；v3.7 的代码全部自己写，没有复制对方代码或素材（v3.8 起仿真翻页移植了对方的卷曲算法，协议随之改为 GPL-3.0）。
  详见 [`docs/ship/2026-12-27-legado-fork-research.md`](docs/ship/2026-12-27-legado-fork-research.md)。

验收记录：[`docs/ship/2026-12-27-v37-evidence/`](docs/ship/2026-12-27-v37-evidence/)
（简繁转换没做；KF8 专用 AZW3 没实测；扫描版 PDF 重排为空；只在一台模拟器上验过，明细见该目录 README）。

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-27-v37-evidence/shots/02-epub-cover.jpg" width="230"><br>深色下 EPUB 首屏：真封皮 + 黑底浅字</td>
    <td align="center"><img src="docs/ship/2026-12-27-v37-evidence/shots/04-epub-toc.jpg" width="230"><br>EPUB 目录能显示</td>
    <td align="center"><img src="docs/ship/2026-12-27-v37-evidence/shots/anim-simulation.jpg" width="230"><br>仿真翻页：页面侧立再展开</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-27-v37-evidence/shots/26-pdf-reflow.jpg" width="230"><br>PDF 重排：按段落滚动</td>
    <td align="center"><img src="docs/ship/2026-12-27-v37-evidence/shots/37-mobi-open.jpg" width="230"><br>MOBI 打开成功</td>
    <td align="center"><img src="docs/ship/2026-12-27-v37-evidence/shots/32-download-done.jpg" width="230"><br>线上书库直接下载并入书架</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-27-v37-evidence/shots/39-feed-search-quota.jpg" width="230"><br>搜索框占满 + 右侧悬浮额度条</td>
    <td align="center"><img src="docs/ship/2026-12-27-v37-evidence/shots/42-feed-new-pool.jpg" width="230"><br>重新生成后的推荐书单</td>
    <td align="center"><img src="docs/ship/2026-12-27-v37-evidence/shots/43-feed-quota-refreshed.jpg" width="230"><br>额度联网刷新：0 本变红</td>
  </tr>
</table>

## v3.6.0 新增（2026-12-27）：推荐像你 + 书库实时 + 下载后台化 + 翻页与文字替换

- **推荐按口味**：书库与下载历史里的书都算你的口味，书单按口味排序、中文优先；首屏是男频网文，不再是英文畅销书。
- **六个栏目**：「为你推荐」「Z-Library 推荐」「豆瓣榜单」「全本」「书库」「下载记录」，每栏有标题和只刷本栏的刷新图标。
- **换一批**：点本栏刷新从完整候选池重抽，每批顺序都不同（书单池 30 本，换一批后会混入豆瓣热榜的书）。
- **大模型推荐理由**：书单生成后后台悄悄改写推荐语（30 分钟一次，失败自动退回模板文案），卡片上的「AI 补充」只在大模型真的写了时出现。
- **线上书库**：直接读 Z-Library 个人书库（155 本），标签与格式可筛选，进页面自动刷新一次。
- **加入书架 = 后台下载**：下载在后台跑，完成自动进书架；额度立刻减一、重启后仍正确；下载的书带 Z-Library 真封皮。
- **搜索框**：提示词与输入文字同一字号、垂直居中，按钮在边框内。
- **翻页动效**：覆盖 / 滑动 / 仿真 / 无动画 / 上下滚动 / 淡入淡出六种真的不一样，手指拖到哪画到哪；EPUB / PDF 开放无动画、滑动、淡入淡出。
- **文字替换**：阅读页菜单「替换」可加规则（查找 / 替换为 / 正则 / 是否作用于标题 / 开关），作用范围可设「全部书籍」或「仅本书」，
  规则可编辑、删除、导入导出；改完回到阅读页自动按新规则重新排版。

验收记录：[`docs/ship/2026-12-27-v35-evidence/`](docs/ship/2026-12-27-v35-evidence/)
（大模型推荐理由、EPUB 文字替换、通知栏进度等没有在模拟器上肉眼验证，明细见该目录 README）。

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-27-v35-evidence/shots/37-feed-v2.jpg" width="230"><br>为你推荐：男频网文排前面</td>
    <td align="center"><img src="docs/ship/2026-12-27-v35-evidence/shots/18-catalog.jpg" width="230"><br>线上书库：155 本 + 标签 / 格式筛选</td>
    <td align="center"><img src="docs/ship/2026-12-27-v35-evidence/shots/46-download-done.jpg" width="230"><br>下载完成：额度 6 → 5</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-27-v35-evidence/shots/47-shelf-1984-cover.jpg" width="230"><br>书架里的《1984》带真封皮</td>
    <td align="center"><img src="docs/ship/2026-12-27-v35-evidence/shots/51-page-turn-simulation-drag.jpg" width="230"><br>仿真翻页：纸页折起</td>
    <td align="center"><img src="docs/ship/2026-12-27-v35-evidence/shots/55-replace-applied-chapter3.jpg" width="230"><br>文字替换：章节名变「T章节3」</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-27-v35-evidence/shots/48-feed-before-shuffle.jpg" width="230"><br>换一批前</td>
    <td align="center"><img src="docs/ship/2026-12-27-v35-evidence/shots/49-feed-after-shuffle-1.jpg" width="230"><br>换一批后（第 1 次）</td>
    <td align="center"><img src="docs/ship/2026-12-27-v35-evidence/shots/50-feed-after-shuffle-2.jpg" width="230"><br>换一批后（第 2 次）</td>
  </tr>
</table>

## v3.4.0 新增（2026-12-27）：推荐按口味 + 换一批 + 真翻页 + 听书高亮

- **推荐按口味**：分类词表补上「神墓 / 遮天 / 吞噬星空」这类男频网文，并单独分出「诗歌散文」；
  书库和下载成功的书自动记为「喜欢」，口味标签同步更新；推荐页每一段都按口味排序，段落顺序固定。
- **换一批**：页面最顶部下拉（空态、加载中、同步中也能拉）或点右上角刷新，都会换一批新书，与上一批重合不超过三分之一。
- **预载与流畅**：滑到离底部约一屏半自动取下一批并预热封面；两列懒加载；封面缓存上限 120 张。
- **封皮与豆瓣评分**：书库 / 下载记录的书也有 Z-Library 真封皮；卡片优先显示豆瓣评分（标「豆瓣」），没有才显示 zlib 评分（标「zlib」）；
  详情页显示豆瓣评分与评分人数；后台限速补齐（每本间隔 1.5 秒，失败的书 30 分钟后再试）。
- **搜索框**：额度条旁边直接搜 Z-Library，结果卡片带「下载」按钮。
- **阅读页**：新增「仿真」翻页（纸页折角）与翻页速度（150–600 毫秒）；在线书翻章有过渡并预取下一章；
  EPUB / PDF 翻页有过渡、排版设置即时生效；页眉页脚左中右三栏（章节名 / 时间 / 电量 / 页码 / 进度 / 书名）；九宫格点击区域；
  「上下翻页」不再禁掉横向滑动；自动阅读等动画播完再翻。
- **听书**：按段落读整章，正在读的段落文字换强调色；底部播放器面板（上一段 / 下一段 / 倍速 0.5–2.0 / 定时关闭 / 音色与引擎）；
  点正文任意段从该段开始读；朗读到别的页自动翻页；读完自动接下一章；锁屏与通知栏照旧可用。
- **移除成人过滤**：设置里不再有「隐藏 18+ 内容」和「查看词表」；「隐藏 CBZ 漫画」保留。

验收记录：[`docs/ship/2026-12-27-feed-reader-fixes-evidence/`](docs/ship/2026-12-27-feed-reader-fixes-evidence/)
（需要登录 Z-Library 账号的路径与中文语音播放在模拟器上没有实机验证，明细见该目录 README）。

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-27-feed-reader-fixes-evidence/shots/01-feed-home.jpg" width="230"><br>推荐页：搜索框 + 豆瓣评分标识</td>
    <td align="center"><img src="docs/ship/2026-12-27-feed-reader-fixes-evidence/shots/03-shuffle-after.jpg" width="230"><br>点刷新后换了一批</td>
    <td align="center"><img src="docs/ship/2026-12-27-feed-reader-fixes-evidence/shots/04-pulldown.jpg" width="230"><br>页面最顶部下拉换一批</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-27-feed-reader-fixes-evidence/shots/12-simulation-fold.jpg" width="230"><br>「仿真」翻页中间帧：纸页折起</td>
    <td align="center"><img src="docs/ship/2026-12-27-feed-reader-fixes-evidence/shots/09-settings-pageturn.jpg" width="230"><br>翻页方式 6 种 + 动画时长</td>
    <td align="center"><img src="docs/ship/2026-12-27-feed-reader-fixes-evidence/shots/10-settings-header-footer.jpg" width="230"><br>页眉页脚三栏 + 九宫格</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-27-feed-reader-fixes-evidence/shots/14-tts-highlight.jpg" width="230"><br>听书：正在读的段落换强调色 + 播放面板</td>
    <td align="center"><img src="docs/ship/2026-12-27-feed-reader-fixes-evidence/shots/16-detail-douban.jpg" width="230"><br>详情页：豆瓣评分与评分人数</td>
    <td align="center"><img src="docs/ship/2026-12-27-feed-reader-fixes-evidence/shots/06-search-need-login.jpg" width="230"><br>推荐页搜索框（未登录提示）</td>
  </tr>
</table>

## v3.3.0 新增（2026-12-26）：推荐页不再空白 + 阅读听书对齐多看 / 开源阅读

推荐页以前在安卓上是空白的（没有任何代码往书目 / 书架 / 下载记录里写数据）。现在打开推荐页会先在后台同步
Z-Library：先出「Z-Library 首页推荐」，登录后自动换成「为你推荐」（个人书库 + 下载历史 + Z-Recommend + 热门，
中文优先、已下载的不再出现）。同时新增授权与隐私开关（书库 / 下载历史 / 搜索词记录）、18+ 与 CBZ 漫画过滤、
豆瓣简介与高赞短评；下载改成后台任务，被反爬诱饵页拦住时自动换入口重试。
阅读与听书补上：书内全文搜索、EPUB / PDF 听书、音色与朗读引擎选择、听书定时关闭、锁屏 / 通知栏控制、
在线书换源、自定义字体。

验收记录：[`docs/ship/2026-12-26-zlib-feed-evidence/`](docs/ship/2026-12-26-zlib-feed-evidence/)
（需要真实 Z-Library 账号的路径没有实机验证，明细见该目录 README）。

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-zlib-feed-evidence/shots/01-feed-online.jpg" width="230"><br>推荐页：Z-Library 首页推荐（带来源标识）</td>
    <td align="center"><img src="docs/ship/2026-12-26-zlib-feed-evidence/shots/02-zlib-privacy.jpg" width="230"><br>授权与隐私：5 个开关</td>
    <td align="center"><img src="docs/ship/2026-12-26-zlib-feed-evidence/shots/03-clear-dialog.jpg" width="230"><br>清除已保存的历史（二次确认）</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-zlib-feed-evidence/shots/05-detail-douban.jpg" width="230"><br>详情页：豆瓣简介 + 高赞短评</td>
    <td align="center"><img src="docs/ship/2026-12-26-zlib-feed-evidence/shots/07-search-panel.jpg" width="230"><br>书内全文搜索（写明搜索范围）</td>
    <td align="center"><img src="docs/ship/2026-12-26-zlib-feed-evidence/shots/08-tts-menu.jpg" width="230"><br>听书：音色 / 朗读引擎 / 定时关闭</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-zlib-feed-evidence/shots/09-sleep-timer.jpg" width="230"><br>听书定时关闭</td>
    <td align="center"><img src="docs/ship/2026-12-26-zlib-feed-evidence/shots/10-font-import.jpg" width="230"><br>自定义字体导入</td>
    <td align="center"><img src="docs/ship/2026-12-26-zlib-feed-evidence/shots/04-cleared-snack.jpg" width="230"><br>清除后的结果提示</td>
  </tr>
</table>

## v3.2.1 修复（2026-12-26）：Z-Library 503「人机验证拦截」

原因与验收记录见
[`docs/ship/2026-12-26-mature-reader-evidence/`](docs/ship/2026-12-26-mature-reader-evidence/)。

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/21-v321-zlib-page.jpg" width="230"><br>Z-Library 页：获取最新网址返回 z-lib.by</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/22-v321-login-attempt.jpg" width="230"><br>点登录：界面不卡，显示「登录中…」</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/23-v321-login-not-503.jpg" width="230"><br>错误账号：提示「邮箱密码不对」而不是 503</td>
  </tr>
</table>

## v3.2.0 新增（2026-12-26）：阅读生涯 + 检测更新 + Star

「我的 → 阅读生涯」看累计时长、字数、读完本数、节约金额与徽章；书架顶部有同样的小卡片。
「我的 → 更新与支持」在「关于」下面：检测更新走 GitHub 最新版本，点 Star 打开项目主页。
原图与验收记录见
[`docs/ship/2026-12-26-mature-reader-evidence/`](docs/ship/2026-12-26-mature-reader-evidence/)。

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/12-v320-settings-bottom.jpg" width="230"><br>设置拉到底：关于 + 检测更新 + 点 Star</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/13-v320-check-update.jpg" width="230"><br>检测更新：已是最新版本</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/14-v320-shelf-card.jpg" width="230"><br>书架顶部：已读时长 · 读完本数 · 节约金额</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/15-v320-achievements.jpg" width="230"><br>阅读生涯：四个大数字 + 连续天数</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/16-v320-achievements-badges.jpg" width="230"><br>17 枚徽章（未解锁显示进度）</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/17-v320-achievements-words.jpg" width="230"><br>读几页后累计字数增加</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/18-v320-llm-dialog.jpg" width="230"><br>大模型表单：文字不再压边框</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/19-v320-zlib-fields.jpg" width="230"><br>Z-Library 输入框修复</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/20-v320-star-browser.jpg" width="230"><br>点 Star 打开项目主页</td>
  </tr>
</table>

## v3.1.1 修复（2026-12-26）

八条反馈里的第 1 / 2 / 3 / 5 / 8 条在这一版修完（第 4 条「阅读生涯」、第 6 / 7 条按计划在下一批做）。
原图与验收记录见
[`docs/ship/2026-12-26-mature-reader-evidence/`](docs/ship/2026-12-26-mature-reader-evidence/)。

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/01-tabbar-shelf.jpg" width="230"><br>胶囊栏：选中高亮占满整格</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/02-feed-no-buttons.jpg" width="230"><br>推荐页：没有任何加载按钮</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/03-feed-exhausted.jpg" width="230"><br>滑到底：已经到底了，下拉可重新开始</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/04-reader-cutout-footer.jpg" width="230"><br>挖孔屏：正文避开摄像头 + 页脚页码</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/05-turn-mid-animation.jpg" width="230"><br>翻页动画中间帧（新页不透明，无重影）</td>
    <td align="center"><img src="docs/ship/2026-12-26-mature-reader-evidence/shots/07-zlib-offline-error.jpg" width="230"><br>获取网址失败：中文原因，界面不卡</td>
  </tr>
</table>

## v3 原生版界面

下面是 2026-12-26 在安卓模拟器上做验收时截的图（原图与验收记录见
[`docs/ship/2026-12-26-android-legado-reader/`](docs/ship/2026-12-26-android-legado-reader/)）。

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/01-shelf.jpg" width="230"><br>书架（开源阅读样式）</td>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/02-detail-intro.jpg" width="230"><br>书籍详情：推荐理由 + 豆瓣简介</td>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/03b-detail-price.jpg" width="230"><br>书籍详情：出版信息 + 当当价格</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/04-reader-menu.jpg" width="230"><br>阅读器（开源阅读式菜单）</td>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/05-reader-settings.jpg" width="230"><br>阅读设置（字号 / 行距 / 段距 / 页边距）</td>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/06-reader-toc.jpg" width="230"><br>目录（章节搜索）</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/07-reader-progress.jpg" width="230"><br>进度（页码 / 百分比 / 时间轴）</td>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/09-settings-dir.jpg" width="230"><br>设置（四级目录）</td>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/10-zlib.jpg" width="230"><br>Z-Library（登录 / 网址 / 下载）</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/11-llm.jpg" width="230"><br>大模型服务商</td>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/12-llm-add.jpg" width="230"><br>新增大模型服务商</td>
    <td align="center"><img src="docs/ship/2026-12-26-android-legado-reader/shots/08-shelf-longpress.jpg" width="230"><br>书架长按菜单</td>
  </tr>
</table>

桌面端（2026-12-26 验收，浏览器演示模式，原图与记录见
[`docs/ship/2026-12-26-desktop-legado-reader/`](docs/ship/2026-12-26-desktop-legado-reader/)）：

<table>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-desktop-legado-reader/shots/01-shelf-grid.jpg" width="360"><br>书架（开源阅读样式）</td>
    <td align="center"><img src="docs/ship/2026-12-26-desktop-legado-reader/shots/03-reader-menu.jpg" width="360"><br>阅读器（开源阅读式菜单）</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/ship/2026-12-26-desktop-legado-reader/shots/04-reader-settings.jpg" width="360"><br>阅读设置</td>
    <td align="center"><img src="docs/ship/2026-12-26-desktop-legado-reader/shots/05-reader-toc.jpg" width="360"><br>目录（当前章高亮）</td>
  </tr>
</table>

桌面端（Tauri 2 + 静态前端）本次不提供安装包，可源码运行：`cargo install tauri-cli --version "^2" && cargo tauri dev`。

---

## 它能干什么

| 功能 | 说明 |
|---|---|
| **每日书单** | 按你的 Z-Library 书库、下载历史、Z-Recommend 推荐和豆瓣榜单，每天算出一批新书；**热路径纯本地计算，约 0.1 秒** |
| **自定义本数** | 后台可设每天推荐几本（1–50），来源配额按你的口味权重自动缩放 |
| **多维标签** | 一本书打 6 个维度、5–10 个标签（题材/基调/节奏/时代/受众/主题），不是单一分类 |
| **口味反馈** | 点 👍 / 🚫，**每本书命中的每个标签**都按权重加减，踩掉立刻从候选池补一本上来 |
| **换一批** | 书单页一键从候选池换一组没看过的书，已点赞的会保留 |
| **线上书库目录** | 点标签就能浏览自己线上书库的分类目录，支持搜索和分页 |
| **一键下载** | 勾选 / 全选 / 反选后一次下载，按**可配置的格式优先级**挑版本，存到本地下载目录 |
| **后台管理** | 网页后台：登录 Z-Library、绑邮箱、配大模型、改进度、看历史 |
| **自动找入口** | Z-Library 域名老变，内置入口探测；配合 Magic Email 可用邮箱自动取新地址 |
| **大模型接入** | 支持任意 OpenAI 兼容接口（DeepSeek / Kimi / 通义 / Ollama…）和 Anthropic，用来生成推荐理由 |
| **安卓客户端** | Flutter 原生 App + **Rust 核心（FFI）**，完全离线运行、不依赖任何服务器；三栏界面（书架 / 推荐图书 / 我的）、开源阅读样式书架、照开源阅读重做的阅读器（五种翻页、目录、书签、进度、夜间、自动阅读、听书）、书内全文搜索、EPUB / PDF 听书、音色与朗读引擎选择、听书定时关闭、锁屏 / 通知栏控制、在线书换源、自定义字体、推荐卡片点开书籍详情（豆瓣简介 / 高赞短评 / 当当价格 / 一键从 Z-Library 下载）、推荐页自动同步 Z-Library 推荐与个人书库、授权与隐私开关（书库 / 下载历史 / 搜索词）与 CBZ 漫画过滤、设置里可登录 Z-Library 与配置大模型 |

---

## 快速开始

### 方式一：一键脚本（推荐）

**macOS / Linux**
```bash
git clone https://github.com/NeoHou-sudo/daily-books.git
cd daily-books
bash scripts/start.sh
```
macOS 也可以直接双击 `scripts/启动.command`。

**Windows**
```bat
git clone https://github.com/NeoHou-sudo/daily-books.git
cd daily-books
scripts\start.bat
```

脚本会自动建虚拟环境、装依赖、装浏览器内核（首次约 150MB），然后启动服务。

### 方式二：手动

```bash
python -m venv .venv && source .venv/bin/activate    # Windows: .venv\Scripts\activate
pip install -e .
python -m playwright install chromium
daily-books serve --port 8000
```

### 打开后台

浏览器访问 **http://127.0.0.1:8000/admin**，第一次会让你设一个管理密码
（出于安全考虑，**首次初始化只能在本机进行**；之后用手机连局域网是正常的），然后：

1. **#zlib** → 填 Z-Library 邮箱密码登录（会验证一次并读取今日额度）
2. **#zlib** → 「导入线上书库」上传你的书库快照 JSON，目录和推荐才有数据
3. **#settings** → 设置每天推荐几本
4. 回到 **/** 看今天的书单，勾选后点「下载选中」

---

## 书库快照怎么来

推荐和目录都基于你的 Z-Library 线上书库元数据（只有书名、作者、年份、评分，**不含任何下载链接和密码**）。
仓库里不带任何个人数据，需要你自己导入：

- 用旧版 `legacy/reading/refresh_zlib.py` 生成 `zlib_online.json`，然后在后台「导入线上书库」上传
- 或者自己写脚本抓取，只要 JSON 里有 `library` 数组（每项至少含 `title`）即可

导入后，`GET /api/catalog/tags` 会按分类聚合成标签，前台点标签就能浏览。

---

## 口味反馈：让书单越用越准

推荐跑偏的常见原因是「个性化候选池枯竭」——推荐源里的书你都有了，算法只好拿大众榜单凑数。
这个项目用三层机制解决：

### 1. 配额按口味权重分配

男频网文 46% / 悬疑 14% / 心理 13% / 历史 12% / 文学 11% / 学习考证 6% / 商业财会 5% / 科幻 4%，
不再是写死的「热门 2 + 推荐 5 + 豆瓣 3」。豆瓣这类无个性化来源最多占 30%，且只能补缺口。

### 2. 一本书不是一个分类，是 5–10 个标签

每本书从 **6 个维度**打标：

| 维度 | 例子 |
|---|---|
| 题材 genre | 玄幻、仙侠、悬疑、推理、科幻、历史、心理、商业… |
| 基调 tone | 热血、冷峻、黑暗、治愈、沉重、理性… |
| 节奏 pace | 快节奏、慢热、日常流、单元剧 |
| 时代 era | 古代、民国、现代、未来、架空 |
| 受众 audience | 男频、女频、大众、青少年 |
| 主题 theme | 成长、复仇、权谋、爱情、生存、探索、知识… |

标签从书名/作者/分类用规则匹配得到（不依赖网络），互斥维度（基调/节奏/时代/受众）各只取一个，
避免出现「快节奏 + 慢热」这种矛盾组合。实测一本《剑来》→ 仙侠 / 男频 / 架空 / 热血 / 慢热。

### 3. Thompson Sampling 学口味

每个标签独立维护一个 **Beta(α, β) 分布**：α 是「喜欢这个标签的次数」，β 是「不喜欢的次数」。

- 点赞 → 这本书命中的**每个标签** α 都增加（主标签 +1.0，次标签 +0.6）
- 点踩 → β 增加，且强度更大（×1.6），因为负反馈更明确
- 打分时从分布**采样**，不是取期望 → 没见过的标签方差大，偶尔会被采样成高分，**天然带探索**

选这个而不是协同过滤/矩阵分解，是因为场景是**单用户 + 即时反馈**：没有多用户协同数据，
LightFM 那类方法用不上；而 LinUCB 要固定维度、解矩阵，调参重。
Beta 分布零依赖、可解释、能直接对应到「这个标签你偏好了多少」。
（参考实现：[david-cortes/contextualbandits](https://github.com/david-cortes/contextualbandits)、
[contextual-bandits](https://github.com/topics/contextual-bandits)）

### 4. 候选池：踩完自动补位 + 换一批

生成书单时会同时算出一个**候选池**（书单数量 × 3，已打分排序）：

- 点「不感兴趣」→ 那本从书单移除，**立刻从池子里补一本上来**，数量不掉
- 点「换一批」→ 从池子里随机换一组，已点赞的书会保留

随机而不是取 top，是为了让口味模型能探索到新方向——不然永远只会推那几本高分书。

---

## 安卓客户端（完全本地、不需要服务器）

`mobile/` 是 Flutter 工程，**v3 起是离线本地版**：推荐 / 书库 / 书源 / 听书 / 备份都在 Rust 核心
（`crates/`）里，通过 FFI 打进 APK，所有计算在本机完成，不连接电脑、不需要任何后端服务。

- **装 APK**：到本仓库的 **Releases** 页面下载 `app-release.apk`
- **自己构建**：装好 Flutter 后 `cd mobile && flutter pub get && flutter test && flutter build apk --release`
- **或者用 GitHub Actions**：推送到 main 后到 Actions 里下载 artifact（`.github/workflows/android.yml`）

### 数据怎么到手机上

书库、豆瓣候选、口味反馈、历史书单在电脑端已经有一份。在电脑后台 **#设置 → 安卓离线数据 → 导出安卓离线数据（JSON）**，
或直接打开 `http://127.0.0.1:8000/api/export/bundle` 保存 `daily-books-bundle.json`。
把文件传到手机，在 App **设置 → 本机数据 → 导入桌面数据** 选择即可（纯本地解析，127 本书约 30 ms）。
也可以复制 JSON 后用「从剪贴板粘贴 JSON」。**导出包不含任何账号、密码或密钥。**

### 手机上能做什么

- 每日书单：本机毫秒级生成（首次无缓存也只要几十毫秒）
- 多维标签 + 口味反馈：点「喜欢 / 不感兴趣」，踩掉自动补位（可关）；口味模型与本机持久化
- 换一批：从候选池换一组
- 书库目录：分类标签 + 格式筛选（EPUB/PDF/…）+ 搜索 + 分页
- 设置：每日本数、探索比例、导入数据、重置口味
- 下载：点击书目里的 **打开下载页** / 下载选中，会调用系统浏览器打开 Z-Library 页面，
  由浏览器完成下载。**不需要服务器**（Z-Library 的登录/下载令牌有 JS 挑战与反爬，
  纯 HTTP 在手机上无法完成；浏览器是唯一可靠路径）。

本机数据保存在 App 私有目录 `daily_books_state.json`。核心引擎代码在
`mobile/lib/core/`（taxonomy / tags / taste / engine），纯 Dart、零 Flutter 依赖，
可用 `flutter test` 验证（`mobile/test/engine_test.dart`）。

---

## 后台功能一览

| 分区 | 能做什么 |
|---|---|
| **#zlib** | 登录/退出 Z-Library、看今日剩余额度、刷新入口地址、导入线上书库、看目录统计 |
| **#mail** | 添加邮箱（SMTP+IMAP）、测试连通性、发 Magic Email 自动获取最新 Z-Library 入口 |
| **#llm** | 添加大模型（OpenAI 兼容 / Anthropic）、测试连通性、启用停用 |
| **#settings** | 每日推荐本数、**下载格式优先级（拖动排序 + 每项开关）**、是否启用大模型、标签级口味与重置 |

### Magic Email 是怎么取入口的

Z-Library 官方提供 `blackbox@z-library.so`：给它发任意邮件，几分钟内会收到一封带**你专属入口地址**的回信。
本项目用你绑定的邮箱发信，再用 IMAP 轮询收件箱，把回信里的入口地址提取出来并设为当前入口。
这是官方认可的渠道，比猜镜像域名可靠。

---

## 数据与隐私

- **管理密码**用 PBKDF2-HMAC-SHA256（24 万轮）加盐哈希存储，不存明文。
- **Z-Library 密码、邮箱密码、大模型 API Key** 用 Fernet（AES-128-CBC + HMAC）加密后落库，
  主密钥在数据目录的 `secret.key`（权限 600），首次启动自动生成。
- 前端**永远拿不到明文**密钥，列表里只显示 `sk-********cdef` 这种脱敏串（只保留前后 3 位）。
- 服务默认只监听 `127.0.0.1`。
- 仓库自带凭证扫描器 `scripts/check_secrets.py`，CI 每次提交都会跑；运行数据（数据库、书库快照、
  下载历史）全部在 `.gitignore` 里。

数据目录位置：

| 系统 | 路径 |
|---|---|
| Windows | `%APPDATA%\DailyBooks` |
| macOS | `~/Library/Application Support/DailyBooks` |
| Linux | `~/.local/share/daily-books` |

可用 `DAILY_BOOKS_HOME` 环境变量改；下载目录用 `DAILY_BOOKS_DOWNLOADS` 改（默认 `~/Downloads`）。

---

## 项目结构

```
daily-books/
├── backend/app/
│   ├── main.py            FastAPI 入口
│   ├── cli.py             命令行：serve / import / version
│   ├── config.py          跨平台数据目录与设置
│   ├── db.py              SQLite（设置/密钥/反馈/目录/下载记录）
│   ├── security.py        加密、密码哈希、会话
│   ├── schemas.py         请求模型
│   ├── api/               接口层（auth/settings/zlib/mail/llm/books/catalog/download/feedback/pages）
│   ├── services/          业务层（zlib_client/zlib_door/magic_email/recommender/catalog/taxonomy/llm/feedback）
│   └── static/            网页前端（书单 / 目录 / 后台）
├── backend/tests/         pytest 用例
├── mobile/                Flutter 安卓客户端（纯 Dart 本地引擎，离线运行）
├── legacy/                旧版实现（已脱敏，仅作参考）
├── docs/API.md            接口契约
├── docs/PERFORMANCE.md    性能报告（156s → 0.1s 的诊断与实测）
└── scripts/               一键启动脚本、凭证扫描器
```

技术栈：Python 3.10+ / FastAPI / SQLite / Playwright / Flutter。
除 Playwright 需要浏览器内核外，没有别的系统依赖。

---

## 开发

```bash
pip install -e ".[dev]"
pytest -q                      # 后端测试
ruff check backend             # 风格检查
python scripts/check_secrets.py # 凭证扫描
```

接口契约见 [docs/API.md](docs/API.md)，改动接口请同步更新它。

### 性能与验证

```bash
.venv/bin/python scripts/bench.py                          # 服务层基准
.venv/bin/python scripts/bench.py --http --password ...    # 本机 HTTP 接口基准
.venv/bin/python -m pytest backend/tests/ -q               # 后端测试
cd mobile && flutter test                                  # 本地引擎测试（纯 Dart 逻辑）
```

详见 [docs/PERFORMANCE.md](docs/PERFORMANCE.md)。

### 发版流程（v3）

版本号在三个地方保持一致（v3 没有 `backend/` 目录）：

- `Cargo.toml` 的 `[workspace.package] version`
- `src-tauri/tauri.conf.json` 的 `version`
- `mobile/pubspec.yaml` 的 `version`（`+` 后面是安卓版本号，每次发版递增）

每次发版走完这四步：

```bash
# 1. 升版本号（上面三处）

# 2. 在 CHANGELOG.md 顶部加一节，写清新增 / 修复 / 已知问题

# 3. 跑完本地检查
cargo test --workspace --exclude dailybooks-desktop
cd mobile && flutter test && cd ..
python3 scripts/check_secrets.py

# 4. 提交、打 tag、发版（release 事件会触发 Android 构建并自动把 APK 挂到 Release）
git add <具体文件>          # 不要用 git commit -a
git commit -m "feat: ..."
git push origin main          # origin 为 SSH 地址
git tag -a v3.0.0 -m "..."
git push origin v3.0.0
gh release create v3.0.0 --notes-file /tmp/notes.md --verify-tag

# 5. 更新 README：功能表、版本描述，并把当次验收截图放进「原生版界面」一节
```

安卓的 Rust 动态库（`mobile/android/app/src/main/jniLibs/`）不入库，CI 会用 `scripts/build_android_rust.sh` 重新编译。

---

## 常见问题

**Q：提示找不到浏览器 / 下载失败说「返回网页而非文件」**
A：先跑 `python -m playwright install chromium`。如果本机已有 Edge/Chrome，可用
`DAILY_BOOKS_BROWSER=/path/to/chrome` 指定。

**Q：额度显示 0，还能下载吗**
A：不能。Z-Library 每天有下载上限（通常是 10 本），额度用完时下载按钮会被后端拒绝并提示剩余额度，
书单本身仍可浏览。额度每天自动重置。

**Q：登录 Z-Library 失败**
A：先到后台 #zlib 点「刷新入口地址」，或在 #mail 用 Magic Email 取最新入口。域名经常变。

**Q：手机连不上电脑**
A：后端要用 `--host 0.0.0.0` 启动，手机和电脑在同一局域网，并在 App 里填电脑的局域网 IP。
Windows 记得放行防火墙。

---

## 许可

**GPL-3.0**（v3.8.0 起；v3.7.0 及以前是 MIT）。见 [LICENSE](LICENSE)。

原因：v3.8.0 的仿真翻页（TXT / 在线书）移植了开源阅读分支 `HapeLee/legado-with-MD3` 的卷曲翻页算法，
该仓库是 GPL-3.0，按 GPL 的「传染」规则，本仓库整体随之改为 GPL-3.0。移植的文件与来源记在 [NOTICE](NOTICE)。
别人拿到安装包时，你有义务提供对应源码（本仓库即源码）。

书单里的书籍信息来自 Z-Library、豆瓣等公开渠道，仅供个人选书参考。
请遵守你所在地区的版权法规，支持正版购买。

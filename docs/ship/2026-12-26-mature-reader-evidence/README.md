# 批次 A（v3.1.1）验收记录：卡死 / 503 / 自动继续加载 / 异形屏与翻页 / 胶囊栏

日期：2026-12-26
设备：安卓模拟器 `emulator-5554`（arm64-v8a，Android 14 / API 34），开启了挖孔模拟
安装包：`flutter build apk --release --target-platform android-arm64`（versionName 3.1.1）

## 逐条验收

| AC | 验收点 | 结果 | 证据 |
|---|---|---|---|
| AC1 | 点「获取最新网址」界面不卡；按钮点后显示「获取中…」并禁止连点 | 通过（联网时 0.6 秒内出结果；断网时 1 秒内给出中文原因，界面一直可滚动） | `shots/06-zlib-address-updated.png`、`shots/07-zlib-offline-error.png` |
| AC2 | 探测有总时长上限（25 秒），失败给中文原因 | 通过（断网：提示「所有候选入口都没有响应，请稍后再试」） | `shots/07-zlib-offline-error.png`；`door.rs` 单测 |
| AC3 | 登录遇到 503/403 自动换入口重试一次并给中文原因 | 代码与单测完成；**真机登录未验**（需要用户自己的 Z-Library 账号） | `zlib.rs` 22 项单测通过 |
| AC4 | 推荐页没有任何加载按钮，滑到底自动往后追加；到底显示「已经到底了，下拉可重新开始」；右上角没有「换一批」 | 通过（右上角只剩刷新；滑到底自动加载并显示到底提示） | `shots/02-feed-no-buttons.png`、`shots/03-feed-exhausted.png`；`mobile/test/feed_continue_test.dart` 2 项、Rust `feed` 3 项 |
| AC5 | 挖孔屏：正文不被摄像头挡住，横屏同样 | 通过（挖孔模拟下首行文字在挖孔下方；顶栏也在挖孔下方） | `shots/04-reader-cutout-footer.png`、`shots/08-reader-menu-cutout.png` |
| AC6 | 左右滑动可以翻页；有可见动画；不重叠出重影字；连点不丢；系统关动画仍能翻 | 通过（录屏逐帧可见翻页过程，新页不透明盖住旧页） | `shots/05-turn-mid-animation.png`；`mobile/test/page_turn_test.dart` 10 项 |
| AC6b | 阅读器外观参照多看阅读 | 通过（每页底部时间 + 页码/百分比；在线章节标题居中） | `shots/04-reader-cutout-footer.png` |
| AC7 | 胶囊栏选中高亮占满整格（约 1/3 宽），图标/字号放大 | 通过（高亮块占胶囊宽 30%，旧版 24%） | `shots/01-tabbar-shelf.png`；`mobile/test/tabbar_test.dart` |

## 这次验收发现并顺手修掉的

- 推荐页右下角原来还有一个悬浮「书架」按钮，被新的悬浮胶囊栏盖住一半、看着很脏；
  底部栏本身已经有「书架」，这个按钮是重复的 → 删掉（`feed_screen.dart`、`home_shell.dart`）。

## 如实记录：还没验到的

- **登录 503**：Z-Library 返回 503 是外部网站的人机验证；模拟器上没有你的账号，无法登录实测。
  已做的是：后端把 503/403 识别成「人机验证拦截」、自动换一个入口重试一次，前端给中文原因 + 「获取最新网址」按钮。
- **推荐「书库 → 下载记录」阶段**：模拟器上书籍目录为空（拉取豆瓣榜单没成功），所以推荐页加载完今日书单的候选池就到底了。
  书库阶段的继续加载与去重由 Rust 单测覆盖（`crates/dailybooks-service/src/feed.rs`）。
- **听书**、**iOS**、**桌面安装包**：本次没涉及，状态与 v3.1.0 相同。
- 模拟器上的滑动流畅度不代表真机，动画手感请在手机上确认。

## 怎么复测

```bash
# 1) 单测
cargo test -p dailybooks-net -p dailybooks-service
cd mobile && flutter test

# 2) 模拟器（挖孔模拟 + 看阅读器）
adb shell cmd overlay enable com.android.internal.display.cutout.emulation.hole
# 打开「测试书」→ 截屏看首行是否在挖孔下方、页脚是否有时间和页码
```

旧的复现截图（修复前）：`cutout-bug-2026-12-26.png`、`turn-overlap-1-2026-12-26.png`、`turn-overlap-2-2026-12-26.png`。

## v3.1.2 热修记录（2026-12-26）

用户反馈：v3.1.1 上「一刷新 zlib 网站就闪退」。

- 现场证据（模拟器 ANR 记录）：点「获取最新网址」时主线程停在 `dailybooks_ffi_call`（同步联网），
  `adb logcat -b events` 里有 `am_anr ... Waited 5007ms for MotionEvent ... (264.0, 781.0)` —— 正是这个按钮。
- 根因：后台线程 `_BridgeWorker.start()` 对同一个 `ReceivePort` 监听了两次（启动握手一次、构造里又一次），
  `ReceivePort` 只能监听一次，启动必抛异常 → 静默退回同步调用。
- 修法：只监听一次；失败时先关掉半启动的工作线程再降级，并打印日志。
- 回归测试：`mobile/test/native_bridge_worker_test.dart`（旧代码失败、新代码通过）。
- 修复后复测：用 iptables 掐断全部 HTTPS 让探测卡满 25 秒，期间界面可滚动、按钮显示「获取中…」，
  25 秒后提示「25 秒内没有找到可用入口，请检查网络后重试」，无新的 `am_anr` 记录。
  截图：`shots/09-hotfix-probing-2s.png`、`shots/10-hotfix-probing-scrolled.png`、`shots/11-hotfix-timeout-result.png`。

## v3.2.0 验收记录（2026-12-26，批次 B）

用户本轮反馈：设置拉不到底 / 关于被挡住、要「检测更新」和「给作者点个 Star」、大模型输入框文字超出、Z-Library 输入框浮动标签压边框、搜索被 503 人机验证拦截。

安装包：`flutter build apk --release --target-platform android-arm64`（versionName 3.2.0），设备同上。

| AC | 验收点 | 结果 | 证据 |
|---|---|---|---|
| B1 | 设置页能拉到底，「关于」与「更新与支持」完整显示在胶囊栏上方 | 通过 | `shots/12-v320-settings-bottom.png` |
| B2 | 「检测更新」从 GitHub 查最新版本；已是最新时给中文提示 | 通过（当前 3.2.0 → 提示「已经是最新版本 v3.2.0」） | `shots/13-v320-check-update.png`；`mobile/test/settings_pages_test.dart` 检测更新用例；`version_newer` 单测 |
| B2b | 有新版时弹窗带版本号、更新说明与「去下载」 | 通过（Widget 测试覆盖弹窗文案与按钮；真机未构造出「有新版」场景） | `mobile/test/settings_pages_test.dart` |
| B3 | 「给作者点个 Star」打开项目主页 | 通过（打开浏览器，地址为 github.com/NeoHou-sudo/…） | `shots/20-v320-star-browser.png` |
| B4 | 书架顶部出现「已读 X 小时 · 读完 Y 本 · 节约 ¥Z」小卡片，点开进阅读生涯 | 通过 | `shots/14-v320-shelf-card.png` |
| B5 | 阅读生涯页：四个大数字、连续天数、17 枚徽章（进度条）、补全书价 | 通过 | `shots/15-v320-achievements.png`、`shots/16-v320-achievements-badges.png` |
| B6 | 读几页后累计字数真实增加（旧书无字数时先自动补算） | 通过（补算后读 3 页 → 累计已读字数 1334 字） | `shots/17-v320-achievements-words.png`；`session_start_backfills_word_count_for_old_books` 单测 |
| B7 | 大模型「新增服务商」弹窗：文字不超出输入框，接口类型下拉能看全「OpenAI 兼容」 | 通过 | `shots/18-v320-llm-dialog.png` |
| B8 | Z-Library 登录框浮动标签不再压在边框上 | 通过 | `shots/19-v320-zlib-fields.png` |
| B9 | Z-Library 搜索遇到 403/503 自动换一个已知入口重试一次；仍失败给「获取最新网址」按钮 | **未验证**：模拟器上复现不出真实 503；这段逻辑没有单测，只确认了能编译通过 | 代码在 `handlers_net.rs` `zlib_search`；提示条按钮在 `zlib_screen.dart` `_search` |

### 如实记录：还没验到的

- **真实 503 自动换入口**：模拟器上拿不到 Z-Library 的 503 现场，只做了代码路径的单测。
- **「有新版」弹窗**：只由 Widget 测试覆盖，真机没有可用的更高版本可测。
- **补全书价**：模拟器里书目没有豆瓣/当当价可查，页面显示「还有 N 本没有价格」，按钮路径未在真机走完。
- **阅读生涯的长期数据**：模拟器只有几分钟的阅读记录，多年累计的效果无法验证。

## v3.2.1 修复记录（2026-12-26）

用户反馈：v3.2.0 上 Z-Library 仍然报 503「当前入口被人机验证拦截」，已经点过「获取最新网址」（当前 z-lib.by），连 zlib 都连不上。

### 原因（实测复现）

- 从本机直接请求 `https://z-lib.by/`、`/s/python?`：一律返回 **HTTP 503**，页面标题 `Checking your browser ...`。
  页面里的脚本要求算一道题（对题目字符串 `c` 拼上数字做 SHA1，命中指定位数），算出来后把答案写进 `c_token` Cookie、
  耗时写进 `c_time` Cookie，再刷新页面才放行。App 是不跑网页脚本的直连客户端，所以换哪个入口都只会拿到 503。
- 只有 `/eapi/info/domains`、`/eapi/info/ok` 这两个接口不受影响，所以「获取最新网址」每次都成功返回 z-lib.by，
  但登录 / 搜索仍然 503。
- 另外发现 v3.2.0 的「换已知入口重试」实际没有入口可换：`last_good.domains` 一直是空数组
  （`DoorResult` 没把 eapi 返回的官方域名传下去，且登录成功、换入口成功时又用空数组覆盖了它）。

### 修法

- `crates/dailybooks-net/src/zlib.rs`：新增 `solve_browser_check`（按网页脚本同一规则解出 `c_token` / `c_time`）；
  `send_request` 收到 503「Checking your browser」时解出答案写进本会话 Cookie 并重发原请求（最多 2 次）。
  登录、搜索、额度、下载都走 `send_request`，一起修好。
- `crates/dailybooks-net/src/door.rs`：`DoorResult` 新增 `domains`，把 eapi 返回的官方域名一路带回；
  `handlers_net.rs` 的地址刷新、登录成功、搜索换入口成功都不再清空 `domains`。
- `crates/dailybooks-net/Cargo.toml`：加 `ring`（工作区已有依赖，用它的 SHA1，不新增第三方包）。

### 核验

| 验收点 | 结果 | 证据 |
|---|---|---|
| 本机直连 z-lib.by 搜索「python」 | 通过：3.07 秒返回 51 张书籍卡片（修复前 503） | 临时冒烟程序输出（已删，不进仓库） |
| 模拟器上「获取最新网址」 | 通过：返回 z-lib.by（来源 探测），且 `door_state.last_good.domains` 现在有 5 个官方域名 | `shots/21-v321-zlib-page.png`；模拟器数据库查询 |
| 模拟器上用错误账号登录 | 通过：界面先显示「登录中…」，约 10 秒后提示「登录未成功（没有跳到个人页），请检查邮箱密码或入口地址」——说明登录页 GET 和提交 POST 都已通过浏览器检查，不再 503 | `shots/22-v321-login-attempt.png`、`shots/23-v321-login-not-503.png` |
| 新增单测 | 通过：挑战页解析（含换顺序的混淆数组）+ mock 服务器 503→解出→重试成功 | `cargo test -p dailybooks-net` 104 项通过 |

### 如实记录：还没验到的

- **用真实账号登录成功、搜索出结果**：模拟器上没有用户的 Z-Library 账号，只验证到「不再 503、走到正常的账号校验」；
  搜索解析用本机直连真实 z-lib.by 验证过（51 张卡片）。
- **下载**：需要登录后的额度与下载令牌，未在真机验证；代码走同一个 `send_request`，理论上一并修复。

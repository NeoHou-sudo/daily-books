# 性能：书单生成从 156 秒到 ~0.1 秒

> 目标：**提效 100 倍**，同时把安卓端改成**完全本地运行**（不依赖任何服务器）。
> 下面每一条都有实测数据，可以用 `scripts/bench.py` 复现。

## 一句话结论

| 指标 | 优化前 | 优化后 | 提升 |
|---|---:|---:|---:|
| `generate(20)`（启用大模型时） | **156.2 s** | **0.12 s** | **≈1300×** |
| `POST /api/books/refresh`（HTTP，20 本） | 156 s ~ 274 s | **88–125 ms** | 1200–3100× |
| `GET /api/books/today`（缓存命中） | 数秒~数十秒（触发补位/重算时） | **6.4 ms** | >100× |
| `GET /api/catalog`（分页 24 本） | ~60 ms | **9 ms** | ~7× |
| 后端全量测试 `pytest` | 124 s | **10.7 s** | 11× |
| 安卓本地引擎（纯 Dart）`generate(20)` | — | **54–83 ms** | 本机离线 |
| 安卓端导入桌面 bundle（127 本/136 豆瓣） | — | **34 ms** | — |
| 安卓端 `todayBooklist` / 点踩补位 / 换一批 | — | **0 ms / 11–19 ms / 7–13 ms** | — |

> 156.2 s 是改造前在本机实测的 `recommender.generate(20)`：其中
> `build_with_pool` 只花 0.07 s，`ratings.attach_many` 0.15 s，**`enrich_why` 同步调用大模型花了 155.92 s**。
> 也就是说：**推荐算法本身早就只需要几十毫秒，慢的全部是同步等外部服务。**

## 瓶颈诊断（优化前）

| 阶段 | 耗时 | 说明 |
|---|---:|---|
| `build_with_pool`（候选构建 + 配额 + 口味采样） | 0.07 s | 纯本地计算，本来就不慢 |
| `ratings.attach_many` | 0.15 s | 本地查缓存；但缓存未命中时会抓外站（最多 20 s 预算） |
| `enrich_why`（大模型推荐理由） | **155.92 s** | 同步 HTTP 调 LLM，慢且不稳定 |
| `build_search_candidates` | 0.01 s（缓存命中） | 缓存未命中时每词起 Playwright 抓 Z-Library，约 40 s/词，6 词 = 240 s |
| `load_douban_pool` | 最高可达数秒 | 缓存过期会**在热路径里**抓豆瓣；且 `_douban_from_pool` 每本书都重读一遍 44 KB JSON |

**结论：100 倍的提升不需要换语言或重写算法，只需要把「同步外部 I/O」全部移出热路径。**

## 做了什么

### 1. 热路径 100% 本地、纯 CPU

`recommender.generate()` 现在只读本地数据：

- 书库/下载历史 ← SQLite
- Z-Recommend / 热门搜索 ← 快照（`door_state`）
- 豆瓣候选 ← 本地缓存（不会触发抓取）
- 搜索候选 ← 只读 `search_cache`（**不再起 Playwright**）
- 多源评分 ← `allow_remote=False`，只用本地已有分数

### 2. 大模型推荐语改为后台生成

- 书单立即返回（`why_source: "template"`，用本地模板文案）。
- `schedule_llm_reasons()` 起一个 daemon 线程调 LLM，生成后重新读取当天书单，只替换
  `why` 字段 —— **不会覆盖用户期间的换一批/口味反馈**；同一天同时只跑一个任务；
  失败保留模板，不重试、不阻塞。
- API 响应时间与 LLM 完全解耦：实测返回后 1–2 秒，`/api/books/today` 里的 `why_source` 会变成 `"llm"`。

### 3. 搜索缓存跨天复用 + 显式预热

- `search_cache` 不再绑定单日：同一关键词 **7 天内**的结果直接复用（`SEARCH_CACHE_DAYS`）。
- `build_search_candidates(..., allow_network=False)` 是默认值：**热路径永远不搜**。
- 需要补充候选供给时显式运行：
  ```bash
  daily-books warm            # 最多预热 6 个搜索词（起浏览器，慢）
  daily-books warm --douban   # 顺便刷新豆瓣候选池
  ```
- 没缓存就不补搜索候选，书单照样能出（只用已有的 Z-Library 快照 + 豆瓣池）。

### 4. 豆瓣缓存进程内 memo + 只读本地

- `load_douban_pool()` 默认 `allow_fetch=False`：只读本地 JSON，不再因为缓存超过 6 小时
  就在书单生成里抓豆瓣。刷新用 `refresh_douban_pool()`（`daily-books warm --douban`）。
- `_read_douban_cache()` 用 `(路径, mtime_ns, size)` 做进程内 memo，文件没变就不重新解析。
- `ratings.attach_many()` 只加载一次豆瓣池（以前每本书都读一次，20 本就多花 1 秒）。

### 5. 延迟导入 httpx

`recommender.py` / `ratings.py` 原先在模块顶层 `import httpx`，连带 httpcore / certifi
等导入约 0.8 秒。现在只有真正发请求的函数里才 import；CLI / 测试 / 离线路径不再付这个成本。

### 6. SQLite 调优

- WAL 模式（已有）+ 新增 `PRAGMA synchronous=NORMAL`（WAL 下掉电最多丢最后一个事务，
  写入更快、磁盘 IO 更少）
- 书库标签/去重/分类已有索引；搜索结果 7 天有效不再反复抓取。

## 安卓端完全本地运行

`mobile/` 不再连接后端，所有逻辑用**纯 Dart 重写**并打包进 APK：

```
mobile/lib/core/
├── taxonomy.dart   分类规则、标题归一化（与 Python 版逐条对齐）
├── tags.dart       6 维标签、5–10 个标签/本（带内存缓存）
├── taste.dart      Beta 分布 Thompson Sampling（Marsaglia-Tsang Gamma 采样）
└── engine.dart     候选构建、综合分、探索位配额、历史轮换、换一批/补位、反馈、目录
mobile/lib/local/local_client.dart   把引擎包装成 BooksGateway
mobile/lib/api/gateway.dart          页面只依赖这个接口
```

- **持久化**：App 私有目录 `daily_books_state.json`（原子写入），包含书库、快照、
  豆瓣候选、反馈、口味分布、历史书单、搜索缓存、设置。
- **数据同步**：桌面端后台 #设置 有「导出安卓离线数据（JSON）」按钮，或直接打开
  `/api/export/bundle`。安卓「设置 → 本机数据 → 导入桌面数据」选文件即可
  （纯本地解析，34 ms 导入 127 本书 + 136 条豆瓣候选）。也支持从剪贴板粘贴 JSON。
- **导出包不含任何凭证**：只导出书库、候选、反馈、口味、历史书单、安全设置；
  Z-Library 账号密码、大模型 Key、会话密钥一律不导出（有测试专门验证）。
- **下载**：Z-Library 的登录/搜索/下载令牌有 JS 挑战和反爬，纯 HTTP 拿不到；
  安卓端不依赖服务器，改为**点击书上的链接用系统浏览器打开 Z-Library 页面**完成下载，
  全程不需要服务器参与。其余功能（推荐、标签、赞踩、换一批、补位、书库筛选搜索、
  格式筛选、设置、历史）全部在本机离线可用。
- **旧连接模式**：`ApiClient` 与 `ConnectScreen` 保留但不再被 `main.dart` 使用，
  需要时可切回远程后端。

## 复现

```bash
# 1) 后端基准（不需要登录；直接调服务层，保证不会碰真实 LLM 的等待）
.venv/bin/python scripts/bench.py

# 2) 实时 HTTP 基准（需要服务在 8000 跑着，密码 demo123456）
.venv/bin/python scripts/bench.py --http --password demo123456

# 3) 后端全量测试
.venv/bin/python -m pytest backend/tests/ -q

# 4) Dart 本地引擎测试（Flutter 工程内，逻辑纯 Dart）
cd mobile && flutter test

# 5) 用真实导出的数据跑 Dart 引擎
cd mobile && dart run tool/engine_verify.dart /tmp/bundle.json
```

## 设计取舍

| 取舍 | 选择 | 原因 |
|---|---|---|
| 大模型推荐语 | 后台异步 | 同步等它只会让书单卡 1–3 分钟；模板文案已经可读，后台生成后自动替换 |
| 候选搜索 | 缓存优先、显式预热 | 每次生成都搜 6 个词要 4 分钟；7 天内复用缓存足够，偶尔 `daily-books warm` 补充 |
| 豆瓣候选 | 只读本地缓存 | 抓豆瓣是低频操作；刷新走显式命令 |
| 安卓下载 | 外部浏览器 | 无服务器时无法运行 Playwright；手机浏览器能正常通过 Z-Library 的 JS 挑战 |
| 数据存储 | 单个 JSON 文件 | 127 本书 ~ 380 KB，读写/导入都在几十毫秒内；不引入 SQLite 插件也能离线可用 |
| 语言 | 后端 Python 保留 + 安卓核心纯 Dart | 不重写已验证的业务；安卓端本来就需要 Dart，顺手把引擎本地化 |

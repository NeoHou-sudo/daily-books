# 桌面端前端契约（desktop/）

Tauri 2 静态前端（原生 ES Modules，无打包步骤）。所有后端调用：

```js
// lib/api.js
export async function call(method, params = {}) -> object
```
- Tauri 环境：`window.__TAURI_INTERNALS__.invoke('api', { method, params })`（模块 `lib/api.js` 内部检测）。
- 浏览器开发/核验模式（无 Tauri）：走 `lib/mock.js` 的内存假数据，覆盖 UI 用到的全部方法。
- 约定：成功对象含 `ok: true`，失败含 `ok: false, error: "中文"`。`call` 不抛异常（网络/IPC 异常也转成 `{ok:false,error}`）。

## 页面模块接口

`pages/<name>.js` 默认导出 `render(container, ctx)`（可 async）：

```js
export async function render(container, ctx) { /* 渲染到 container；清理时返回的函数可选 */ }
```
`ctx` 字段（由 `app.js` 提供）：
- `call(method, params)`：`lib/api.js` 的 call
- `toast(message, type?)`：`type` 可选 `success|error|info`
- `confirmDialog(message)`：返回 Promise<boolean>
- `navigate(hash)`：切换路由，如 `navigate('#/reader?book_id=3')`
- `state`：共享状态对象（跨页面传参，如 `state.openBook`）

## 路由（hash）

一级视图（3 个，首次创建后常驻 DOM，`hidden` 切换，不重建、不丢滚动位置）：
`#/recommend`（推荐图书，默认）、`#/shelf`（书架）、`#/settings`（后台设置）。
覆盖层（全屏，不占一级导航）：`#/reader?...`。

旧路由重定向（`app.js` 内 `LEGACY_REDIRECTS`）：
`#/books→#/recommend`、`#/bookshelf→#/shelf`、`#/catalog→#/settings?tab=catalog`、
`#/sources→#/settings?tab=sources`。

`#/settings?tab=catalog|sources` 渲染对应二级子视图（动态 `import('./pages/catalog.js')` /
`import('./pages/sources.js')`，复用现有模块，不重写业务）；设置页其余分区用页内二级导航跳转。
`app.js` 用动态 `import('./pages/<name>.js')` 加载，未找到模块时显示占位说明。

## 文件归属（防止并行写入冲突）

- 通用外壳：`index.html`、`styles.css`、`app.js`、`lib/api.js`、`lib/mock.js`、`lib/ui.js`、`lib/cover.js`、`lib/masonry.js`
- 页面：`pages/feed.js`（推荐图书，一级默认）、`pages/shelf.js`（书架，iBooks/列表）、`pages/settings.js`
  （后台设置，含推荐页布局 / 书架视图 / 口味画像 3 个新分区 + 书库目录、书源管理二级子视图）；
  `pages/bookshelf.js`（旧网格/列表书架，保留）、`pages/books.js`（旧今日书单，保留）、
  `pages/catalog.js`、`pages/sources.js`（作为设置页二级子视图复用）、`pages/reader.js`、
  `lib/reader.js`、`lib/tts.js`
- 第三方库：`vendor/epub.min.js`、`vendor/jszip.min.js`、`vendor/pdf.min.mjs`、`vendor/pdf.worker.min.mjs`（勿改）

## 视觉风格

暖色纸张感（背景 `#faf6ef`，主色 `#b4552d` 赭石、文字 `#2e231c`、卡片白 `#fffdf9`、边框 `#eadfce`），
侧边栏固定导航（图标用内联 SVG 或 emoji），内容区滚动；响应式最小宽度 960px。
`styles.css` 提供 CSS 变量：`--bg --panel --ink --muted --accent --border --ok --danger`；
页面内联少量样式或复用公共 class（`.card`、`.btn`、`.btn-primary`、`.row`、`.muted`、`.tag`、`.input`、`.empty` 等由 D1 定义，D2 可直接使用）。

## 阅读器状态

`reader.js` 支持 `#/reader?book_id=<id>` 或 `#/reader?source_id=<id>&book_url=<enc>&chapter=<index>`。
- 本地文件（epub/pdf/txt）：从书架条目 `file_path` 调 `reader.read_file`；
- 在线章节（书源）：调 `sources.content` 获取正文，下一章可调 `sources.content` 按 `chapter_index`；
- 进度保存：`bookshelf.progress`（EPUB 存 `locator`=CFI，PDF 存 page_index，TXT 存 `locator`=字符偏移）；
- TTS 工具条：`tts.play / tts.pause / tts.resume / tts.stop / tts.status / tts.voices / tts.settings`。

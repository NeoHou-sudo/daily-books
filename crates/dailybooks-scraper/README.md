# dailybooks-scraper

Daily Books v3 书源规则引擎（纯 Rust）：JSON 声明式书源 + CSS / 正则 / JSON 规则，
支持 `next_url` 正文翻页合并、GBK 等老站编码、可选 `js` feature（boa_engine 0.20）脚本扩展。

- 核心结构见 `src/model.rs`（与 `docs/DESIGN.md` §5.1 一致，允许未知扩展字段）。
- 规则求值纯函数在 `src/engine.rs`，正文净化在 `src/purify.rs`，编码在 `src/encoding.rs`。
- 高层流程在 `src/scrape.rs`，网络抓取在 `src/fetch.rs`，JS 协议在 `src/js.rs`。

## 公开 API

```rust
use dailybooks_scraper::*;

// 1) 校验并解析书源 JSON（失败返回中文错误列表）
let source: BookSource = validate_source(json_str)?; // Err(Vec<String>)

// 2) 高层抓取（走网络，默认超时 15s；未启用书源返回 ScrapeError::Disabled）
let hits: Vec<SearchResult> = search(&source, "斗破", 1)?;
let info: BookInfo = book_info(&source, &hit.book_url)?;
let chapters: Vec<Chapter> = toc(&source, &hit.book_url)?;
let text: ContentResult = content(&source, &chapter.url, &hit.book_url)?; // (章节地址, 书籍地址)

// 3) 单次抓取（GET + 书源 headers + 自动编码）
let page: FetchedPage = fetch_url(&source, "https://example.com/a", std::time::Duration::from_secs(10))?;

// 4) 离线/自定义抓取器：实现 Fetcher（闭包也行），用 *_with 版本
//    search_with / book_info_with / toc_with / content_with

// 5) 纯函数（离线测试）
let s = eval_rule("css:h3 a@href", html, "https://example.com/list")?;
let items = eval_list("css:.book-list li", html, "https://example.com/list");
let plain = purify_html("<p>第一段<br>第二段</p>");
let (decoded, charset) = decode_html(&bytes, Some("gbk"), Some("text/html; charset=gbk"));
```

默认值：`enabled = true`、`charset = "auto"`（按响应头 / BOM / meta / 探测解码）、
`group = "默认"`、`search.method = "GET"`、`content.purify = true`。
`enabled = false` 的书源调用 `search/book_info/toc/content` 会返回 `ScrapeError::Disabled`（`validate_source` 仍允许保存停用书源）。

## 规则串语法

| 写法 | 含义 |
|---|---|
| `css:选择器@text` / `选择器` | 取第一个非空匹配节点的文本（默认 `@text`，`css:` 可省略） |
| `css:选择器@html` | 取节点 inner HTML（保留原始标记，供正文净化；不做空白压缩） |
| `css:选择器@outerHtml` | 取节点 outer HTML |
| `css:选择器@href` / `@src` / `@data-src` / `@属性名` | 取属性；URL 类属性按当前页面地址解析为绝对地址，非 URL 属性压缩空白 |
| `@text` / `@html` / `@href` | 选择器留空：列表项上下文表示“当前列表项节点”；整页上下文表示 `<body>` / 原始页面 |
| `regex:模式` | 取第一个匹配；有捕获组 1 取组 1，否则取整个匹配 |
| `模式##替换` / `regex:模式##替换` | 对输入做**全文替换**（`$1` 回填捕获组）；未命中返回空串 |
| `json:a.b[0].c` | 取 JSON 字段；数组可用 `.0` 或 `[0]`；也支持 `$.a.b` |
| `候选1 \|\| 候选2` | 按顺序尝试，返回第一个非空结果；候选语法错误时尝试下一个 |

补充：

- 文本结果会做 HTML 实体解码（`&amp;`、`&#123;`、`&#x1F;` 等）与连续空白压缩（Unicode 空白）。
- `css:` 省略时按 CSS 选择器解析；选择器不合法会回退为裸正则（兼容阅读式规则）。
- **列表规则**（`search.list` / `toc.list`）取节点集合：
  - CSS 列表：每个节点重新解析为独立片段，字段规则在片段上下文求值；
  - 正则列表：`regex:模式` 取所有匹配（有捕获组 1 取组 1），每个命中作为字段上下文；
  - JSON 列表：`json:path` 指向数组时逐项作为字段上下文；JSON 响应/JSON 列表项里，字段规则可省略 `json:` 前缀（`name` 等价 `json:name`）。
- 列表条目里 `css:@href`、`css:@text` 等空选择器写法会作用于当前条目节点本身。

## URL 模板

用于 `search.url`、`book.url`（可选扩展）、`toc.url`、`content.url`：

- 变量：`{{base}}`、`{{key}}`、`{{page}}`、`{{book_url}}`、`{{chapter_url}}`、`{{url}}`；
- `{{key}}` 自动做 UTF-8 URL 编码（空格 → `%20`）；`{{page}}` 从 1 开始；
- `{{base}}` 自动去掉末尾 `/`；若模板写成 `{{base}}{{book_url}}` 而 `book_url` 已是绝对地址，
  会自动省略重复的 `base`（因此 `toc.url: "{{base}}{{book_url}}"` 对绝对/相对输入都成立）；
- 模板展开后按当前页面（或书/章节地址）解析成绝对 URL，拒绝非 http(s) 地址。

## 编码

`decode_html(bytes, declared, content_type)` 优先级：

1. 书源 `charset` 字段（忽略空串、`auto`、`detect`）；
2. 响应头 `Content-Type: ...; charset=...`；
3. BOM（UTF-8 / UTF-16LE / UTF-16BE）；
4. HTML `<meta charset>` / `<meta http-equiv="Content-Type">`（前 4096 字节）；
5. `chardetng` 统计探测；
6. 兜底 UTF-8。

## 正文净化

- 先按顺序执行 `content.replace_regex`：每项 `模式`（删除匹配）或 `模式##替换`（`$1` 回填）；
- `purify: true` 时：去注释、去 `<script>`/`<style>`、`<br>` 与块级标签（p/div/li/h1-h6/tr/...）转段落、
  表格单元格补空格、剥掉剩余标签、解码实体、每段压缩空白去空段，用 `\n` 连接；
- `next_url` 翻页：最多合并 **8 页**；按规范化 URL（去 `#` 片段）与重定向后的最终 URL 双重防重；
  第 8 页之后若还有下一页，则把第 9 页地址放在 `ContentResult.next_url` 返回；
  第 2 页及以后抓取失败时保留已拿到的内容并停止；循环/重复链接停止且 `next_url` 为空。

## 可选 JS 扩展（feature `js`，默认关闭）

未启用 `js` 时整个 `script` 字段被忽略。启用后按以下协议执行（实现见 `src/js.rs`）：

`script` 是对象，按阶段分组或扁平写法均可：

```json
{
  "search": {
    "before": "ctx.url += '&extra=1';",
    "after": "function afterSearch(ctx) { ctx.results = ctx.results.slice(0, 10); return ctx; }"
  },
  "book":    { "before": "...", "after": "..." },
  "toc":     { "before": "...", "after": "..." },
  "content": { "before": "...", "after": "ctx.content = ctx.content.replace(/广告/g, '');" }
}
```

扁平写法（顶层或阶段对象内）也支持：`beforeSearch` / `afterSearch`、`beforeBook` / `afterBook`、
`beforeToc` / `afterToc`、`beforeContent` / `afterContent`。

每个钩子的代码支持两种形式（自动识别）：

1. **函数声明 / 命名函数表达式**：如 `function beforeSearch(ctx) { ...; return ctx; }`。
   优先调用与钩子同名的函数（`beforeSearch`、`afterSearch`……），否则调用检测到的第一个函数。
2. **函数体片段**：如 `ctx.url += '&x=1';`，等价于 `function(ctx) { <代码> }`；
   `return` 的对象作为新 ctx，没有 `return`（或返回 null/undefined）则使用被修改的 ctx。

`ctx` 字段：

| 钩子 | 入参 `ctx` | 可修改 |
|---|---|---|
| `beforeSearch` | `baseUrl, url, keyword, page, headers` | `url`、`headers` |
| `afterSearch` | `baseUrl, url, html, results[]` | `results[]`（结构同 `SearchResult`），或改 `html` 触发重新解析 |
| `beforeBook` | `baseUrl, bookUrl, url, headers` | `url`、`headers` |
| `afterBook` | `baseUrl, bookUrl, url, html, book{...}` | `book`（结构同 `BookInfo`），或改 `html` 重新解析 |
| `beforeToc` | `baseUrl, bookUrl, url, headers` | `url`、`headers` |
| `afterToc` | `baseUrl, bookUrl, url, html, chapters[]` | `chapters[]`（`title,url,is_volume`，`index` 自动重排），或改 `html` 重新解析 |
| `beforeContent` | `baseUrl, bookUrl, chapterUrl, url, headers` | `url`、`headers`（仅第一页调用一次） |
| `afterContent` | `baseUrl, bookUrl, chapterUrl, url, title, content, nextUrl` | `title`、`content`、`nextUrl`（多页合并后调用一次） |

说明：每个钩子在独立 JS 上下文执行（不共享全局变量，也没有 DOM / `window`，只有 ECMAScript
内置对象如 `JSON`、`String`、`RegExp`、`Math`）；脚本抛错/语法错误返回 `ScrapeError::Js`；
`after*` 修改 `html` 时优先按新 HTML 重新解析；仅支持同步脚本，不提供执行时间/内存硬限制。

## 测试

```bash
cargo test -p dailybooks-scraper
cargo test -p dailybooks-scraper --features js
```

测试全部离线：单元测试覆盖规则引擎/净化/编码/校验/JS；`tests/flows.rs` 用 `MockFetcher` 与内置
fixture 页面覆盖搜索、详情、目录、正文多页合并、循环停止、8 页上限、GBK、JSON 接口、相对链接与 JS 钩子。

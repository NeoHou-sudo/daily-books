# v3.3 批次 A 接口契约（前后端对齐用，2026-12-26）

> 后端（Rust）由主线程实现；前端（Flutter）按本文件写，不回头猜后端字段。
> 所有返回都带 `ok: true/false`，失败时 `error` 是中文。

## 1. 设置键（`settings.update {key: value}`，`settings.get` 读）
| 键 | 默认 | 说明 |
|---|---|---|
| `zlib_allow_library` | `true` | 允许读取我的书库 |
| `zlib_allow_downloads` | `true` | 允许读取下载历史 |
| `zlib_record_search` | `false` | 记录搜索关键词 |
| `zlib_hide_adult` | `true` | 隐藏 18+ / NSFW |
| `zlib_hide_cbz` | `false` | 隐藏 CBZ 漫画 |
| `zlib_sync_done` | `false` | 首次登录弹窗已提示过 |

## 2. `zlib.sync`
入参：`{ "trigger": "login" | "manual" | "feed", "force": bool }`
返回（立即）：`{ "ok": true, "syncing": true, "already": false }`

## 3. `zlib.sync_status`
```json
{
  "ok": true, "syncing": false, "step": "正在获取 Z-Library 网址，请稍后",
  "percent": 0, "last_at": 0, "age_secs": null, "attempt_age_secs": null,
  "counts": {"library": 0, "downloads": 0, "zrecommend": 0, "popular": 0},
  "failed": [], "truncated": false, "sync_done": false,
  "quota": {"used": 0, "limit": 10, "remaining": 10, "reset_text": ""}
}
```
`quota` 未登录时为 `null`。

## 4. `privacy.clear_history`
入参：`{ "targets": ["downloads", "booklists", "search", "reading_sessions"] }`
返回：`{ "ok": true, "removed": { "downloads": 0, "booklists": 0, "search": 0, "reading_sessions": 0 } }`

## 5. `zlib.logout`
返回：`{ "ok": true, "cleared": { "catalog": 0, "search": 0 } }`

## 6. `zlib.search`
返回：`{ "ok": true, "cards": [...], "hidden": 0, "switched": false }`（`hidden` 可能不出现，按 0 处理）

## 7. `zlib.status`
字段不变（`configured/email/address/address_source/quota`）。

## 8. `feed.start` / `feed.next` / `feed.reset`
- `phase` 新增 `"online"`。
- 每本书字段：`title, author, category, rating, year, publisher, extension, zlib_url, source, source_label, why, cover, language`。
- `source_label` 可能值：`Z-Library 推荐`、`Z-Library 热门`、`为你推荐`（算法）、`书库`、`下载记录`。
- 不新增顶层字段。

## 9. `books.detail`
入参：`{ "title": "...", "url": "https://book.douban.com/subject/123/" }`
返回：
```json
{
  "ok": true, "title": "...", "douban": {...}, "dangdang": {...},
  "summary": "完整简介（≤1500 字）",
  "reviews": [{"author": "", "rating": 5, "votes": 12, "date": "2024-01-01", "url": "", "text": ""}],
  "content_ready": true
}
```
`summary` 为空串 / `reviews` 为空数组表示没抓到；`content_ready=false` 表示缓存里没有且本次没联网补到。

## 10. `books.enrich_content`
入参：`{ "day": "YYYY-MM-DD" }`（可省略 = 今天）
返回：`{ "ok": true, "enriched": 0, "failed": 0, "total": 0 }`

## 11. 下载（批次 C，先按此写前端）
`download.run { "titles": [...] }` → `{ "ok": true, "job_id": "...", "queued": 1 }`（立即返回）
`download.status { "job_id": "..." }` → `{ "ok": true, "state": "running" | "done", "done": 0, "total": 1, "results": [{"ok":true,"title":"","file":"","ext":"","rating":0,"size":0,"error":"","seconds":0}], "ok_count": 0 }`
`download.history` 不变。

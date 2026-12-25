"""多来源评分。

一本书的分数不该只有一个来源：网文在豆瓣常常没有条目，但起点、QQ 阅读有；
Z-Library 自己也带一个 5 分制的评分。这里把多个来源归一到 0~10 分统一展示。

设计原则
--------
1. **绝不拖慢书单生成**：起点/QQ 阅读是可选增强，有总时间预算
   （`RATINGS_TIMEOUT`），超时就用已经拿到的分数。
2. **绝不抛异常**：任何来源失败都静默跳过，最差情况是只剩 Z-Library 评分。
3. **按天缓存**：同一本书同一天只抓一次，缓存 7 天有效。
"""
from __future__ import annotations

import json
import re
import time

from ..db import connect, init_db
from .taxonomy import clean_text, core_key

# 抓外站的总时间预算（秒）。超了就放弃剩余来源，用已有的。
RATINGS_TIMEOUT = 20.0
# 单个请求超时
HTTP_TIMEOUT = 8.0
# 缓存有效期（天）
CACHE_DAYS = 7
# 最多返回几个来源
MAX_SOURCES = 4

UA = (
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) "
    "AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36"
)

# 来源可信度排序：数字越小越靠前
SOURCE_ORDER = {"douban": 0, "qidian": 1, "qq": 2, "zlib": 3}
SOURCE_LABEL = {
    "douban": "豆瓣",
    "qidian": "起点",
    "qq": "QQ阅读",
    "zlib": "Z-Library",
}

_CACHE_SCHEMA = """
CREATE TABLE IF NOT EXISTS rating_cache (
    cache_key  TEXT PRIMARY KEY,
    payload    TEXT NOT NULL,
    created_at REAL NOT NULL
);
"""


# ------------------------------------------------------------------ 基础换算


def normalise(raw: float, scale: float) -> float:
    """把任意满分制的分数归一到 0~10。

    `scale <= 0` 或 `raw <= 0` 都视为「没有评分」，返回 0.0。
    """
    try:
        raw = float(raw or 0)
        scale = float(scale or 0)
    except (TypeError, ValueError):
        return 0.0
    if raw <= 0 or scale <= 0:
        return 0.0
    return round(min(raw / scale * 10.0, 10.0), 2)


def best_score(items: list[dict]) -> float:
    """从评分列表里挑代表分数（0~10）；优先高可信来源，没有就返回 0.0。"""
    if not items:
        return 0.0
    ordered = sorted(
        items,
        key=lambda it: (SOURCE_ORDER.get(str(it.get("source")), 99),
                        -float(it.get("score") or 0)),
    )
    for item in ordered:
        score = float(item.get("score") or 0)
        if score > 0:
            return round(score, 2)
    return 0.0


# ------------------------------------------------------------------ 缓存


def _cache_get(source: str, title: str) -> dict | None:
    key = f"{source}|{core_key(title)}"
    if not key.split("|", 1)[1]:
        return None
    try:
        init_db()
        with connect() as conn:
            conn.execute(_CACHE_SCHEMA)
            row = conn.execute(
                "SELECT payload, created_at FROM rating_cache WHERE cache_key = ?", (key,)
            ).fetchone()
        if row is None:
            return None
        if time.time() - float(row["created_at"]) > CACHE_DAYS * 86400:
            return None
        data = json.loads(row["payload"])
        return data if isinstance(data, dict) else None
    except Exception:
        return None


def _cache_put(source: str, title: str, payload: dict) -> None:
    key = f"{source}|{core_key(title)}"
    if not key.split("|", 1)[1]:
        return
    try:
        init_db()
        with connect() as conn:
            conn.execute(_CACHE_SCHEMA)
            conn.execute(
                "INSERT INTO rating_cache(cache_key, payload, created_at) VALUES(?,?,?) "
                "ON CONFLICT(cache_key) DO UPDATE SET payload = excluded.payload, "
                "created_at = excluded.created_at",
                (key, json.dumps(payload, ensure_ascii=False), time.time()),
            )
    except Exception:
        pass


# ------------------------------------------------------------------ 豆瓣（本地池）


def _load_pool_cached() -> list[dict]:
    """加载豆瓣候选池（recommender 里带 mtime memo，读一次即可）。"""
    from .recommender import load_douban_pool

    return load_douban_pool()


def _douban_from_pool(title: str, pool: list[dict] | None = None) -> dict | None:
    """从豆瓣缓存池里查这本书的评分。

    池子由 `recommender.load_douban_pool()` 维护，是本地 JSON，查起来很快。
    找不到就返回 None（不现抓，避免给书单加延迟）。
    """
    if pool is None:
        try:
            from .recommender import load_douban_pool

            pool = load_douban_pool()
        except Exception:
            return None
    key = core_key(title)
    if not key:
        return None
    for item in pool or []:
        if core_key(str(item.get("title") or "")) != key:
            continue
        rating = float(item.get("rating") or 0)
        if rating <= 0:
            return None
        return {
            "source": "douban",
            "label": SOURCE_LABEL["douban"],
            "score": normalise(rating, 10),
            "scale": 10,
            "raw": round(rating, 1),
            "votes": int(item.get("votes") or 0),
            "url": str(item.get("url") or ""),
        }
    return None


# ------------------------------------------------------------------ 起点 / QQ 阅读

# 起点搜索结果里评分常见的几种写法
_QIDIAN_PATTERNS = [
    re.compile(r"评分[^0-9]{0,10}([0-9]+(?:\.[0-9]+)?)"),
    re.compile(r"score[^0-9]{0,10}([0-9]+(?:\.[0-9]+)?)", re.I),
]
_QQ_PATTERNS = [
    re.compile(r"评分[^0-9]{0,10}([0-9]+(?:\.[0-9]+)?)"),
    re.compile(r"([0-9]+(?:\.[0-9]+)?)\s*分", re.I),
]


def _search_url(source: str, title: str) -> str:
    from urllib.parse import quote

    q = quote(title, safe="")
    if source == "qidian":
        return f"https://www.qidian.com/so/{q}.html"
    return f"https://book.qq.com/search?keyword={q}"


def _douban_search(title: str) -> dict | None:
    """用 Playwright 渲染豆瓣搜索结果，抓评分。

    豆瓣搜索页是 JS 渲染的，纯 HTTP 拿不到评分；起点/QQ 阅读有反爬也拿不到。
    这个函数是唯一稳定可用的外站来源，但慢（一次约 5 秒），
    所以只在「本地完全查不到分数」时按需调用，并且结果进缓存。
    """
    cached = _cache_get("douban", title)
    if cached is not None:
        return cached or None

    from urllib.parse import quote

    result: dict | None = None
    try:
        from playwright.sync_api import sync_playwright

        with sync_playwright() as pw:
            browser = pw.chromium.launch(
                executable_path=_browser_path(), headless=True,
                args=["--disable-blink-features=AutomationControlled"],
            )
            try:
                page = browser.new_context(
                    user_agent=UA, locale="zh-CN",
                ).new_page()
                url = ("https://search.douban.com/book/subject_search"
                       f"?search_text={quote(title)}")
                page.goto(url, timeout=30000, wait_until="domcontentloaded")
                page.wait_for_timeout(3500)
                if page.locator(".rating_nums").count() > 0:
                    raw = float(page.locator(".rating_nums").first.inner_text().strip())
                    body = page.inner_text("body")
                    votes = 0
                    match = re.search(r"\(([0-9,]+)人评价\)", body)
                    if match:
                        votes = int(match.group(1).replace(",", ""))
                    if 0 < raw <= 10:
                        result = {
                            "source": "douban",
                            "label": SOURCE_LABEL["douban"],
                            "score": normalise(raw, 10),
                            "scale": 10,
                            "raw": round(raw, 1),
                            "votes": votes,
                            "url": url,
                        }
            finally:
                browser.close()
    except Exception:
        result = None

    _cache_put("douban", title, result or {})
    return result


def _browser_path() -> str | None:
    """找一个可用的 Chromium 内核。"""
    import os
    import sys
    from pathlib import Path as _Path

    env = os.environ.get("DAILY_BOOKS_BROWSER")
    if env and _Path(env).exists():
        return env
    candidates: list[str] = []
    if sys.platform == "darwin":
        candidates = [
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ]
    elif sys.platform == "win32":
        candidates = [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        ]
    else:
        candidates = ["/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser"]
    for path in candidates:
        if _Path(path).exists():
            return path
    return None


def enrich_missing(books: list[dict], limit: int = 8) -> dict:
    """给「没有任何评分」的书用豆瓣搜索补分。

    慢（每本约 5 秒），所以单独跑、有上限、结果进缓存。
    返回 `{"checked": n, "filled": m}`。
    """
    checked = 0
    filled = 0
    for book in books or []:
        if checked >= limit:
            break
        try:
            has_any = bool(book.get("ratings")) or float(book.get("rating") or 0) > 0
        except Exception:
            has_any = False
        if has_any:
            continue
        checked += 1
        try:
            found = _douban_search(str(book.get("title") or ""))
        except Exception:
            found = None      # 抓取崩了不能中断整批补全
        if found:
            items = [found]
            book["ratings"] = items
            book["rating"] = best_score(items)
            filled += 1
    return {"checked": checked, "filled": filled}


def _fetch_remote(source: str, title: str) -> dict | None:
    """抓起点/QQ 阅读的评分。失败返回 None，调用方静默跳过。"""
    cached = _cache_get(source, title)
    if cached is not None:
        return cached or None

    url = _search_url(source, title)
    try:
        import httpx  # 延迟导入：只用本地数据时不加载 HTTP 客户端

        with httpx.Client(timeout=HTTP_TIMEOUT, follow_redirects=True) as client:
            resp = client.get(url, headers={"User-Agent": UA, "Accept-Language": "zh-CN"})
        if resp.status_code >= 400:
            _cache_put(source, title, {})   # 缓存失败结果，避免反复重试
            return None
        html = resp.text or ""
    except Exception:
        _cache_put(source, title, {})
        return None

    patterns = _QIDIAN_PATTERNS if source == "qidian" else _QQ_PATTERNS
    raw = 0.0
    for pattern in patterns:
        match = pattern.search(html)
        if match:
            try:
                value = float(match.group(1))
            except ValueError:
                continue
            # 起点是 10 分制，QQ 阅读也是 10 分制；明显越界就当没抓到
            if 0 < value <= 10:
                raw = value
                break

    if raw <= 0:
        _cache_put(source, title, {})
        return None

    payload = {
        "source": source,
        "label": SOURCE_LABEL[source],
        "score": normalise(raw, 10),
        "scale": 10,
        "raw": round(raw, 1),
        "votes": 0,
        "url": url,
    }
    _cache_put(source, title, payload)
    return payload


# ------------------------------------------------------------------ 对外接口


def collect(title: str, author: str = "", category: str = "",
            zlib_rating: float = 0.0, douban_item: dict | None = None,
            allow_remote: bool = True) -> list[dict]:
    """收集一本书在各来源的评分，按可信度排序，最多 4 条。

    - `zlib_rating`：Z-Library 自带的 5 分制评分
    - `douban_item`：调用方已经查到的豆瓣条目（省一次查找）；不传则内部查池子
    - `allow_remote=False`：只返回本地来源（测试和批量场景用）

    任何来源失败都静默跳过，绝不抛异常。
    """
    title = clean_text(title)
    if not title:
        return []

    items: list[dict] = []

    # 1) Z-Library
    score = normalise(zlib_rating, 5)
    if score > 0:
        items.append({
            "source": "zlib",
            "label": SOURCE_LABEL["zlib"],
            "score": score,
            "scale": 5,
            "raw": round(float(zlib_rating), 2),
            "votes": 0,
            "url": "",
        })

    # 2) 豆瓣（本地池）
    try:
        douban = _douban_from_pool(title) if douban_item is None else douban_item
    except Exception:
        douban = None
    if douban and float(douban.get("score") or 0) > 0:
        items.append(douban)

    # 3) 起点 / QQ 阅读（外站，有预算）
    if allow_remote:
        deadline = time.monotonic() + RATINGS_TIMEOUT
        for source in ("qidian", "qq"):
            if time.monotonic() > deadline:
                break
            try:
                remote = _fetch_remote(source, title)
            except Exception:
                remote = None
            if remote and float(remote.get("score") or 0) > 0:
                items.append(remote)

    items.sort(key=lambda it: (SOURCE_ORDER.get(str(it.get("source")), 99),
                               -float(it.get("score") or 0)))
    return items[:MAX_SOURCES]


def summarise(items: list[dict]) -> str:
    """把评分列表拼成一句人话，用于日志或兜底展示。"""
    return " · ".join(
        f"{it.get('label')} {it.get('score')}" for it in items if it.get("score")
    )


def attach_many(books: list[dict], deadline: float | None = None,
                max_remote: int = 5, allow_remote: bool = True) -> list[dict]:
    """给一批书补评分。

    只对「本地查不到任何分数」的书去抓外站，而且整批共享一个时间预算，
    避免书单生成被拖到几十秒。有豆瓣或 Z-Library 分数的书直接跳过外站。
    `allow_remote=False` 时完全不发网络请求（书单生成热路径用这个）。
    """
    if deadline is None:
        deadline = time.monotonic() + RATINGS_TIMEOUT
    remote_used = 0
    # 候选池只加载一次（以前每本书都读一次 44KB JSON，20 本就多花 1 秒多）
    try:
        pool: list[dict] | None = _load_pool_cached()
    except Exception:
        pool = []
    for book in books or []:
        try:
            raw_rating = float(book.get("rating") or 0)
            scale = float(book.get("rating_scale") or 5)
            douban = _douban_from_pool(str(book.get("title") or ""), pool)
            # 本地已有的分数按它自己的制式判断
            has_local = bool(douban) or normalise(raw_rating, scale) > 0
            want_remote = (
                allow_remote
                and not has_local
                and remote_used < max_remote
                and time.monotonic() < deadline
            )
            items = collect(
                str(book.get("title") or ""),
                str(book.get("author") or ""),
                str(book.get("category") or ""),
                raw_rating if scale == 5 else 0.0,
                douban_item=douban,
                allow_remote=want_remote,
            )
            if want_remote and any(it.get("source") in ("qidian", "qq") for it in items):
                remote_used += 1
        except Exception:
            items = []
        book["ratings"] = items
        if items:
            book["rating"] = best_score(items)
    return books


def attach(book: dict) -> dict:
    """给一个 Book 字典补上 `ratings` 和代表分数，返回同一个字典。"""
    try:
        items = collect(
            str(book.get("title") or ""),
            str(book.get("author") or ""),
            str(book.get("category") or ""),
            float(book.get("rating") or 0),
        )
    except Exception:
        items = []
    book["ratings"] = items
    if items:
        book["rating"] = best_score(items)
    return book

"""豆瓣简介与高赞短评：给书单补上「能决策」的内容。

用户反馈：只看到「豆瓣 9.1 分、192771 人评价」无法判断要不要读。这里为每本
书抓取豆瓣条目页的**完整简介**和**最有用的短评**（热门页按有用数排序），
缓存 30 天；书单生成热路径只读缓存，缺内容的书由显式命令/后台线程补齐。

接口：
- `parse_subject_page(html, url)` -> `{douban_url, summary, summary_source, reviews}`
- `suggest_douban_url(title, author)`  用豆瓣 `j/subject_suggest` 找条目
- `enrich_books(books, force=False)`   补齐一批书的缓存（慢，有网络）
- `attach(books)`                      从缓存贴到书单输出（纯本地、毫秒级）
"""
from __future__ import annotations

import html as html_lib
import json
import logging
import os
import re
import threading
import time
from typing import Any

import httpx

from ..db import connect, init_db
from .taxonomy import category_title, clean_text, core_key, display_title

log = logging.getLogger(__name__)

CONTENT_TTL_DAYS = 30
HTTP_TIMEOUT = 15.0
MAX_SUMMARY_CHARS = 1500
MAX_REVIEWS = 3
SUGGEST_URL = "https://book.douban.com/j/subject_suggest"
UA = (
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) "
    "AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36"
)
_HEADERS = {
    "User-Agent": UA,
    "Accept-Language": "zh-CN,zh;q=0.9",
    "Referer": "https://book.douban.com/",
}

_SCHEMA = """
CREATE TABLE IF NOT EXISTS book_content (
    title_key    TEXT PRIMARY KEY,
    douban_url   TEXT NOT NULL DEFAULT '',
    summary      TEXT NOT NULL DEFAULT '',
    source       TEXT NOT NULL DEFAULT '',
    reviews      TEXT NOT NULL DEFAULT '[]',
    fetched_at   REAL NOT NULL DEFAULT 0,
    error        TEXT NOT NULL DEFAULT ''
);
"""

_INFLIGHT: set[str] = set()
_LOCK = threading.Lock()


# ------------------------------------------------------------------ 解析


def _strip_html(raw: str) -> str:
    """去标签、还原实体、压平空白（保留段落换行由调用方决定）。"""
    text = re.sub(r"<br\s*/?>", "\n", raw or "", flags=re.I)
    text = re.sub(r"</p\s*>", "\n", text, flags=re.I)
    text = re.sub(r"<[^>]+>", "", text)
    text = html_lib.unescape(text)
    return text


def _clean_multiline(raw: str) -> str:
    lines = [clean_text(line) for line in (raw or "").splitlines()]
    return "\n".join(line for line in lines if line)


def parse_subject_page(html: str, url: str = "") -> dict:
    """从豆瓣条目页 HTML 解析简介与有用数最高的短评。"""
    page = html or ""
    summary = ""
    # 简介：link-report 之后的第一个 .intro（直接用完整页面切片，避免嵌套 div 截断）
    pos = page.find("link-report")
    region = page[pos:] if pos >= 0 else page
    intro = re.search(
        r'<div[^>]*class=["\'][^"\']*\bintro\b[^"\']*["\'][^>]*>(.*?)</div>', region, re.S
    )
    if intro:
        summary = _clean_multiline(_strip_html(intro.group(1)))
        summary = re.sub(r"\n{2,}", "\n", summary).strip()
        if len(summary) > MAX_SUMMARY_CHARS:
            summary = summary[:MAX_SUMMARY_CHARS].rstrip() + "…"

    reviews: list[dict] = []
    chunks = re.split(r'<li[^>]*class=["\'][^"\']*\bcomment-item\b[^"\']*["\'][^>]*>', page)
    for chunk in chunks[1:]:
        cid_match = re.search(r'data-cid=["\'](\d+)["\']', chunk)
        if cid_match is None:
            # 拆分时 li 开标签已去掉，data-cid 不在 chunk 里；从评论时间链接兜底取 id
            cid_match = re.search(r'class=["\'][^"\']*comment-time[^"\']*["\'][^>]*href=["\'][^"\']*/comment/(\d+)', chunk)
        cid = cid_match.group(1) if cid_match else ""
        votes_match = re.search(r'class=["\'][^"\']*vote-count[^"\']*["\'][^>]*>\s*([\d,]+)', chunk)
        votes = int(votes_match.group(1).replace(",", "")) if votes_match else 0
        author_match = re.search(
            r'class=["\'][^"\']*comment-info[^"\']*["\'][^>]*>\s*<a[^>]*>(.*?)</a>', chunk, re.S
        )
        author = clean_text(_strip_html(author_match.group(1))) if author_match else ""
        rating_match = re.search(r'class=["\'][^"\']*user-stars[^"\']*["\'][^>]*title=["\']([^"\']+)["\']', chunk)
        rating = clean_text(rating_match.group(1)) if rating_match else ""
        date_match = re.search(r'class=["\'][^"\']*comment-time[^"\']*["\'][^>]*>(.*?)</a>', chunk, re.S)
        date = clean_text(_strip_html(date_match.group(1)))[:19] if date_match else ""
        content_match = re.search(
            r'<span[^>]*class=["\'][^"\']*\bshort\b[^"\']*["\'][^>]*>(.*?)</span>', chunk, re.S
        )
        if content_match is None:
            content_match = re.search(
                r'<p[^>]*class=["\'][^"\']*comment-content[^"\']*["\'][^>]*>(.*?)</p>', chunk, re.S
            )
        content = clean_text(_strip_html(content_match.group(1))) if content_match else ""
        if not content:
            continue
        reviews.append({
            "author": author[:40],
            "rating": rating[:8],
            "content": content[:600],
            "votes": votes,
            "date": date,
            "url": f"https://book.douban.com/comment/{cid}/" if cid else "",
        })
    reviews.sort(key=lambda r: (-int(r.get("votes") or 0), r.get("date") or ""))
    return {
        "douban_url": url,
        "summary": summary,
        "summary_source": "豆瓣简介" if summary else "",
        "reviews": reviews[:MAX_REVIEWS],
    }


# ------------------------------------------------------------------ 网络抓取


def fetch_douban_subject(url: str) -> dict:
    """抓豆瓣条目页并解析（纯 HTTP，页面是服务端渲染的）。"""
    resp = httpx.get(url, headers=_HEADERS, timeout=HTTP_TIMEOUT, follow_redirects=True)
    if resp.status_code != 200:
        raise RuntimeError(f"豆瓣条目返回 HTTP {resp.status_code}")
    data = parse_subject_page(resp.text, url)
    if not data.get("summary") and not data.get("reviews"):
        raise RuntimeError("豆瓣条目页没有解析到简介或短评")
    return data


def _norm_author(raw: object) -> str:
    text = re.sub(r"[\[【(（].*?[\]】)）]", "", str(raw or ""))
    text = re.sub(r"[^\w\u4e00-\u9fff]+", "", text).lower()
    return text


def suggest_douban_url(title: str, author: str = "") -> str:
    """用豆瓣联想接口找条目 URL：标题必须一致；作者能对上优先。"""
    title = clean_text(title)
    key = core_key(title)
    if not key:
        return ""
    try:
        resp = httpx.get(
            SUGGEST_URL, params={"q": title}, headers=_HEADERS,
            timeout=HTTP_TIMEOUT, follow_redirects=True,
        )
        if resp.status_code != 200:
            return ""
        items = resp.json()
    except Exception:
        return ""
    if not isinstance(items, list):
        return ""
    target_author = _norm_author(author)
    exact: list[tuple[int, int, str]] = []
    loose: list[tuple[int, int, str]] = []
    for idx, item in enumerate(items):
        if not isinstance(item, dict):
            continue
        cand_title = str(item.get("title") or "")
        url = str(item.get("url") or "")
        if not url.startswith("http"):
            continue
        cand_key = core_key(cand_title)
        cand_author = _norm_author(item.get("author_name") or "")
        author_match = bool(
            target_author and cand_author
            and (target_author in cand_author or cand_author in target_author)
        )
        score = (2 if author_match else 0)
        if cand_key == key:
            exact.append((score, -idx, url))
        elif cand_key and (cand_key in key or key in cand_key):
            loose.append((score, -idx, url))
    if exact:
        exact.sort(reverse=True)
        return exact[0][2]
    if loose:
        loose.sort(reverse=True)
        return loose[0][2]
    return ""


# ------------------------------------------------------------------ 缓存


def _ensure(conn) -> None:
    conn.executescript(_SCHEMA)


def init_content_db() -> None:
    init_db()
    try:
        with connect() as conn:
            _ensure(conn)
    except Exception:
        pass


def _row_to_content(row: Any) -> dict:
    try:
        reviews = json.loads(row["reviews"] or "[]")
    except Exception:
        reviews = []
    return {
        "title_key": str(row["title_key"] or ""),
        "douban_url": str(row["douban_url"] or ""),
        "summary": str(row["summary"] or ""),
        "summary_source": str(row["source"] or ""),
        "reviews": reviews if isinstance(reviews, list) else [],
        "fetched_at": float(row["fetched_at"] or 0),
        "error": str(row["error"] or ""),
    }


def _fresh(row: Any, ttl_days: float = CONTENT_TTL_DAYS) -> bool:
    try:
        return time.time() - float(row["fetched_at"] or 0) <= ttl_days * 86400
    except Exception:
        return False


def get_content(title_key: str) -> dict | None:
    init_content_db()
    try:
        with connect() as conn:
            _ensure(conn)
            row = conn.execute(
                "SELECT * FROM book_content WHERE title_key = ?", (title_key,)
            ).fetchone()
    except Exception:
        return None
    return _row_to_content(row) if row is not None else None


def save_content(title_key: str, data: dict, error: str = "") -> None:
    init_content_db()
    reviews = data.get("reviews") if isinstance(data.get("reviews"), list) else []
    try:
        with connect() as conn:
            _ensure(conn)
            conn.execute(
                "INSERT INTO book_content(title_key, douban_url, summary, source, reviews, fetched_at, error) "
                "VALUES(?,?,?,?,?,?,?) ON CONFLICT(title_key) DO UPDATE SET "
                "douban_url = excluded.douban_url, summary = excluded.summary, "
                "source = excluded.source, reviews = excluded.reviews, "
                "fetched_at = excluded.fetched_at, error = excluded.error",
                (
                    title_key, str(data.get("douban_url") or ""), str(data.get("summary") or ""),
                    str(data.get("summary_source") or ""), json.dumps(reviews, ensure_ascii=False),
                    time.time(), error or "",
                ),
            )
    except Exception as exc:  # noqa: BLE001
        log.warning("简介缓存写入失败：%s", exc)


# ------------------------------------------------------------------ 补齐与附加


def _extract_douban_url(book: dict) -> str:
    for item in book.get("ratings") or []:
        if isinstance(item, dict) and item.get("source") == "douban":
            url = str(item.get("url") or "")
            if url.startswith("http"):
                return url
    url = str(book.get("douban_url") or "")
    return url if url.startswith("http") else ""


def enrich_book(book: dict, force: bool = False) -> dict:
    """补一本书的简介/短评缓存；返回 `{key, ok, error, cached}`。"""
    title = str(book.get("title") or "")
    key = core_key(title)
    if not key:
        return {"key": "", "ok": False, "error": "书名为空", "cached": False}
    existing = get_content(key)
    if existing and not force and _fresh_row(existing) and (existing.get("summary") or existing.get("reviews")):
        return {"key": key, "ok": True, "error": "", "cached": True}
    if existing and not force and _fresh_row(existing) and existing.get("error") == "未找到豆瓣条目":
        # 找不到条目的结果也缓存 TTL，避免每次刷新都重复搜索
        return {"key": key, "ok": False, "error": existing["error"], "cached": True}
    url = _extract_douban_url(book) or (existing or {}).get("douban_url") or ""
    if not url:
        # 豆瓣联想对「【丛书名】主标题」「主标题：副标题」很不友好，依次尝试
        # 原题 / 去副标题 / 去括号前缀，命中即停。
        variants: list[str] = []
        for raw_candidate in (
            title,
            display_title(title),
            category_title(title),
            clean_text(re.sub(r"[（(【\[][^）)】\]]*[）)】\]]", " ", title)),
        ):
            cand = clean_text(raw_candidate)
            if cand and cand not in variants:
                variants.append(cand)
        for cand in variants:
            try:
                url = suggest_douban_url(cand, str(book.get("author") or ""))
            except Exception:
                url = ""
            if url:
                break
    if not url:
        # 找不到条目不写错误覆盖已有内容（除非 force）
        if not existing:
            save_content(key, {"douban_url": ""}, error="未找到豆瓣条目")
        return {"key": key, "ok": False, "error": "未找到豆瓣条目", "cached": False}
    try:
        data = fetch_douban_subject(url)
    except Exception as exc:  # noqa: BLE001 - 单本失败不影响其他
        err = f"{type(exc).__name__}: {exc}"[:160]
        if not existing or force:
            save_content(key, {"douban_url": url}, error=err)
        return {"key": key, "ok": False, "error": err, "cached": False}
    save_content(key, data)
    return {"key": key, "ok": True, "error": "", "cached": False}


def _fresh_row(existing: dict) -> bool:
    try:
        return time.time() - float(existing.get("fetched_at") or 0) <= CONTENT_TTL_DAYS * 86400
    except Exception:
        return False


def enrich_books(books: list[dict], force: bool = False, limit: int | None = None,
                 pause: float = 0.25) -> dict:
    """给一批书补简介/短评（**有网络，慢**，只应由后台线程/CLI/显式按钮调用）。"""
    checked = updated = cached = failed = 0
    for book in (books or [])[:limit] if limit else (books or []):
        result = enrich_book(book, force=force)
        checked += 1
        if result.get("cached"):
            cached += 1
        elif result.get("ok"):
            updated += 1
            time.sleep(max(0.0, pause))
        else:
            failed += 1
    return {"checked": checked, "updated": updated, "cached": cached, "failed": failed}


def attach(books: list[dict]) -> list[dict]:
    """把缓存里的简介/短评贴到书单输出（只读本地，毫秒级）。"""
    if not books:
        return books
    init_content_db()
    keys = [core_key(str(b.get("title") or "")) for b in books]
    rows: dict[str, Any] = {}
    try:
        with connect() as conn:
            _ensure(conn)
            placeholders = ",".join("?" * len(keys))
            for row in conn.execute(
                f"SELECT * FROM book_content WHERE title_key IN ({placeholders})", keys
            ).fetchall():
                rows[str(row["title_key"])] = _row_to_content(row)
    except Exception:
        rows = {}
    for book, key in zip(books, keys):
        cached = rows.get(key)
        content = cached or {}
        douban_url = str(content.get("douban_url") or "") or _extract_douban_url(book)
        book["douban_url"] = douban_url
        book["summary"] = str(content.get("summary") or "")
        book["summary_source"] = str(content.get("summary_source") or "")
        book["reviews"] = content.get("reviews") if isinstance(content.get("reviews"), list) else []
        book["content_ready"] = bool(book["summary"] or book["reviews"])
    return books


def schedule_enrichment(day: str | None = None) -> bool:
    """后台线程补齐当天书单的简介/短评（不阻塞请求）。

    可用环境变量 `DAILY_BOOKS_NO_AUTO_ENRICH=1` 关闭（测试用）。
    """
    if os.environ.get("DAILY_BOOKS_NO_AUTO_ENRICH") == "1":
        return False
    try:
        from .. import config

        if not bool(config.load_settings().get("content_auto_enrich", True)):
            return False
    except Exception:
        pass
    try:
        from . import recommender

        key = day or recommender._today()
    except Exception:
        key = day or "today"
    with _LOCK:
        if key in _INFLIGHT:
            return False
        _INFLIGHT.add(key)

    def work() -> None:
        try:
            from . import recommender

            data = recommender.get_booklist(key)
            if not data or not data.get("books"):
                return
            result = enrich_books(data.get("books") or [])
            if result.get("updated"):
                log.info("豆瓣简介/短评已补齐 %d 本（新抓 %d，失败 %d）",
                         result["checked"], result["updated"], result["failed"])
        except Exception as exc:  # noqa: BLE001 - 后台增强失败不影响书单
            log.warning("后台补简介/短评失败：%s: %s", type(exc).__name__, exc)
        finally:
            with _LOCK:
                _INFLIGHT.discard(key)

    threading.Thread(target=work, name="book-content", daemon=True).start()
    return True

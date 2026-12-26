"""服务启动时：刷新 Z-Library 线上书库与下载历史，并重算今日推荐。

用户诉求：每次启动服务后，自动刷新书库，并且把「已经下载过」的书从推荐里剔除。
- 先用本地数据立刻重算一次推荐（`downloads` 表里下载成功的书直接算已拥有）。
- 若保存了 Z-Library 账号，再用 Playwright 抓取账号的 mylibrary 与 downloads 页，
  连 min 写入快照（`catalog.import_snapshot`），然后再次重算今日推荐。
- 全程在 daemon 线程里，启动接口和页面都不等待它；抓取失败只记状态，保留本地数据。
"""
from __future__ import annotations

import logging
import os
import re
import threading
import time
from typing import Any

from .. import config
from ..db import get_door_state, set_door_state
from . import catalog, recommender
from .zlib_client import ZlibClient, ZlibSession, base_url, credentials

log = logging.getLogger(__name__)

SYNC_STATE_KEY = "library_sync"

CARD_JS = """
els => els.map(e => {
  const q = (s) => (e.querySelector(s) ? e.querySelector(s).innerText.trim() : '');
  return {
    id: e.getAttribute('id'), href: e.getAttribute('href'), title: q('[slot=title]'),
    author: q('[slot=author]'), language: e.getAttribute('language'), year: e.getAttribute('year'),
    publisher: e.getAttribute('publisher'), extension: e.getAttribute('extension'),
    filesize: e.getAttribute('filesize'), rating: e.getAttribute('rating')
  };
})
"""

ROW_JS = """
els => els.map(e => {
  const a = e.querySelector('.book-title a');
  const tds = e.querySelectorAll('td');
  return {
    item_id: e.getAttribute('data-item_id'),
    href: a ? a.getAttribute('href') : '',
    title: a ? a.innerText.trim() : '',
    date: tds[1] ? tds[1].innerText.trim().replace(/\\s+/g, ' ') : ''
  };
})
"""


def _norm(value: Any) -> str | None:
    if value is None:
        return None
    text = str(value).strip()
    return None if text == "" or text.lower() in ("null", "none", "undefined") else text


def _book_id_of(href: str) -> str:
    m = re.search(r"/book/([^/?#]+)", href or "")
    return m.group(1) if m else ""


def _normalize_language(value: Any) -> str | None:
    text = _norm(value)
    if not text:
        return None
    return {
        "chinese": "Chinese", "english": "English", "russian": "Russian",
        "french": "French", "german": "German", "japanese": "Japanese",
    }.get(text.lower(), text.title())


def _scrape_work(page) -> tuple[list[dict], list[dict], str]:
    """在当前已登录页面里抓取线上书库与下载历史。"""
    base = base_url()
    page.goto(f"{base}/profile", timeout=120000, wait_until="domcontentloaded")
    deadline = time.time() + 120
    while time.time() < deadline:
        if "/profile/" in page.url:
            break
        try:
            from urllib.parse import urlparse

            host = (urlparse(page.url).hostname or "").lower()
            if host and not any(tag in host for tag in ("z-lib", "z-library", "1lib", "libb", "zlibrary")):
                raise RuntimeError(f"Z-Library 跳转到异常页面，可能触发反爬校验：{host}")
        except RuntimeError:
            raise
        except Exception:
            pass
        time.sleep(1.0)
    if "/profile/" not in page.url:
        raise RuntimeError(f"登录态无效，没有跳到个人页（当前 {page.url[:80]}）")
    profile_url = page.url.split("#")[0].rstrip("/")

    library: list[dict] = []
    seen: set[tuple[str, str]] = set()
    for n in range(1, 30):
        page.goto(f"{profile_url}/mylibrary?page={n}", timeout=120000,
                  wait_until="domcontentloaded")
        cards: list[dict] = []
        deadline = time.time() + 90
        empty_since: float | None = None
        while time.time() < deadline:
            try:
                title = page.title()
                if page.locator("z-bookcard").count() > 0:
                    # 等 web component 的 slot 内容渲染出来
                    time.sleep(1.0)
                    cards = page.locator("z-bookcard").evaluate_all(CARD_JS)
                    if cards:
                        break
                if "Checking your browser" not in (title or "") and "Just a moment" not in (title or ""):
                    empty_since = empty_since or time.time()
                    if time.time() - empty_since > 3:
                        break
                else:
                    empty_since = None
            except Exception:
                pass
            time.sleep(0.8)
        if not cards:
            break
        new = 0
        for c in cards:
            title_text = _norm(c.get("title")) or ""
            if not title_text:
                continue
            author = _norm(c.get("author")) or ""
            k = (title_text, author)
            if k in seen:
                continue
            seen.add(k)
            item: dict[str, Any] = {"title": title_text}
            if author:
                item["author"] = author
            for field in ("year", "publisher", "language", "extension", "filesize", "rating"):
                val = _norm(c.get(field))
                if val is not None:
                    item[field] = _normalize_language(val) if field == "language" else val
            item["book_id"] = _book_id_of(c.get("href") or "") or _norm(c.get("id")) or ""
            library.append(item)
            new += 1
        if new == 0:
            break

    downloads: list[dict] = []
    seen_dl: set[tuple[str, str]] = set()
    for n in range(1, 100):
        page.goto(f"{base}/users/downloads?page={n}", timeout=120000,
                  wait_until="domcontentloaded")
        rows: list[dict] = []
        deadline = time.time() + 90
        while time.time() < deadline:
            try:
                title = page.title()
                if page.locator("tr.dstats-row").count() > 0:
                    time.sleep(0.8)
                    rows = page.locator("tr.dstats-row").evaluate_all(ROW_JS)
                    if rows:
                        break
                if "Checking your browser" not in (title or "") and "Just a moment" not in (title or ""):
                    if time.time() + 3 < deadline:
                        time.sleep(1.0)
                        rows = page.locator("tr.dstats-row").evaluate_all(ROW_JS)
                    break
            except Exception:
                pass
            time.sleep(0.8)
        if not rows:
            break
        new = 0
        for row in rows:
            title_text = _norm(row.get("title")) or ""
            date = _norm(row.get("date")) or ""
            if not title_text:
                continue
            k = (title_text, date)
            if k in seen_dl:
                continue
            seen_dl.add(k)
            downloads.append({"date": date, "title": title_text,
                              "book_id": _book_id_of(row.get("href") or "")})
            new += 1
        if new == 0:
            break
    return library, downloads, profile_url


def refresh_snapshot() -> dict:
    """登录 Z-Library 抓取最新书库与下载历史，写入快照；不清空已有数据。"""
    creds = credentials()
    if not creds:
        raise RuntimeError("尚未绑定 Z-Library 账号")
    session = ZlibSession("library-sync")
    try:
        client = ZlibClient(session)
        client.login(*creds)   # 幂等；复用持久化 cookies，失败则走完整校验登录
        library, downloads, profile_url = session.run(_scrape_work, timeout=600)
    finally:
        try:
            session.close()
        except Exception:
            pass
    if not library:
        raise RuntimeError("抓到的线上书库为空，保留原书库不覆盖")
    previous = catalog.snapshot()
    snapshot_meta = {
        **previous,
        "captured_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "library": library,
        "downloads": downloads,
    }
    imported = catalog.import_snapshot(library, downloads, snapshot_meta=snapshot_meta)
    return {
        "ok": True, "library": len(library), "downloads": len(downloads),
        "imported": imported, "profile": profile_url,
    }


def _warm_search_and_regenerate(state: dict[str, Any], phase: str) -> None:
    """候选不够（刚剔除已下载书后常见）时后台预热搜索缓存并再算一次，尽量凑满书单。"""
    want = int(config.load_settings().get("book_count") or 10)
    try:
        current = recommender.get_booklist(recommender._today()) or {}
        have = len(current.get("books") or [])
    except Exception:
        have = 0
    if have >= min(want, recommender.COUNT_MAX):
        return
    if not credentials():
        return
    try:
        from . import feedback

        preferred = recommender.preferred_families()
        keywords = recommender.search_keywords(
            [str(r.get("title") or "") for r in catalog.library_rows()],
            liked_authors=feedback.liked_authors(),
            wanted_families=preferred or None,
            limit=recommender.SEARCH_MAX_QUERIES,
        )
        focus = [word for fam in preferred for word in recommender.SEARCH_GENRES.get(fam, ())]
        keywords = list(dict.fromkeys([*focus, *keywords]))[:12]
        warmed = recommender.warm_search_cache(
            keywords, day=state.get("day") or recommender._today(), limit=12
        )
        state[f"warm_search_{phase}"] = warmed
        if warmed.get("searched"):
            result = recommender.generate()
            state["count"] = result.get("count")
            state["day"] = result.get("day")
            log.info("启动预热搜索后重算书单：%s 本", state["count"])
    except Exception as exc:  # noqa: BLE001
        state[f"warm_search_error_{phase}"] = f"{type(exc).__name__}: {exc}"
        log.warning("启动预热搜索失败：%s", exc)


def _sync_once() -> None:
    started = time.strftime("%Y-%m-%dT%H:%M:%S%z")
    state: dict[str, Any] = {"started_at": started, "ok": False}

    # 1) 立刻用本地数据重算：downloads 表的成功记录算已拥有
    try:
        result = recommender.generate()
        state["local_refreshed"] = True
        state["day"] = result.get("day")
        state["count"] = result.get("count")
        log.info("启动推荐重算完成：%s 本", state["count"])
    except Exception as exc:  # noqa: BLE001
        state["local_refreshed"] = False
        state["local_error"] = f"{type(exc).__name__}: {exc}"
        log.warning("启动推荐重算失败：%s", state["local_error"])

    # 2) 后台联网刷新书库/下载历史（可被设置或测试环境关闭）
    if os.environ.get("DAILY_BOOKS_NO_AUTO_SYNC") == "1":
        state["skipped"] = "DAILY_BOOKS_NO_AUTO_SYNC"
    elif not bool(config.load_settings().get("startup_sync", True)):
        state["skipped"] = "startup_sync=false"
    elif not credentials():
        state["skipped"] = "未绑定 Z-Library 账号"
    else:
        try:
            sync = refresh_snapshot()
            state.update(sync)
            state["ok"] = True
            log.info("启动书库刷新完成：线上书库 %d 本，下载历史 %d 条",
                     sync.get("library") or 0, sync.get("downloads") or 0)
            # 3) 用最新书库/下载历史再算一次今日推荐
            try:
                result = recommender.generate()
                state["regenerated"] = True
                state["count"] = result.get("count")
                state["day"] = result.get("day")
            except Exception as exc:  # noqa: BLE001
                state["regenerated"] = False
                state["regen_error"] = f"{type(exc).__name__}: {exc}"
                log.warning("刷新书库后重算推荐失败：%s", state["regen_error"])
        except Exception as exc:  # noqa: BLE001
            state["ok"] = False
            state["error"] = f"{type(exc).__name__}: {exc}"
            log.warning("启动书库刷新失败（保留本地数据）：%s", state["error"])
    # 4) 排除已下载后候选可能不够：后台预热搜索缓存并补齐书单（尽量保持 30 本）
    _warm_search_and_regenerate(state, "startup")
    state["finished_at"] = time.strftime("%Y-%m-%dT%H:%M:%S%z")
    try:
        set_door_state(SYNC_STATE_KEY, state)
    except Exception:
        pass


def sync_status() -> dict:
    data = get_door_state(SYNC_STATE_KEY, {})
    return dict(data) if isinstance(data, dict) else {}


def schedule_startup() -> bool:
    """启动服务时调用；起 daemon 线程立刻重算并尝试刷新书库。"""
    if os.environ.get("DAILY_BOOKS_NO_AUTO_SYNC") == "1":
        return False
    try:
        if not bool(config.load_settings().get("startup_sync", True)):
            return False
    except Exception:
        pass
    threading.Thread(target=_sync_once, name="library-sync", daemon=True).start()
    return True

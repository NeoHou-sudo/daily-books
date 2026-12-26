"""线上书库目录：Z-Library 快照导入、标签聚合、检索与统计。

数据落在 `catalog_books` 表（`origin="library"` 表示线上书库，
`origin="downloads"` 表示下载历史）。推荐模块通过 `snapshot()` 读取原始快照
（Z-Recommend / 热门搜索等非书库元数据存在 door_state 的 `catalog_snapshot` 键里），
书库与下载历史则直接查表，因此两边看到的是同一份数据。
"""
from __future__ import annotations

import re
import time
from typing import Any

from .. import config
from ..db import connect, get_door_state, init_db, set_door_state
from .taxonomy import (
    HIDDEN_CATEGORIES,
    category_title,
    clean_author,
    clean_text,
    core_key,
    display_title,
    primary_category,
)

# Z-Library 入口拿不到时的兜底域名（官方域名会变动，door 模块正常时不会用到）。
DEFAULT_ZLIB_BASE = "https://z-lib.by"
# 原始快照（Z-Recommend、热门搜索、下载历史、采集时间）在 door_state 里的键。
SNAPSHOT_KEY = "catalog_snapshot"

_ORIGIN_LIBRARY = "library"
_ORIGIN_DOWNLOADS = "downloads"


# ------------------------------------------------------------------ 小工具


def _base() -> str:
    """当前可用的 Z-Library 入口（不带尾部斜杠）。

    目录是高频读接口，先读 door 缓存（不发网络请求）；只有缓存里没有地址时
    才调 `current_address()` 触发一次发现，最后退回设置与内置默认域名。
    """
    address = ""
    try:
        from .zlib_door import cached_entry, current_address

        cached = cached_entry() or {}
        address = str(cached.get("address") or "").strip()
        if not address:
            address = str(current_address() or "").strip()
    except Exception:
        address = ""
    if address:
        return address.rstrip("/")
    try:
        explicit = str(config.load_settings().get("zlib_base") or "").strip()
    except Exception:
        explicit = ""
    if explicit:
        return explicit.rstrip("/")
    return DEFAULT_ZLIB_BASE


def zlib_base() -> str:
    """当前 Z-Library 入口（公开版，给书单模块拼链接用，只解析一次）。"""
    return _base()


def zlib_url(title: str) -> str:
    """拼出 Z-Library 搜索直达地址。"""
    import urllib.parse

    return f"{_base()}/s/{urllib.parse.quote(title, safe='')}?"


def _url_with(title: str, base: str) -> str:
    """用已解析好的入口拼地址（列表场景避免每本书都探一次入口）。"""
    import urllib.parse

    return f"{base}/s/{urllib.parse.quote(title, safe='')}?"


def _year_of(text: str) -> str:
    """从任意文本里抠出四位年份。"""
    match = re.search(r"(?:19|20)\d{2}", text or "")
    return match.group(0) if match else ""


def _row_to_book(row: Any, base: str | None = None) -> dict:
    """catalog_books 行 -> 契约里的 CatalogBook。"""
    title = str(row["title"] or "")
    return {
        "title": title,
        "author": str(row["author"] or ""),
        "category": str(row["category"] or "其他"),
        "year": str(row["year"] or ""),
        "publisher": str(row["publisher"] or ""),
        "language": str(row["language"] or ""),
        "extension": str(row["extension"] or ""),
        "rating": round(float(row["rating"] or 0), 2),
        "filesize": str(row["filesize"] or ""),
        "book_id": str(row["book_id"] or ""),
        "zlib_url": _url_with(title, base) if base else zlib_url(title),
    }


def _dedupe_key(title: str) -> str:
    """去重键：core_key(title)，不同版本/册数视为同一本。"""
    return core_key(title)


def _ensure_dedupe_column(conn) -> None:
    """确保 catalog_books 有 dedupe_key 列（旧库自动补列并回填）。"""
    columns = {row["name"] for row in conn.execute("PRAGMA table_info(catalog_books)").fetchall()}
    if "dedupe_key" in columns:
        return
    conn.execute("ALTER TABLE catalog_books ADD COLUMN dedupe_key TEXT NOT NULL DEFAULT ''")
    conn.execute("CREATE INDEX IF NOT EXISTS idx_catalog_dedupe ON catalog_books(dedupe_key)")
    rows = conn.execute("SELECT id, title FROM catalog_books").fetchall()
    conn.executemany(
        "UPDATE catalog_books SET dedupe_key = ? WHERE id = ?",
        [(_dedupe_key(row["title"]), row["id"]) for row in rows],
    )


def _existing_index(conn) -> dict[str, dict]:
    """已入库条目索引：dedupe_key -> {id, title, author, origin, ...}。"""
    index: dict[str, dict] = {}
    rows = conn.execute(
        "SELECT id, title, author, category, year, publisher, language, extension,"
        " rating, filesize, book_id, origin, dedupe_key FROM catalog_books ORDER BY id"
    ).fetchall()
    for row in rows:
        key = str(row["dedupe_key"] or "") or _dedupe_key(row["title"])
        if not key:
            continue
        current = index.get(key)
        # 同一 core_key 已有 library 行时，优先用它承载后续合并
        if current is None or (current["origin"] != _ORIGIN_LIBRARY
                               and row["origin"] == _ORIGIN_LIBRARY):
            item = dict(row)
            item["dedupe_key"] = key
            index[key] = item
    return index


def _fill_missing(row: dict, item: dict, author: str) -> dict:
    """已入库行 + 新快照条目：只补空字段，不覆盖已有值。"""
    merged = dict(row)
    pairs = (
        ("author", author),
        ("year", _year_of(str(item.get("year") or ""))),
        ("publisher", clean_text(item.get("publisher") or "")),
        ("language", clean_text(item.get("language") or "")),
        ("extension", clean_text(item.get("extension") or "")),
        ("filesize", clean_text(item.get("filesize") or "")),
        ("book_id", clean_text(item.get("book_id") or item.get("zlib_id") or "")),
    )
    for field, value in pairs:
        if not str(merged.get(field) or "").strip() and value:
            merged[field] = value
    if not float(merged.get("rating") or 0) and item.get("rating"):
        merged["rating"] = float(item.get("rating") or 0)
    return merged


def _merge_author_hints(items: list[dict]) -> dict[str, str]:
    """快照里其它条目（Z-Recommend / 热门搜索）提供的作者，用于补下载记录的空作者。"""
    hints: dict[str, str] = {}
    for item in items:
        if not isinstance(item, dict):
            continue
        key = core_key(item.get("title", ""))
        author = clean_author(item.get("author") or "")
        if key and author:
            hints.setdefault(key, author)
    return hints


# 待插入行元组的字段顺序（与 INSERT 语句一致）。
_INSERT_FIELDS = (
    "title", "author", "category", "year", "publisher", "language", "extension",
    "rating", "filesize", "book_id", "origin", "updated_at", "dedupe_key",
)


def _merge_into_row(row: list, merged: dict) -> None:
    """把合并结果写回同批待插入的行（只补空字段）。"""
    for index, field in enumerate(_INSERT_FIELDS):
        if field in ("origin", "updated_at", "dedupe_key"):
            continue
        if not row[index] and merged.get(field):
            row[index] = merged[field]


# ------------------------------------------------------------------ 导入


def import_snapshot(library: list[dict[str, Any]],
                    downloads: list[dict[str, Any]] | None = None,
                    snapshot_meta: dict[str, Any] | None = None) -> dict:
    """把 Z-Library 线上书库元数据写进 catalog_books，返回 {imported, skipped}。

    按 `core_key(title)` 去重：同一本书的不同版本/册数、已入库的条目都算 skipped。
    下载历史以 `origin="downloads"` 一并入库，供目录检索使用。
    `snapshot_meta` 可传完整快照（含 Z-Recommend / 热门搜索），供推荐模块使用。
    """
    init_db()
    library = [item for item in (library or []) if isinstance(item, dict)]
    downloads = [item for item in (downloads or []) if isinstance(item, dict)]
    meta = snapshot_meta if isinstance(snapshot_meta, dict) else {}
    recommend = [item for item in (meta.get("zrecommend") or []) if isinstance(item, dict)]
    hints = _merge_author_hints([*recommend, *_iter_hot_items(meta)])
    now = time.time()
    skipped = 0
    inserted: list[list] = []
    updated: list[dict] = []

    with connect() as conn:
        _ensure_dedupe_column(conn)
        index = _existing_index(conn)

        def queue(item: dict, origin: str) -> None:
            nonlocal skipped
            title = clean_text(item.get("title") or "")
            if not title:
                skipped += 1
                return
            key = _dedupe_key(title)
            if not key:
                skipped += 1
                return
            author = clean_author(item.get("author") or "") or hints.get(key, "")
            existing = index.get(key)
            if existing is not None:
                skipped += 1
                merged = _fill_missing(existing, item, author)
                if existing.get("id") is None:
                    # 同一批里刚排队、还没写入的行：直接改待插入的数据
                    row = existing.get("_row")
                    if isinstance(row, list):
                        _merge_into_row(row, merged)
                    index[key] = merged
                    return
                changed = {k: v for k, v in merged.items()
                           if k not in ("id", "dedupe_key") and v != existing.get(k)}
                if changed:
                    updated.append({"id": existing["id"], **changed})
                    index[key] = merged
                return
            # 分类只看书名：作者名会把书带偏（例如《三体》作者「刘慈欣」
            # 命中经典文学规则，就会被误判成文学）。书名判不出类别时才用作者兜底。
            category = primary_category(category_title(title))
            if category == "其他" and author:
                category = primary_category(f"{title} {author}")
            row = [
                display_title(title),
                author,
                category,
                _year_of(str(item.get("year") or "")),
                clean_text(item.get("publisher") or ""),
                clean_text(item.get("language") or ""),
                clean_text(item.get("extension") or ""),
                float(item.get("rating") or 0),
                clean_text(item.get("filesize") or ""),
                clean_text(item.get("book_id") or item.get("zlib_id") or ""),
                origin,
                now,
                key,
            ]
            inserted.append(row)
            index[key] = {
                "id": None, "title": display_title(title), "author": author,
                "origin": origin, "dedupe_key": key, "_row": row,
            }

        for item in library:
            queue(item, _ORIGIN_LIBRARY)
        for item in downloads:
            queue(item, _ORIGIN_DOWNLOADS)

        if inserted:
            conn.executemany(
                "INSERT INTO catalog_books"
                " (title, author, category, year, publisher, language, extension, rating,"
                "  filesize, book_id, origin, updated_at, dedupe_key)"
                " VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                inserted,
            )
        for row in updated:
            fields = [name for name in row if name != "id"]
            assignments = ", ".join(f"{name} = ?" for name in fields)
            conn.execute(
                f"UPDATE catalog_books SET {assignments}, updated_at = ? WHERE id = ?",
                [*[row[name] for name in fields], now, row["id"]],
            )
        imported = len(inserted)

    save_snapshot_meta(snapshot_meta if snapshot_meta is not None
                       else {"library": library, "downloads": downloads})
    return {"imported": imported, "skipped": skipped}


def _iter_hot_items(snapshot_meta: dict[str, Any] | None) -> list[dict]:
    """快照里的 Z-Library 热门搜索条目。"""
    if not isinstance(snapshot_meta, dict):
        return []
    queries = snapshot_meta.get("zlib_hot_queries")
    if not isinstance(queries, dict):
        return []
    return [item for items in queries.values() if isinstance(items, list)
            for item in items if isinstance(item, dict)]


def save_snapshot_meta(snapshot: dict[str, Any]) -> None:
    """记下导入时间和原始快照（推荐模块要用 Z-Recommend / 热门搜索）。

    入参是完整的快照字典（`library` / `downloads` / `zrecommend` /
    `zlib_hot_queries` 等键），不认识的键忽略；库表里已有的数据不受影响。
    """
    if not isinstance(snapshot, dict):
        return
    library = [item for item in (snapshot.get("library") or []) if isinstance(item, dict)]
    downloads = [item for item in (snapshot.get("downloads") or []) if isinstance(item, dict)]
    hot = snapshot.get("zlib_hot_queries")
    previous = get_door_state(SNAPSHOT_KEY, {}) or {}
    if not isinstance(previous, dict):
        previous = {}
    stored = {
        "captured_at": str(snapshot.get("captured_at")
                           or time.strftime("%Y-%m-%dT%H:%M:%S%z")),
        "library": library,
        "downloads": downloads,
        "zrecommend": [item for item in (snapshot.get("zrecommend") or [])
                       if isinstance(item, dict)] or previous.get("zrecommend", []),
        "zlib_hot_queries": hot if isinstance(hot, dict) else previous.get("zlib_hot_queries", {}),
    }
    set_door_state(SNAPSHOT_KEY, stored)


def snapshot() -> dict:
    """读回原始快照；没有导入过时返回空壳（不抛异常）。"""
    data = get_door_state(SNAPSHOT_KEY, {})
    if not isinstance(data, dict):
        return {"library": [], "downloads": [], "zrecommend": [], "zlib_hot_queries": {}}
    return {
        "captured_at": str(data.get("captured_at") or ""),
        "library": data.get("library") or [],
        "downloads": data.get("downloads") or [],
        "zrecommend": data.get("zrecommend") or [],
        "zlib_hot_queries": data.get("zlib_hot_queries") or {},
    }


def library_rows() -> list[dict]:
    """书库里已有的书（title/author），供推荐模块排除「已拥有」。"""
    init_db()
    with connect() as conn:
        rows = conn.execute(
            "SELECT title, author FROM catalog_books WHERE origin = ?", (_ORIGIN_LIBRARY,)
        ).fetchall()
    return [{"title": str(r["title"] or ""), "author": str(r["author"] or "")} for r in rows]


def download_rows() -> list[dict]:
    """下载历史里的书（title），同样用于排除「已拥有」。

    同一本书既在书库又在下载历史时，导入阶段会合并成 library 一行，
    这里用快照里的下载标题补齐，保证「下载过」也算已拥有。
    """
    init_db()
    with connect() as conn:
        rows = conn.execute(
            "SELECT title, author FROM catalog_books WHERE origin = ?", (_ORIGIN_DOWNLOADS,)
        ).fetchall()
    out = [{"title": str(r["title"] or ""), "author": str(r["author"] or "")} for r in rows]
    seen = {core_key(item["title"]) for item in out}
    for item in snapshot().get("downloads") or []:
        if not isinstance(item, dict):
            continue
        title = clean_text(item.get("title") or "")
        key = core_key(title)
        if title and key and key not in seen:
            seen.add(key)
            out.append({"title": title, "author": clean_author(item.get("author") or "")})
    # 实际下载成功记录（downloads 表）也必须算已拥有：不能只依赖快照里的下载历史，
    # 否则「乙女游戏逃生版」这类刚下载过的书还会被推荐。
    try:
        with connect() as conn:
            rows = conn.execute(
                "SELECT DISTINCT title FROM downloads WHERE ok = 1 AND title IS NOT NULL"
            ).fetchall()
    except Exception:
        rows = []
    for row in rows:
        title = clean_text(row["title"] or "")
        key = core_key(title)
        if title and key and key not in seen:
            seen.add(key)
            out.append({"title": title, "author": ""})
    return out


# ------------------------------------------------------------------ 标签 / 检索 / 统计


def _disabled_formats() -> set[str]:
    """当前设置里被禁用的格式（小写、去掉前导点）。

    后台「格式设置」关掉的格式不再展示，也不参与下载挑选，
    口径与 `zlib_client.format_priority()` 保持一致。
    """
    try:
        settings = config.load_settings()
    except Exception:
        return set()
    return {str(x).lower().lstrip(".") for x in (settings.get("format_disabled") or [])}


def formats() -> list[dict]:
    """按格式聚合的格式列表，数量降序，末尾追加「全部」。

    只统计 `extension` 非空且不在禁用列表里的格式；
    「全部」数量等于这些可见格式的数量之和（与 `tags()` 的口径一致）。
    """
    init_db()
    disabled = _disabled_formats()
    with connect() as conn:
        rows = conn.execute(
            "SELECT extension, COUNT(*) AS n FROM catalog_books"
            " WHERE extension IS NOT NULL AND extension != ''"
            " GROUP BY extension ORDER BY n DESC, extension"
        ).fetchall()
    items: list[dict] = []
    for r in rows:
        ext = str(r["extension"] or "").strip()
        if not ext or ext.lower() in disabled:
            continue
        items.append({"ext": ext, "count": int(r["n"])})
    total = sum(item["count"] for item in items)
    items.append({"ext": "", "count": total})
    return items


def tags() -> list[dict]:
    """按分类聚合的标签列表，数量降序，末尾追加「全部」。

    与旧项目一致：`HIDDEN_CATEGORIES`（成人向加料）不出现在公开标签里，
    「全部」也只统计可见分类，保证标签数量之和与列表分页总数一致。
    """
    init_db()
    with connect() as conn:
        rows = conn.execute(
            "SELECT category, COUNT(*) AS n FROM catalog_books GROUP BY category ORDER BY n DESC, category"
        ).fetchall()
    items = [{"tag": str(r["category"] or "其他"), "count": int(r["n"])}
             for r in rows if str(r["category"] or "") not in HIDDEN_CATEGORIES]
    total = sum(item["count"] for item in items)
    items.append({"tag": "全部", "count": total})
    return items


def search(tag: str = "", q: str = "", page: int = 1, page_size: int = 24,
           include_hidden: bool = False, format: str = "") -> dict:
    """按标签过滤 + 标题/作者模糊匹配 + 格式筛选，分页返回契约形状。

    不带标签时同样不返回隐藏分类（与 `tags()` 的口径一致）。
    `format` 为空或 `all` 时不过滤，否则只返回 `extension` 匹配的书
    （大小写不敏感）。
    """
    init_db()
    page = max(1, int(page or 1))
    page_size = max(1, min(120, int(page_size or 24)))
    where: list[str] = []
    params: list[Any] = []
    tag = clean_text(tag)
    if tag and tag != "全部":
        where.append("category = ?")
        params.append(tag)
    elif not include_hidden:
        hidden = sorted(HIDDEN_CATEGORIES)
        if hidden:
            where.append("category NOT IN (%s)" % ", ".join("?" * len(hidden)))
            params.extend(hidden)
    fmt = clean_text(format)
    if fmt and fmt.lower() != "all":
        where.append("LOWER(extension) = ?")
        params.append(fmt.lower())
    keyword = clean_text(q)
    if keyword:
        like = f"%{keyword}%"
        where.append("(title LIKE ? OR author LIKE ?)")
        params.extend([like, like])
    clause = (" WHERE " + " AND ".join(where)) if where else ""

    with connect() as conn:
        total = int(conn.execute(
            f"SELECT COUNT(*) AS n FROM catalog_books{clause}", params
        ).fetchone()["n"])
        offset = (page - 1) * page_size
        rows = conn.execute(
            f"SELECT * FROM catalog_books{clause}"
            " ORDER BY rating DESC, year DESC, id DESC LIMIT ? OFFSET ?",
            [*params, page_size, offset],
        ).fetchall()
    pages = max(1, (total + page_size - 1) // page_size)
    base = _base() if rows else ""
    return {
        "ok": True,
        "total": total,
        "page": page,
        "page_size": page_size,
        "pages": pages,
        "books": [_row_to_book(row, base) for row in rows],
    }


def stats() -> dict:
    """目录概况：总数、分类分布、最近导入时间。"""
    init_db()
    with connect() as conn:
        rows = conn.execute(
            "SELECT category, COUNT(*) AS n FROM catalog_books GROUP BY category ORDER BY n DESC, category"
        ).fetchall()
        last = conn.execute("SELECT MAX(updated_at) AS t FROM catalog_books").fetchone()["t"]
    last_import_at = ""
    if last:
        last_import_at = time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(float(last)))
    by_category = {str(r["category"] or "其他"): int(r["n"])
                   for r in rows if str(r["category"] or "") not in HIDDEN_CATEGORIES}
    return {
        "ok": True,
        "total": sum(by_category.values()),
        "by_category": by_category,
        "last_import_at": last_import_at,
    }

"""离线数据导出：给安卓本地引擎同步用的数据包。

安卓端不再依赖后端服务，但需要一份本地数据（书库、候选快照、豆瓣池、口味反馈、
历史书单）。这里把桌面端已有数据打包成 JSON，用户在安卓端导入即可离线运行。

**安全边界**：只导出推荐/目录需要的非机密数据；Z-Library 账号、大模型密钥、
会话密钥、下载目录等一律不导出。
"""
from __future__ import annotations

import time

from fastapi import APIRouter, Depends

from .. import __version__, config
from ..db import connect, init_db
from ..services import recommender
from .deps import require_session

router = APIRouter(prefix="/api/export", tags=["export"],
                   dependencies=[Depends(require_session)])

BUNDLE_FORMAT = "daily-books-bundle-v1"

# 允许同步给安卓端的设置项（纯偏好，不含凭证/本机路径）。
SAFE_SETTING_KEYS = (
    "book_count", "explore_ratio", "format_priority", "format_disabled",
    "auto_refill", "catalog_page_size", "theme",
)


def _catalog_rows() -> list[dict]:
    init_db()
    with connect() as conn:
        rows = conn.execute(
            "SELECT id, title, author, category, year, publisher, language, extension,"
            " rating, filesize, book_id, origin FROM catalog_books ORDER BY id"
        ).fetchall()
    return [{
        "id": int(r["id"]),
        "title": str(r["title"] or ""),
        "author": str(r["author"] or ""),
        "category": str(r["category"] or "其他"),
        "year": str(r["year"] or ""),
        "publisher": str(r["publisher"] or ""),
        "language": str(r["language"] or ""),
        "extension": str(r["extension"] or ""),
        "rating": float(r["rating"] or 0),
        "filesize": str(r["filesize"] or ""),
        "book_id": str(r["book_id"] or ""),
        "origin": str(r["origin"] or "library"),
    } for r in rows]


def _taste_rows() -> list[dict]:
    init_db()
    with connect() as conn:
        rows = conn.execute(
            "SELECT tag_key, alpha, beta FROM tag_taste ORDER BY tag_key"
        ).fetchall()
    return [{"tag_key": str(r["tag_key"]), "alpha": float(r["alpha"]),
             "beta": float(r["beta"])} for r in rows]


def _search_cache() -> list[dict]:
    """每个搜索词最新一份缓存（未过期的），让安卓端也立刻有相同的候选供给。"""
    init_db()
    try:
        with connect() as conn:
            conn.execute(recommender._SEARCH_TABLE)
            rows = conn.execute(
                "SELECT keyword, payload, created_at FROM search_cache "
                "ORDER BY created_at DESC"
            ).fetchall()
    except Exception:
        return []
    cutoff = time.time() - recommender.SEARCH_CACHE_DAYS * 86400
    seen: set[str] = set()
    out: list[dict] = []
    import json

    for row in rows:
        keyword = str(row["keyword"] or "")
        if not keyword or keyword in seen or float(row["created_at"] or 0) < cutoff:
            continue
        seen.add(keyword)
        try:
            cards = json.loads(row["payload"])
        except Exception:
            continue
        if isinstance(cards, list) and cards:
            out.append({"keyword": keyword, "cards": cards,
                        "created_at": float(row["created_at"] or 0)})
    return out


def build_bundle() -> dict:
    """构造导出包（纯本地读取，不发网络请求）。"""
    settings = config.load_settings()
    safe_settings = {key: settings.get(key) for key in SAFE_SETTING_KEYS if key in settings}
    return {
        "format": BUNDLE_FORMAT,
        "version": __version__,
        "exported_at": time.strftime("%Y-%m-%d %H:%M:%S"),
        "settings": safe_settings,
        "catalog": _catalog_rows(),
        "snapshot": {
            "zrecommend": recommender.catalog.snapshot().get("zrecommend") or [],
            "zlib_hot_queries": recommender.catalog.snapshot().get("zlib_hot_queries") or {},
        },
        "douban_pool": recommender.load_douban_pool(allow_fetch=False),
        "feedback": [
            {"title_key": row.get("title_key", ""), "title": row.get("title", ""),
             "verdict": row.get("verdict", ""), "family": row.get("family", ""),
             "created_at": float(row.get("created_at") or 0)}
            for row in _feedback_rows()
        ],
        "tag_taste": _taste_rows(),
        "booklists": _booklists(),
        "search_cache": _search_cache(),
    }


def _feedback_rows() -> list[dict]:
    init_db()
    with connect() as conn:
        rows = conn.execute(
            "SELECT title_key, title, verdict, family, created_at FROM feedback "
            "ORDER BY created_at DESC"
        ).fetchall()
    return [dict(r) for r in rows]


def _booklists() -> list[dict]:
    return recommender.history(30)


@router.get("/bundle")
def export_bundle() -> dict:
    """导出 Android 离线引擎所需的全部本地数据（不含任何凭证）。"""
    bundle = build_bundle()
    return {"ok": True, **bundle}

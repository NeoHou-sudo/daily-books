"""启动自动刷新书库 / 已下载书排除推荐。"""
from __future__ import annotations

import json

from app.db import connect, get_door_state, set_door_state
from app.services import catalog, library_sync, recommender


def _add_download(title: str, ok: int = 1) -> None:
    with connect() as conn:
        conn.execute(
            "INSERT INTO downloads(job_id, title, ok, file, ext, rating, size, error, created_at)"
            " VALUES(?,?,?,?,?,?,?,?,?)",
            ("job-test", title, ok, "", "", 0, 0, "", 1.0),
        )


def test_successful_downloads_count_as_owned(clean_db):
    _add_download("乙女游戏逃生版（无限流）", ok=1)
    _add_download("恶意 = 悪意", ok=1)
    _add_download("下载失败的书", ok=0)
    rows = catalog.download_rows()
    titles = [r["title"] for r in rows]
    assert "乙女游戏逃生版（无限流）" in titles and "恶意 = 悪意" in titles
    assert "下载失败的书" not in titles
    owned = recommender.owned_keys([], rows)
    assert recommender.is_owned("乙女游戏逃生版", owned) is True
    assert recommender.is_owned("恶意", owned) is True
    assert recommender.is_owned("钟表馆事件", owned) is False


def test_downloads_are_excluded_from_recommendations_even_with_empty_pool(clean_db, monkeypatch):
    """即使候选池为空，已成功下载的书也不能再进推荐（owned 包含 downloads 表）。"""
    _add_download("乙女游戏逃生版（无限流）", ok=1)
    lib: list[dict] = []
    dls = catalog.download_rows()
    owned = recommender.owned_keys(lib, dls)
    assert owned
    assert recommender.is_owned("乙女游戏逃生版", owned)


def test_schedule_startup_respects_test_env(monkeypatch):
    monkeypatch.setenv("DAILY_BOOKS_NO_AUTO_SYNC", "1")
    assert library_sync.schedule_startup() is False


def test_schedule_startup_can_be_disabled_by_setting(clean_db, monkeypatch):
    monkeypatch.delenv("DAILY_BOOKS_NO_AUTO_SYNC", raising=False)
    from app import config

    config.save_settings({"startup_sync": False})
    assert library_sync.schedule_startup() is False


def test_sync_once_local_recompute_and_skip_without_credentials(clean_db, monkeypatch):
    monkeypatch.setenv("DAILY_BOOKS_NO_AUTO_SYNC", "1")
    calls = {"generate": 0}

    def fake_generate(count=None):
        calls["generate"] += 1
        return {"day": "2026-12-26", "count": 30, "books": []}

    monkeypatch.setattr(library_sync.recommender, "generate", fake_generate)
    monkeypatch.setattr(library_sync, "credentials", lambda: None)
    library_sync._sync_once()
    assert calls["generate"] == 1
    state = get_door_state("library_sync", {})
    assert state["finished_at"]
    assert state["skipped"] == "DAILY_BOOKS_NO_AUTO_SYNC"
    assert state["local_refreshed"] is True


def test_sync_once_refreshes_library_then_regenerates(clean_db, monkeypatch):
    monkeypatch.delenv("DAILY_BOOKS_NO_AUTO_SYNC", raising=False)
    from app import config

    config.save_settings({"startup_sync": True})
    calls: list[str] = []

    def fake_generate(count=None):
        calls.append("generate")
        if len(calls) == 1:
            return {"day": "2026-12-26", "count": 19, "books": []}
        return {"day": "2026-12-26", "count": 30, "books": []}

    def fake_refresh():
        calls.append("refresh")
        return {"ok": True, "library": 120, "downloads": 13, "imported": {"imported": 1}}

    monkeypatch.setattr(library_sync.recommender, "generate", fake_generate)
    monkeypatch.setattr(library_sync, "refresh_snapshot", fake_refresh)
    monkeypatch.setattr(library_sync, "credentials", lambda: ("a@b.c", "pw"))
    # 避免真的去预热搜索
    monkeypatch.setattr(library_sync, "_warm_search_and_regenerate", lambda state, phase: None)
    library_sync._sync_once()
    assert calls == ["generate", "refresh", "generate"]
    state = get_door_state("library_sync", {})
    assert state["ok"] is True and state["library"] == 120
    assert state["regenerated"] is True and state["count"] == 30


def test_sync_status_roundtrip(clean_db):
    assert library_sync.sync_status() == {}
    set_door_state("library_sync", {"ok": True, "count": 30})
    data = library_sync.sync_status()
    assert data["ok"] is True and data["count"] == 30
    assert json.loads(json.dumps(data)) == data


def test_boxed_set_download_excludes_contained_single_book(clean_db):
    """下载了包含单本的套装，推荐里也不能再出现其中单本（如《如首无作祟之物》）。"""
    _add_download("三津田信三经典推理小说集（套装共四册）包括如首无作祟之物、如水魑沉没之物", ok=1)
    owned = recommender.owned_keys([], catalog.download_rows())
    assert recommender.is_owned("如首无作祟之物", owned) is True
    assert recommender.is_owned("钟表馆事件", owned) is False

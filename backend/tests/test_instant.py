"""热路径离线化：书单生成不发网络、不等大模型、只读缓存。"""
from __future__ import annotations

import time

import pytest
from app import config
from app.services import catalog
from app.services import recommender as r

LIBRARY = [
    {"title": "斗破苍穹", "author": "天蚕土豆"},
    {"title": "诡秘之主", "author": "爱潜水的乌贼"},
    {"title": "雪中悍刀行", "author": "烽火戏诸侯"},
    {"title": "剑来", "author": "烽火戏诸侯"},
    {"title": "盗墓笔记", "author": "南派三叔"},
    {"title": "围城", "author": "钱钟书"},
]

SNAPSHOT = {
    "zrecommend": [
        {"title": "白夜行", "author": "东野圭吾"},
        {"title": "万历十五年", "author": "黄仁宇"},
        {"title": "百年孤独", "author": "加西亚·马尔克斯"},
        {"title": "三体", "author": "刘慈欣"},
    ],
    "zlib_hot_queries": {
        "玄幻": [
            {"title": "大奉打更人", "author": "卖报小郎君", "language": "chinese", "rating": 5.0},
            {"title": "完美世界", "author": "辰东", "language": "chinese", "rating": 5.0},
        ],
        "悬疑": [{"title": "沙海", "author": "南派三叔", "language": "chinese", "rating": 5.0}],
        "科幻": [{"title": "沙丘", "author": "弗兰克·赫伯特", "language": "chinese", "rating": 5.0}],
        "历史": [{"title": "人类简史", "author": "尤瓦尔·赫拉利", "language": "chinese", "rating": 5.0}],
    },
}


@pytest.fixture()
def seeded(clean_db, monkeypatch):
    catalog.import_snapshot(LIBRARY, [], snapshot_meta=SNAPSHOT)
    monkeypatch.setattr(r, "load_douban_pool", lambda *a, **k: [])
    # 真实搜索一调用就炸：用来证明热路径根本没碰它
    monkeypatch.setattr(r, "searcher", lambda keyword: (_ for _ in ()).throw(AssertionError("热路径不该搜索")))
    return catalog


def test_generate_never_touches_network(seeded, monkeypatch):
    """生成书单期间任何网络调用都应该导致失败；正常生成说明完全离线。"""
    import httpx

    def boom(*args, **kwargs):
        raise AssertionError("热路径发起了网络请求")

    monkeypatch.setattr(httpx, "Client", boom)
    monkeypatch.setattr(httpx, "get", boom)
    monkeypatch.setattr(httpx, "post", boom)
    monkeypatch.setattr(r, "load_douban_pool", lambda *a, **k: [])

    data = r.generate(5)
    assert data["count"] >= 1
    assert all(b["why"] for b in data["books"])


def test_generate_skips_sync_llm(seeded, monkeypatch):
    """启用大模型也不在请求内同步等待：generate 立刻返回模板文案。"""
    from app.services import llm as llm_svc

    monkeypatch.setattr(config, "load_settings",
                        lambda: {"book_count": 5, "explore_ratio": 0.0, "llm_enabled": True,
                                 "format_priority": [], "format_disabled": []})
    called = {"n": 0}

    def slow_chat(*args, **kwargs):
        called["n"] += 1
        time.sleep(1.0)
        return "1. 模板之外的模型理由"

    monkeypatch.setattr(llm_svc, "active_provider", lambda: {"id": 1})
    monkeypatch.setattr(llm_svc, "chat", slow_chat)
    # 后台线程里 `from .llm import chat` 也要拿到慢函数
    monkeypatch.setattr(r, "schedule_llm_reasons", lambda day=None: False)

    started = time.perf_counter()
    data = r.generate(5)
    elapsed = time.perf_counter() - started
    assert elapsed < 2.0, f"generate 被大模型阻塞了 {elapsed:.1f}s"
    assert called["n"] == 0
    assert all(b["why_source"] == "template" for b in data["books"])


def test_schedule_llm_reasons_updates_in_background(seeded, monkeypatch):
    """显式开启后台任务后，推荐语会被替换成 LLM 文案。"""
    from app.services import llm as llm_svc

    monkeypatch.setattr(config, "load_settings",
                        lambda: {"book_count": 3, "explore_ratio": 0.0, "llm_enabled": True,
                                 "format_priority": [], "format_disabled": []})
    monkeypatch.setattr(llm_svc, "active_provider", lambda: {"id": 1})
    monkeypatch.setattr(llm_svc, "chat", lambda *a, **k: "1. 这是模型写的推荐理由")
    real_schedule = r.schedule_llm_reasons
    monkeypatch.setattr(r, "schedule_llm_reasons", lambda day=None: True)  # generate 不启动真线程

    data = r.generate(3)
    day = data["day"]
    # 重置防重入集合后手动启动后台任务
    r._LLM_INFLIGHT.discard(day)
    assert real_schedule(day) is True
    deadline = time.time() + 5
    saved = None
    while time.time() < deadline:
        saved = r.get_booklist(day)
        if saved and saved["books"] and saved["books"][0].get("why_source") == "llm":
            break
        time.sleep(0.05)
    assert saved is not None
    assert saved["books"][0]["why_source"] == "llm"
    assert saved["books"][0]["why"] == "这是模型写的推荐理由"


def test_search_candidates_default_cache_only(seeded, monkeypatch):
    """load_douban_pool 正常返回空；搜索词即便有缺口也只读缓存，不调用 searcher。"""
    # 先放一条缓存：跨天也能命中
    r._search_cache_put("玄幻", "2026-01-01", [
        {"title": "道诡异仙", "author": "狐尾的笔", "extension": "epub",
         "rating": 5.0, "language": "chinese", "href": "/book/1"},
    ])
    owned: set[str] = set()
    out = r.build_search_candidates(["玄幻"], owned)
    assert [c["title"] for c in out] == ["道诡异仙"]
    # 不存在的词不会触发网络
    assert r.build_search_candidates(["没有缓存的词"], set()) == []


def test_search_cache_ttl_expires(clean_db, monkeypatch):
    r._search_cache_put("玄幻", "2026-01-01", [{"title": "X"}])
    from app.db import connect

    old = time.time() - (r.SEARCH_CACHE_DAYS + 1) * 86400
    with connect() as conn:
        conn.execute("UPDATE search_cache SET created_at = ? WHERE keyword = '玄幻'", (old,))
    assert r._search_cache_get("玄幻") is None


def test_warm_search_cache_is_explicit(seeded, monkeypatch):
    calls: list[str] = []

    def fake_searcher(keyword):
        calls.append(keyword)
        return [{"title": "道诡异仙", "author": "狐尾的笔", "extension": "epub",
                 "rating": 5.0, "language": "chinese", "href": "/book/1"}]

    monkeypatch.setattr(r, "searcher", fake_searcher)
    result = r.warm_search_cache(["玄幻", "悬疑"], limit=5)
    assert result["searched"] == 2
    assert calls == ["玄幻", "悬疑"]
    # 第二次已缓存，不会重复搜
    result2 = r.warm_search_cache(["玄幻", "悬疑"], limit=5)
    assert result2 == {"searched": 0, "cached": 2}

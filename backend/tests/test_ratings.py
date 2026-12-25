"""多来源评分。"""
from __future__ import annotations

import pytest
from app.services import ratings

# ------------------------------------------------------------------ 换算


def test_normalise_five_point_scale():
    assert ratings.normalise(4.5, 5) == 9.0
    assert ratings.normalise(5, 5) == 10.0


def test_normalise_ten_point_scale():
    assert ratings.normalise(9.1, 10) == 9.1


def test_normalise_zero_and_negative():
    assert ratings.normalise(0, 5) == 0.0
    assert ratings.normalise(-1, 5) == 0.0
    assert ratings.normalise(5, 0) == 0.0


def test_normalise_handles_bad_input():
    assert ratings.normalise(None, 5) == 0.0          # type: ignore[arg-type]
    assert ratings.normalise("abc", 5) == 0.0         # type: ignore[arg-type]


def test_normalise_caps_at_ten():
    assert ratings.normalise(20, 10) == 10.0


# ------------------------------------------------------------------ best_score


def test_best_score_empty():
    assert ratings.best_score([]) == 0.0


def test_best_score_prefers_douban():
    items = [
        {"source": "zlib", "score": 9.5},
        {"source": "douban", "score": 8.0},
    ]
    assert ratings.best_score(items) == 8.0


def test_best_score_skips_zero():
    items = [
        {"source": "douban", "score": 0.0},
        {"source": "zlib", "score": 8.0},
    ]
    assert ratings.best_score(items) == 8.0


# ------------------------------------------------------------------ collect


def test_collect_returns_zlib_only(clean_db, monkeypatch):
    monkeypatch.setattr(ratings, "_douban_from_pool", lambda title, pool=None: None)
    monkeypatch.setattr(ratings, "_fetch_remote", lambda source, title: None)
    items = ratings.collect("某本书", zlib_rating=4.2)
    assert len(items) == 1
    assert items[0]["source"] == "zlib"
    assert items[0]["score"] == 8.4
    assert items[0]["scale"] == 5


def test_collect_merges_sources(clean_db, monkeypatch):
    monkeypatch.setattr(ratings, "_douban_from_pool", lambda title, pool=None: {
        "source": "douban", "label": "豆瓣", "score": 9.0, "scale": 10,
        "raw": 9.0, "votes": 100, "url": "",
    })
    def fake_remote(source, title):
        return {"source": source, "label": source, "score": 8.7, "scale": 10,
                "raw": 8.7, "votes": 0, "url": ""}

    monkeypatch.setattr(ratings, "_fetch_remote", fake_remote)
    items = ratings.collect("某本书", zlib_rating=4.0)
    sources = [it["source"] for it in items]
    # 三个来源都要有，且按可信度排序（豆瓣最前，Z-Library 垫底）
    assert set(sources) >= {"douban", "zlib"}
    assert sources[0] == "douban"
    assert sources[-1] == "zlib"
    assert len(sources) == len(set(sources)), "同一来源不能重复"


def test_collect_survives_all_sources_failing(clean_db, monkeypatch):
    monkeypatch.setattr(ratings, "_douban_from_pool",
                        lambda title, pool=None: (_ for _ in ()).throw(RuntimeError("boom")))
    monkeypatch.setattr(ratings, "_fetch_remote",
                        lambda source, title: (_ for _ in ()).throw(RuntimeError("boom")))
    items = ratings.collect("某本书")
    assert items == []


def test_collect_empty_title(clean_db):
    assert ratings.collect("") == []


def test_collect_never_exceeds_max(clean_db, monkeypatch):
    monkeypatch.setattr(ratings, "_douban_from_pool", lambda title, pool=None: {
        "source": "douban", "label": "豆瓣", "score": 9.0, "scale": 10,
        "raw": 9.0, "votes": 0, "url": "",
    })
    monkeypatch.setattr(ratings, "_fetch_remote", lambda source, title: {
        "source": source, "label": source, "score": 8.0, "scale": 10,
        "raw": 8.0, "votes": 0, "url": "",
    })
    assert len(ratings.collect("书", zlib_rating=4.0)) <= ratings.MAX_SOURCES


# ------------------------------------------------------------------ 缓存


def test_cache_roundtrip(clean_db):
    """写进去能读出来。"""
    payload = {"source": "qidian", "label": "起点", "score": 8.0,
               "scale": 10, "raw": 8.0, "votes": 0, "url": ""}
    ratings._cache_put("qidian", "缓存测试书", payload)
    assert ratings._cache_get("qidian", "缓存测试书") == payload


def test_cache_returns_none_when_missing(clean_db):
    assert ratings._cache_get("qidian", "从没缓存过的书") is None


def test_cache_stores_empty_meaning_negative_result(clean_db):
    """抓失败也写一个空 dict，表示「这本抓过了，没有」。"""
    ratings._cache_put("qidian", "抓不到的书", {})
    assert ratings._cache_get("qidian", "抓不到的书") == {}


def test_fetch_remote_uses_cache(clean_db, monkeypatch):
    """已经缓存过的书不再发网络请求。"""
    import httpx

    calls = {"n": 0}

    class FakeResp:
        status_code = 200
        text = "<html>评分 8.7</html>"

    class FakeClient:
        def __init__(self, *a, **kw):
            pass

        def __enter__(self):
            return self

        def __exit__(self, *a):
            return False

        def get(self, *a, **kw):
            calls["n"] += 1
            return FakeResp()

    monkeypatch.setattr(httpx, "Client", FakeClient)
    first = ratings._fetch_remote("qidian", "缓存命中书")
    second = ratings._fetch_remote("qidian", "缓存命中书")
    assert calls["n"] == 1
    assert first and second and first["score"] == second["score"]


# ------------------------------------------------------------------ 批量


def test_attach_many_sets_ratings(clean_db, monkeypatch):
    monkeypatch.setattr(ratings, "_douban_from_pool", lambda title, pool=None: None)
    monkeypatch.setattr(ratings, "_fetch_remote", lambda source, title: None)
    books = [
        {"title": "书A", "rating": 4.0, "rating_scale": 5},
        {"title": "书B", "rating": 0.0, "rating_scale": 5},
    ]
    out = ratings.attach_many(books)
    assert all("ratings" in b for b in out)
    assert out[0]["rating"] > 0


def test_attach_many_does_not_crash_on_bad_book(clean_db, monkeypatch):
    monkeypatch.setattr(ratings, "_douban_from_pool", lambda title, pool=None: None)
    monkeypatch.setattr(ratings, "_fetch_remote", lambda source, title: None)
    out = ratings.attach_many([{"title": ""}, {}])
    assert all("ratings" in b for b in out)


# ------------------------------------------------------------------ 豆瓣搜索补全


def test_enrich_missing_fills_unrated_books(clean_db, monkeypatch):
    """没有评分的书用豆瓣搜索补上。"""
    def fake_search(title):
        return {"source": "douban", "label": "豆瓣", "score": 9.0, "scale": 10,
                "raw": 9.0, "votes": 100, "url": "https://search.douban.com/x"}

    monkeypatch.setattr(ratings, "_douban_search", fake_search)
    books = [
        {"title": "有分的书", "rating": 4.0, "rating_scale": 5},
        {"title": "没分的书", "rating": 0.0, "rating_scale": 5},
    ]
    result = ratings.enrich_missing(books, limit=5)
    assert result["checked"] == 1      # 只检查没分的
    assert result["filled"] == 1
    assert books[1]["ratings"][0]["score"] == 9.0
    assert books[1]["rating"] == 9.0


def test_enrich_missing_respects_limit(clean_db, monkeypatch):
    calls = {"n": 0}

    def fake_search(title):
        calls["n"] += 1
        return None

    monkeypatch.setattr(ratings, "_douban_search", fake_search)
    books = [{"title": f"书{i}", "rating": 0.0} for i in range(10)]
    result = ratings.enrich_missing(books, limit=3)
    assert result["checked"] == 3
    assert calls["n"] == 3


def test_enrich_missing_noop_when_all_rated(clean_db, monkeypatch):
    def fake_search(title):
        raise AssertionError("不该调用")

    monkeypatch.setattr(ratings, "_douban_search", fake_search)
    books = [{"title": "书", "rating": 4.0}]
    assert ratings.enrich_missing(books) == {"checked": 0, "filled": 0}


def test_enrich_missing_survives_search_failure(clean_db, monkeypatch):
    def boom(title):
        raise RuntimeError("playwright crashed")

    monkeypatch.setattr(ratings, "_douban_search", boom)
    books = [{"title": "书", "rating": 0.0}]
    try:
        result = ratings.enrich_missing(books, limit=1)
    except RuntimeError:
        pytest.fail("补全失败不应该向上抛异常")
    assert result["checked"] == 1
    assert result["filled"] == 0
